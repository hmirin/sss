use super::*;

pub(super) const MAX_EVENT_BODY_BYTES: usize = 4 * 1024;
const MAX_EVENT_MANIFEST_BYTES: usize = 64 * 1024;
const MAX_EVENTS_PER_PROJECT: u64 = 1_000;
const MAX_EVENTS_PER_MINUTE: u64 = 60;
const MAX_EVENTS_GLOBAL: u64 = 100_000;
const EVENT_PAGE_SIZE: u64 = 100;
pub(super) const EVENTS_SCHEMA: &str = "CREATE TABLE events(project TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,id INTEGER NOT NULL CHECK(id>0),version INTEGER NOT NULL CHECK(version>0),question TEXT NOT NULL,value TEXT NOT NULL,client_id TEXT NOT NULL,created_at INTEGER NOT NULL,PRIMARY KEY(project,id),UNIQUE(project,version,question,client_id)); CREATE INDEX events_project_created ON events(project,created_at);";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EventsManifest {
    questions: BTreeMap<String, EventQuestion>,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum EventQuestion {
    Choices(EventChoices),
    Range(EventRange),
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EventChoices {
    choices: Vec<Value>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EventRange {
    min: f64,
    max: f64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NewEvent {
    question: String,
    value: Value,
    client_id: String,
}
fn scalar_event_value(value: &Value) -> bool {
    value.is_null() || value.is_boolean() || value.is_number() || value.is_string()
}
fn parse_events_manifest(bytes: &[u8]) -> Result<EventsManifest, ApiError> {
    if bytes.len() > MAX_EVENT_MANIFEST_BYTES {
        return Err(bad("events manifest is too large"));
    }
    let manifest: EventsManifest =
        serde_json::from_slice(bytes).map_err(|_| bad("invalid events manifest"))?;
    for (question, definition) in &manifest.questions {
        if question.is_empty() || question.len() > 128 {
            return Err(bad("invalid question id in events manifest"));
        }
        match definition {
            EventQuestion::Choices(EventChoices { choices })
                if !choices.is_empty() && choices.iter().all(scalar_event_value) => {}
            EventQuestion::Range(EventRange { min, max })
                if min.is_finite() && max.is_finite() && min <= max => {}
            _ => return Err(bad("invalid question definition in events manifest")),
        }
    }
    Ok(manifest)
}
fn events_manifest(root: &FsPath, p: &str, version: u64) -> Result<EventsManifest, ApiError> {
    let path = root
        .join("projects")
        .join(p)
        .join(version.to_string())
        .join("sss-events.json");
    let metadata =
        fs::symlink_metadata(&path).map_err(|_| bad("events manifest is unavailable"))?;
    if !metadata.file_type().is_file() || metadata.len() > MAX_EVENT_MANIFEST_BYTES as u64 {
        return Err(bad("events manifest is unavailable"));
    }
    let bytes = fs::read(path).map_err(|_| bad("events manifest is unavailable"))?;
    parse_events_manifest(&bytes)
}
fn validate_event_value(
    manifest: &EventsManifest,
    question: &str,
    value: &Value,
) -> Result<String, ApiError> {
    if question.is_empty() || question.len() > 128 || !scalar_event_value(value) {
        return Err(bad("invalid question or scalar event value"));
    }
    let definition = manifest
        .questions
        .get(question)
        .ok_or_else(|| bad("unknown event question"))?;
    let allowed = match definition {
        EventQuestion::Choices(EventChoices { choices }) => {
            choices.iter().any(|choice| choice == value)
        }
        EventQuestion::Range(EventRange { min, max }) => value
            .as_f64()
            .is_some_and(|number| number.is_finite() && (number >= *min && number <= *max)),
    };
    if !allowed {
        return Err(bad("event value is not allowed"));
    }
    serde_json::to_string(value).map_err(ApiError::from)
}
fn retry_event(
    db: &Connection,
    p: &str,
    version: i64,
    question: &str,
    client_id: &str,
    value: &str,
) -> Result<bool, ApiError> {
    let existing: Option<String> = db
        .query_row(
            "SELECT value FROM events WHERE project=?1 AND version=?2 AND question=?3 AND client_id=?4",
            params![p, version, question, client_id],
            |row| row.get(0),
        )
        .optional()?;
    match existing {
        Some(existing) if existing == value => Ok(true),
        Some(_) => Err(ApiError(
            StatusCode::CONFLICT,
            "client_id already submitted a different value".into(),
        )),
        None => Ok(false),
    }
}
fn record_event(
    store: &mut Store,
    p: &str,
    version: i64,
    question: &str,
    client_id: &str,
    value: &str,
) -> Result<(), ApiError> {
    let now = crate::expiry::now();
    let tx = store.db.transaction()?;
    if retry_event(&tx, p, version, question, client_id, value)? {
        tx.commit()?;
        return Ok(());
    }
    let project_count: u64 =
        tx.query_row("SELECT count(*) FROM events WHERE project=?1", [p], |row| {
            row.get(0)
        })?;
    if project_count >= MAX_EVENTS_PER_PROJECT {
        return Err(ApiError(
            StatusCode::INSUFFICIENT_STORAGE,
            "project event limit reached".into(),
        ));
    }
    let recent_count: u64 = tx.query_row(
        "SELECT count(*) FROM events WHERE project=?1 AND created_at>?2",
        params![p, now.saturating_sub(60)],
        |row| row.get(0),
    )?;
    if recent_count >= MAX_EVENTS_PER_MINUTE {
        return Err(ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            "project event rate limit exceeded".into(),
        ));
    }
    let total_count: u64 = tx.query_row("SELECT count(*) FROM events", [], |row| row.get(0))?;
    if total_count >= MAX_EVENTS_GLOBAL {
        return Err(ApiError(
            StatusCode::INSUFFICIENT_STORAGE,
            "server event limit reached".into(),
        ));
    }
    let event_id: u64 =
        tx.query_row("SELECT next_event FROM projects WHERE id=?1", [p], |row| {
            row.get(0)
        })?;
    let next_event = event_id
        .checked_add(1)
        .and_then(|next| i64::try_from(next).ok())
        .ok_or_else(|| {
            ApiError(
                StatusCode::INSUFFICIENT_STORAGE,
                "project event id limit reached".into(),
            )
        })?;
    let event_id = i64::try_from(event_id).map_err(|_| {
        ApiError(
            StatusCode::INSUFFICIENT_STORAGE,
            "project event id limit reached".into(),
        )
    })?;
    tx.execute(
        "INSERT INTO events(project,id,version,question,value,client_id,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![p, event_id, version, question, value, client_id, now],
    )?;
    tx.execute(
        "UPDATE projects SET next_event=?1 WHERE id=?2",
        params![next_event, p],
    )?;
    tx.commit()?;
    Ok(())
}
fn events_after(db: &Connection, p: &str, after: u64) -> Result<(Vec<Value>, u64), ApiError> {
    let after = i64::try_from(after).map_err(|_| bad("after is too large"))?;
    let mut statement = db.prepare(
        "SELECT id,version,question,value FROM events WHERE project=?1 AND id>?2 ORDER BY id LIMIT ?3",
    )?;
    let rows = statement
        .query_map(params![p, after, EVENT_PAGE_SIZE as i64], |row| {
            Ok((
                row.get::<_, u64>(0)?,
                row.get::<_, u64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut events = Vec::with_capacity(rows.len());
    for (id, version, question, value) in rows {
        events.push(json!({
            "id": id,
            "version": version,
            "question": question,
            "value": serde_json::from_str::<Value>(&value)?
        }));
    }
    let next = events
        .last()
        .and_then(|event| event.get("id"))
        .and_then(Value::as_u64)
        .unwrap_or(after as u64);
    Ok((events, next))
}

pub(super) async fn create_viewer_event(
    State(state): State<Shared>,
    Path((p, version)): Path<(String, u64)>,
    h: HeaderMap,
    Json(value): Json<Value>,
) -> Result<Response, ApiError> {
    let mut s = state.lock().unwrap();
    same_origin_request(&h, &s.public_url)?;
    let row = view_project(&s, &h, &p, false)?;
    if !row.events {
        return Err(missing());
    }
    let request: NewEvent =
        serde_json::from_value(value).map_err(|_| bad("invalid event request"))?;
    if request.client_id.is_empty() || request.client_id.len() > 128 {
        return Err(bad("client_id must contain 1 to 128 bytes"));
    }
    let version = i64::try_from(version).map_err(|_| bad("version does not exist"))?;
    if version == 0 {
        return Err(bad("version does not exist"));
    }
    let value = serde_json::to_string(&request.value)?;
    require_existing_version(&s, &p, version as u64)?;
    if retry_event(
        &s.db,
        &p,
        version,
        &request.question,
        &request.client_id,
        &value,
    )? {
        return Ok((StatusCode::NO_CONTENT, [("cache-control", "no-store")]).into_response());
    }
    if !scalar_event_value(&request.value) {
        return Err(bad("event value must be a JSON scalar"));
    }
    let manifest = events_manifest(&s.root, &p, version as u64)?;
    let value = validate_event_value(&manifest, &request.question, &request.value)?;
    record_event(
        &mut s,
        &p,
        version,
        &request.question,
        &request.client_id,
        &value,
    )?;
    Ok((StatusCode::NO_CONTENT, [("cache-control", "no-store")]).into_response())
}

#[derive(Deserialize, Default)]
pub(super) struct EventListQuery {
    after: Option<u64>,
}
pub(super) async fn publisher_events(
    State(state): State<Shared>,
    Path(p): Path<String>,
    h: HeaderMap,
    Query(query): Query<EventListQuery>,
) -> Result<Response, ApiError> {
    let s = state.lock().unwrap();
    auth(&s, &h, Permission::Write(&p))?;
    let row = project(&s, &p)?;
    if !row.events {
        return Err(missing());
    }
    let after = query.after.unwrap_or(0);
    let (events, next) = events_after(&s.db, &p, after)?;
    Ok((
        [("cache-control", "no-store")],
        Json(json!({"events":events,"next":next})),
    )
        .into_response())
}

pub(super) fn inject_events_meta(mut html: Vec<u8>, project: &str, version: u64) -> Vec<u8> {
    let tag = format!(
        r#"<meta name="sss-events-url" content="/s/{}/versions/{version}/_sss/events">"#,
        escape_html_attribute(project),
    );
    html.extend_from_slice(tag.as_bytes());
    html
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn migrates_format_6_projects_and_content_without_enabling_events() {
        let dir = tempfile::tempdir().unwrap();
        let db = Connection::open(dir.path().join("sss.db")).unwrap();
        db.execute_batch(
            "CREATE TABLE projects(id TEXT PRIMARY KEY,name TEXT NOT NULL,revision TEXT NOT NULL,current INTEGER NOT NULL DEFAULT 0,next INTEGER NOT NULL DEFAULT 1,auth TEXT NOT NULL,max_storage INTEGER NOT NULL DEFAULT 524288000,on_expire TEXT NOT NULL DEFAULT 'delete',comments INTEGER NOT NULL DEFAULT 0,next_comment INTEGER NOT NULL DEFAULT 1,closed_at INTEGER);
            CREATE TABLE versions(project TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,number INTEGER NOT NULL,PRIMARY KEY(project,number));
            CREATE TABLE expiry(project TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,lifetime INTEGER NOT NULL,expires_at INTEGER NOT NULL);
            CREATE TABLE comments(project TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,number INTEGER NOT NULL,version INTEGER NOT NULL,path TEXT NOT NULL,selector TEXT NOT NULL,element_text TEXT NOT NULL,element_html TEXT NOT NULL,selected_text TEXT,viewport_width INTEGER NOT NULL,viewport_height INTEGER NOT NULL,body TEXT NOT NULL,status TEXT NOT NULL,fixed_in INTEGER,created_at INTEGER NOT NULL,updated_at INTEGER NOT NULL,PRIMARY KEY(project,number));
            INSERT INTO projects(id,name,revision,current,next,auth,max_storage,on_expire,comments,next_comment,closed_at) VALUES('legacy','Legacy','revision',3,4,'{}',524288000,'retain',1,9,123);
            INSERT INTO versions(project,number) VALUES('legacy',3);
            INSERT INTO expiry(project,lifetime,expires_at) VALUES('legacy',60,9999999999);
            INSERT INTO comments(project,number,version,path,selector,element_text,element_html,selected_text,viewport_width,viewport_height,body,status,fixed_in,created_at,updated_at) VALUES('legacy',8,3,'index.html','main','title','<h1>title</h1>',NULL,1024,768,'note','open',NULL,10,11);
            PRAGMA user_version=6;",
        )
        .unwrap();
        drop(db);

        let store = open(dir.path(), "http://localhost:8080", None).unwrap();
        let version: i64 = store
            .db
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, 8);
        let migrated: (String, String, u64, u64, bool, u64, Option<i64>) = store
            .db
            .query_row(
                "SELECT name,revision,current,next,events,next_event,closed_at FROM projects WHERE id='legacy'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?, row.get(6)?)),
            )
            .unwrap();
        assert_eq!(
            migrated,
            (
                "Legacy".into(),
                "revision".into(),
                3,
                4,
                false,
                1,
                Some(123)
            )
        );
        let preserved: (u64, i64, u64) = store
            .db
            .query_row(
                "SELECT (SELECT count(*) FROM versions WHERE project='legacy'),(SELECT expires_at FROM expiry WHERE project='legacy'),(SELECT count(*) FROM comments WHERE project='legacy')",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(preserved, (1, 9_999_999_999, 1));
    }

    #[test]
    fn event_manifest_accepts_declared_choices_and_numeric_ranges_only() {
        let manifest = parse_events_manifest(
            br#"{"questions":{"palette":{"choices":["indigo","red"]},"lines":{"min":8,"max":48},"flag":{"choices":[true,false,null]}}}"#,
        )
        .unwrap();
        assert_eq!(
            validate_event_value(&manifest, "palette", &json!("indigo")).unwrap(),
            "\"indigo\""
        );
        assert_eq!(
            validate_event_value(&manifest, "lines", &json!(8)).unwrap(),
            "8"
        );
        assert!(validate_event_value(&manifest, "lines", &json!(48)).is_ok());
        assert_eq!(
            validate_event_value(&manifest, "flag", &Value::Null).unwrap(),
            "null"
        );
        assert!(validate_event_value(&manifest, "palette", &json!("blue")).is_err());
        assert!(validate_event_value(&manifest, "lines", &json!(49)).is_err());
        assert!(validate_event_value(&manifest, "missing", &json!(1)).is_err());
        assert!(validate_event_value(&manifest, "palette", &json!(["red"])).is_err());
        assert!(parse_events_manifest(br#"{"questions":{"x":{"choices":[]}}}"#).is_err());
        assert!(parse_events_manifest(br#"{"questions":{"x":{"min":5,"max":4}}}"#).is_err());
        assert!(parse_events_manifest(&vec![b' '; MAX_EVENT_MANIFEST_BYTES + 1]).is_err());
    }

    #[test]
    fn event_retries_are_idempotent_and_rate_limit_counts_only_distinct_events() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = open(dir.path(), "http://localhost:8080", None).unwrap();
        store
            .db
            .execute(
                "INSERT INTO projects(id,name,revision,auth,events) VALUES('project','test','rev','{}',1)",
                [],
            )
            .unwrap();
        record_event(&mut store, "project", 1, "palette", "client", "\"indigo\"").unwrap();
        record_event(&mut store, "project", 1, "palette", "client", "\"indigo\"").unwrap();
        assert_eq!(
            retry_event(&store.db, "project", 1, "palette", "client", "\"blue\"")
                .unwrap_err()
                .0,
            StatusCode::CONFLICT
        );
        for index in 0..(MAX_EVENTS_PER_MINUTE - 1) {
            record_event(
                &mut store,
                "project",
                1,
                &format!("q{index}"),
                &format!("client{index}"),
                "1",
            )
            .unwrap();
        }
        let error = record_event(&mut store, "project", 1, "last", "last", "1").unwrap_err();
        assert_eq!(error.0, StatusCode::TOO_MANY_REQUESTS);
        let count: u64 = store
            .db
            .query_row(
                "SELECT count(*) FROM events WHERE project='project'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, MAX_EVENTS_PER_MINUTE);
        let (events, next) = events_after(&store.db, "project", 0).unwrap();
        assert_eq!(events.len(), MAX_EVENTS_PER_MINUTE as usize);
        assert_eq!(next, MAX_EVENTS_PER_MINUTE);
    }

    #[test]
    fn events_are_project_scoped_paginated_and_cascaded_on_project_delete() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path(), "http://localhost:8080", None).unwrap();
        store
            .db
            .execute(
                "INSERT INTO projects(id,name,revision,auth,events) VALUES('first','test','rev','{}',1),('second','test','rev','{}',1)",
                [],
            )
            .unwrap();
        for id in 1..=105 {
            store
                .db
                .execute(
                    "INSERT INTO events(project,id,version,question,value,client_id,created_at) VALUES('first',?1,1,?2,'1',?2,?3)",
                    params![id, format!("q{id}"), crate::expiry::now() - 61],
                )
                .unwrap();
        }
        let (first_page, next) = events_after(&store.db, "first", 0).unwrap();
        assert_eq!(first_page.len(), EVENT_PAGE_SIZE as usize);
        assert_eq!(first_page[0]["id"], 1);
        assert_eq!(next, EVENT_PAGE_SIZE);
        let (second_page, second_next) = events_after(&store.db, "first", next).unwrap();
        assert_eq!(second_page.len(), 5);
        assert_eq!(second_next, 105);
        let (empty, unchanged) = events_after(&store.db, "first", 105).unwrap();
        assert!(empty.is_empty());
        assert_eq!(unchanged, 105);
        assert_eq!(
            events_after(&store.db, "second", 0).unwrap(),
            (Vec::new(), 0)
        );
        store
            .db
            .execute("DELETE FROM projects WHERE id='first'", [])
            .unwrap();
        let count: u64 = store
            .db
            .query_row(
                "SELECT count(*) FROM events WHERE project='first'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn project_and_global_event_caps_reject_new_rows() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = open(dir.path(), "http://localhost:8080", None).unwrap();
        store
            .db
            .execute(
                "INSERT INTO projects(id,name,revision,auth,events) VALUES('project','test','rev','{}',1)",
                [],
            )
            .unwrap();
        let old = crate::expiry::now() - 61;
        let tx = store.db.transaction().unwrap();
        tx.execute(
            "WITH RECURSIVE seq(id) AS (SELECT 1 UNION ALL SELECT id + 1 FROM seq WHERE id < 1000) INSERT INTO events(project,id,version,question,value,client_id,created_at) SELECT 'project',id,1,printf('q%d',id),'1',printf('c%d',id),?1 FROM seq",
            [old],
        )
        .unwrap();
        tx.commit().unwrap();
        let project_error =
            record_event(&mut store, "project", 1, "q1001", "c1001", "1").unwrap_err();
        assert_eq!(project_error.0, StatusCode::INSUFFICIENT_STORAGE);

        let tx = store.db.transaction().unwrap();
        tx.execute(
            "WITH RECURSIVE seq(id) AS (SELECT 1 UNION ALL SELECT id + 1 FROM seq WHERE id < 1000), projects(n) AS (SELECT 0 UNION ALL SELECT n + 1 FROM projects WHERE n < 99) INSERT INTO projects(id,name,revision,auth,events) SELECT printf('p%03d',n),'test','rev','{}',1 FROM projects",
            [],
        )
        .unwrap();
        tx.execute(
            "WITH RECURSIVE seq(id) AS (SELECT 1 UNION ALL SELECT id + 1 FROM seq WHERE id < 1000), projects(n) AS (SELECT 0 UNION ALL SELECT n + 1 FROM projects WHERE n < 99) INSERT INTO events(project,id,version,question,value,client_id,created_at) SELECT printf('p%03d',n),seq.id,1,printf('q%d',seq.id),'1',printf('c%d',seq.id),?1 FROM projects CROSS JOIN seq",
            [old],
        )
        .unwrap();
        tx.commit().unwrap();
        store
            .db
            .execute(
                "INSERT INTO projects(id,name,revision,auth,events) VALUES('extra','test','rev','{}',1)",
                [],
            )
            .unwrap();
        let global_error = record_event(&mut store, "extra", 1, "q1", "c1", "1").unwrap_err();
        assert_eq!(global_error.0, StatusCode::INSUFFICIENT_STORAGE);
    }

    #[test]
    fn event_meta_targets_the_served_fixed_version() {
        let original = b"<!doctype html><html><head><title>x</title></head><body>x</body></html>";
        let html = inject_events_meta(original.to_vec(), "project", 4);
        let html = String::from_utf8(html).unwrap();
        assert!(html.starts_with(std::str::from_utf8(original).unwrap()));
        assert!(html.ends_with(
            r#"<meta name="sss-events-url" content="/s/project/versions/4/_sss/events">"#
        ));
    }
}
