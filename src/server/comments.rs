use super::*;
use axum::extract::MatchedPath;
use sha2::{Digest, Sha256};

pub(super) const THREADS_SCHEMA: &str = "ALTER TABLE comments ADD COLUMN author TEXT NOT NULL DEFAULT '';
ALTER TABLE comments ADD COLUMN owner TEXT;
ALTER TABLE comments ADD COLUMN edited_at INTEGER;
CREATE TABLE comment_replies(project TEXT NOT NULL,comment INTEGER NOT NULL,id INTEGER NOT NULL CHECK(id>0),kind TEXT NOT NULL CHECK(kind IN ('reply','resolved','reopened')),author TEXT NOT NULL,publisher INTEGER NOT NULL CHECK(publisher IN (0,1)),owner TEXT,body TEXT NOT NULL,fixed_in INTEGER,created_at INTEGER NOT NULL,edited_at INTEGER,PRIMARY KEY(project,comment,id),FOREIGN KEY(project,comment) REFERENCES comments(project,number) ON DELETE CASCADE);";

const MAX_THREADS_PER_PROJECT: u64 = 1_000;
const MAX_REPLIES_PER_THREAD: u64 = 200;
const MAX_REPLIES_PER_PROJECT: u64 = 5_000;
const MAX_BODY_CHARS: usize = 4_000;
const MAX_AUTHOR_CHARS: usize = 60;
const PUBLISHER_NAME: &str = "Publisher";
const KEY_HEADER: &str = "x-sss-comment-key";

/// Who is acting on a thread. Viewers prove ownership of their own entries
/// with a per-browser key; the publisher (write permission) may act on any.
enum Caller {
    Viewer { owner: Option<String> },
    Publisher,
}
impl Caller {
    fn owns(&self, owner: Option<&str>) -> bool {
        match self {
            Self::Publisher => true,
            Self::Viewer { owner: Some(mine) } => owner == Some(mine.as_str()),
            Self::Viewer { owner: None } => false,
        }
    }

    fn author(&self, name: Option<String>) -> Result<Author, ApiError> {
        match self {
            Self::Publisher => Ok(Author {
                name: match name {
                    Some(name) => clean_author(name)?,
                    None => PUBLISHER_NAME.into(),
                },
                publisher: true,
                owner: None,
            }),
            Self::Viewer { owner } => Ok(Author {
                name: clean_author(name.ok_or_else(|| bad("author is required"))?)?,
                publisher: false,
                owner: Some(
                    owner
                        .clone()
                        .ok_or_else(|| bad("x-sss-comment-key header is required"))?,
                ),
            }),
        }
    }
}

fn authorize(
    s: &Store,
    h: &HeaderMap,
    p: &str,
    matched: &MatchedPath,
) -> Result<(Caller, Project), ApiError> {
    if matched.as_str().starts_with("/api/") {
        auth(s, h, Some(p), "write")?;
        return Ok((Caller::Publisher, project(s, p)?));
    }
    let row = view_project(s, h, p, true)?;
    let owner = match h.get(KEY_HEADER) {
        None => None,
        Some(value) => {
            let key = value
                .to_str()
                .ok()
                .filter(|key| {
                    (32..=128).contains(&key.len())
                        && key
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                })
                .ok_or_else(|| bad("invalid x-sss-comment-key header"))?;
            Some(hex::encode(Sha256::digest(key.as_bytes())))
        }
    };
    Ok((Caller::Viewer { owner }, row))
}

fn guard_write(h: &HeaderMap, s: &Store, matched: &MatchedPath) -> Result<(), ApiError> {
    if matched.as_str().starts_with("/api/") {
        Ok(())
    } else {
        same_origin_request(h, &s.public_url)
    }
}

#[derive(Clone, Copy)]
enum CommentStatus {
    Open,
    Resolved { fixed_in: Option<u64> },
}
impl CommentStatus {
    fn from_db(status: &str, fixed_in: Option<u64>) -> rusqlite::Result<Self> {
        match (status, fixed_in) {
            ("open", None) => Ok(Self::Open),
            ("resolved", fixed_in) => Ok(Self::Resolved { fixed_in }),
            _ => Err(rusqlite::Error::InvalidQuery),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Resolved { .. } => "resolved",
        }
    }

    fn fixed_in(self) -> Option<u64> {
        match self {
            Self::Open => None,
            Self::Resolved { fixed_in } => fixed_in,
        }
    }
}

struct Author {
    name: String,
    publisher: bool,
    owner: Option<String>,
}
impl Author {
    fn json(&self) -> Value {
        json!({"name": self.name, "publisher": self.publisher})
    }
}

#[derive(Clone, Copy)]
enum ReplyKind {
    Reply,
    Resolved,
    Reopened,
}
impl ReplyKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Reply => "reply",
            Self::Resolved => "resolved",
            Self::Reopened => "reopened",
        }
    }

    fn from_db(kind: &str) -> rusqlite::Result<Self> {
        match kind {
            "reply" => Ok(Self::Reply),
            "resolved" => Ok(Self::Resolved),
            "reopened" => Ok(Self::Reopened),
            _ => Err(rusqlite::Error::InvalidQuery),
        }
    }
}

struct Reply {
    id: u64,
    kind: ReplyKind,
    author: Author,
    body: String,
    fixed_in: Option<u64>,
    created_at: i64,
    edited_at: Option<i64>,
}
impl Reply {
    fn json(&self, caller: Option<&Caller>) -> Value {
        let mut value = json!({
            "id": self.id,
            "kind": self.kind.as_str(),
            "author": self.author.json(),
            "body": self.body,
            "fixed_in": self.fixed_in,
            "created_at": self.created_at,
            "edited_at": self.edited_at,
        });
        if let Some(caller) = caller {
            value["mine"] = json!(caller.owns(self.author.owner.as_deref()));
        }
        value
    }
}

struct Comment {
    number: u64,
    version: u64,
    path: String,
    selector: String,
    element_text: String,
    element_html: String,
    selected_text: Option<String>,
    viewport_width: u64,
    viewport_height: u64,
    author: Author,
    body: String,
    status: CommentStatus,
    created_at: i64,
    updated_at: i64,
    edited_at: Option<i64>,
    replies: Vec<Reply>,
}
impl Comment {
    /// `caller` is set for viewer responses, which mark the caller's own entries.
    fn json(&self, caller: Option<&Caller>) -> Value {
        let mut value = json!({
            "number": self.number,
            "version": self.version,
            "path": self.path,
            "selector": self.selector,
            "element_text": self.element_text,
            "element_html": self.element_html,
            "selected_text": self.selected_text,
            "viewport": {"width": self.viewport_width, "height": self.viewport_height},
            "author": self.author.json(),
            "body": self.body,
            "status": self.status.as_str(),
            "fixed_in": self.status.fixed_in(),
            "created_at": self.created_at,
            "updated_at": self.updated_at,
            "edited_at": self.edited_at,
            "replies": self.replies.iter().map(|reply| reply.json(caller)).collect::<Vec<_>>(),
        });
        if let Some(caller) = caller {
            value["mine"] = json!(caller.owns(self.author.owner.as_deref()));
        }
        value
    }
}

const COMMENT_COLUMNS: &str = "number,version,path,selector,element_text,element_html,selected_text,viewport_width,viewport_height,body,status,fixed_in,created_at,updated_at,author,owner,edited_at";
fn comment_from_row(row: &Row<'_>) -> rusqlite::Result<Comment> {
    let status: String = row.get(10)?;
    let fixed_in: Option<u64> = row.get(11)?;
    Ok(Comment {
        number: row.get(0)?,
        version: row.get(1)?,
        path: row.get(2)?,
        selector: row.get(3)?,
        element_text: row.get(4)?,
        element_html: row.get(5)?,
        selected_text: row.get(6)?,
        viewport_width: row.get(7)?,
        viewport_height: row.get(8)?,
        body: row.get(9)?,
        status: CommentStatus::from_db(&status, fixed_in)?,
        created_at: row.get(12)?,
        updated_at: row.get(13)?,
        author: Author {
            name: row.get(14)?,
            publisher: false,
            owner: row.get(15)?,
        },
        edited_at: row.get(16)?,
        replies: Vec::new(),
    })
}
const REPLY_COLUMNS: &str =
    "comment,id,kind,author,publisher,owner,body,fixed_in,created_at,edited_at";
fn reply_from_row(row: &Row<'_>) -> rusqlite::Result<(u64, Reply)> {
    let kind: String = row.get(2)?;
    Ok((
        row.get(0)?,
        Reply {
            id: row.get(1)?,
            kind: ReplyKind::from_db(&kind)?,
            author: Author {
                name: row.get(3)?,
                publisher: row.get(4)?,
                owner: row.get(5)?,
            },
            body: row.get(6)?,
            fixed_in: row.get(7)?,
            created_at: row.get(8)?,
            edited_at: row.get(9)?,
        },
    ))
}

pub(super) fn open_comment_count(db: &Connection, p: &str) -> Result<u64> {
    Ok(db.query_row(
        "SELECT count(*) FROM comments WHERE project=?1 AND status='open'",
        [p],
        |row| row.get(0),
    )?)
}
fn threads(db: &Connection, p: &str, number: Option<u64>) -> Result<Vec<Comment>> {
    let mut comments = db
        .prepare(&format!(
            "SELECT {COMMENT_COLUMNS} FROM comments WHERE project=?1 AND (?2 IS NULL OR number=?2) ORDER BY number"
        ))?
        .query_map(params![p, number], comment_from_row)?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let replies = db
        .prepare(&format!(
            "SELECT {REPLY_COLUMNS} FROM comment_replies WHERE project=?1 AND (?2 IS NULL OR comment=?2) ORDER BY comment,id"
        ))?
        .query_map(params![p, number], reply_from_row)?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut by_number: BTreeMap<u64, &mut Comment> =
        comments.iter_mut().map(|c| (c.number, c)).collect();
    for (number, reply) in replies {
        if let Some(comment) = by_number.get_mut(&number) {
            comment.replies.push(reply);
        }
    }
    Ok(comments)
}
fn thread(db: &Connection, p: &str, number: u64) -> Result<Comment, ApiError> {
    threads(db, p, Some(number))?.pop().ok_or_else(missing)
}
fn find_reply(comment: &Comment, id: u64) -> Result<&Reply, ApiError> {
    comment
        .replies
        .iter()
        .find(|reply| reply.id == id)
        .ok_or_else(missing)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CommentViewport {
    width: u64,
    height: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewComment {
    version: u64,
    path: String,
    selector: String,
    element_text: String,
    element_html: String,
    #[serde(deserialize_with = "deserialize_required_option")]
    selected_text: Option<String>,
    viewport: CommentViewport,
    author: String,
    body: String,
}
fn deserialize_required_option<'de, D, T>(
    deserializer: D,
) -> std::result::Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::deserialize(deserializer)
}
fn within(value: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&value.chars().count())
}
fn clean_body(body: String, min: usize) -> Result<String, ApiError> {
    let body = body.trim().to_owned();
    if within(&body, min, MAX_BODY_CHARS) {
        Ok(body)
    } else {
        Err(bad(&format!(
            "body must contain {min} to {MAX_BODY_CHARS} characters"
        )))
    }
}
fn clean_author(name: String) -> Result<String, ApiError> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if within(&name, 1, MAX_AUTHOR_CHARS) {
        Ok(name)
    } else {
        Err(bad(&format!(
            "author must contain 1 to {MAX_AUTHOR_CHARS} characters"
        )))
    }
}
fn validate_new_comment(body: &NewComment) -> Result<(), ApiError> {
    if !valid_path(&body.path) {
        return Err(bad("invalid path"));
    }
    if !within(&body.selector, 1, 1000) {
        return Err(bad("selector must contain 1 to 1000 characters"));
    }
    if !within(&body.element_text, 0, 500) {
        return Err(bad("element_text must contain at most 500 characters"));
    }
    if !within(&body.element_html, 0, 2000) {
        return Err(bad("element_html must contain at most 2000 characters"));
    }
    if body
        .selected_text
        .as_deref()
        .is_some_and(|text| !within(text, 1, 1000))
    {
        return Err(bad("selected_text must contain 1 to 1000 characters"));
    }
    if !(1..=100_000).contains(&body.viewport.width)
        || !(1..=100_000).contains(&body.viewport.height)
    {
        return Err(bad("viewport dimensions must be between 1 and 100000"));
    }
    Ok(())
}
#[derive(Default)]
enum PatchField<T> {
    #[default]
    Missing,
    Null,
    Value(T),
}
impl<'de, T: Deserialize<'de>> Deserialize<'de> for PatchField<T> {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        Ok(match Option::<T>::deserialize(deserializer)? {
            Some(value) => Self::Value(value),
            None => Self::Null,
        })
    }
}
/// `reply` is text left in the thread alongside a status change, as in
/// "Fixed in v3" when resolving.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PatchComment {
    #[serde(default)]
    status: PatchField<String>,
    #[serde(default)]
    fixed_in: PatchField<u64>,
    #[serde(default)]
    body: PatchField<String>,
    #[serde(default)]
    reply: Option<String>,
    #[serde(default)]
    author: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewReply {
    body: String,
    #[serde(default)]
    author: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditReply {
    body: String,
}
fn parse<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, ApiError> {
    serde_json::from_value(value).map_err(|_| bad("invalid comment request"))
}

struct NewEntry<'a> {
    kind: ReplyKind,
    author: &'a Author,
    body: &'a str,
    fixed_in: Option<u64>,
    now: i64,
}
fn insert_reply(
    tx: &rusqlite::Transaction<'_>,
    p: &str,
    number: u64,
    entry: NewEntry<'_>,
) -> Result<(), ApiError> {
    let NewEntry {
        kind,
        author,
        body,
        fixed_in,
        now,
    } = entry;
    let (in_thread, in_project): (u64, u64) = tx.query_row(
        "SELECT (SELECT count(*) FROM comment_replies WHERE project=?1 AND comment=?2),(SELECT count(*) FROM comment_replies WHERE project=?1)",
        params![p, number],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if in_thread >= MAX_REPLIES_PER_THREAD || in_project >= MAX_REPLIES_PER_PROJECT {
        return Err(ApiError(
            StatusCode::INSUFFICIENT_STORAGE,
            "reply limit reached".into(),
        ));
    }
    tx.execute(
        "INSERT INTO comment_replies(project,comment,id,kind,author,publisher,owner,body,fixed_in,created_at,edited_at) VALUES(?1,?2,(SELECT coalesce(max(id),0)+1 FROM comment_replies WHERE project=?1 AND comment=?2),?3,?4,?5,?6,?7,?8,?9,NULL)",
        params![
            p,
            number,
            kind.as_str(),
            author.name,
            author.publisher,
            author.owner,
            body,
            fixed_in,
            now,
        ],
    )?;
    tx.execute(
        "UPDATE comments SET updated_at=?1 WHERE project=?2 AND number=?3",
        params![now, p, number],
    )?;
    Ok(())
}

fn create_thread(
    s: &mut Store,
    p: &str,
    author: Author,
    body: NewComment,
) -> Result<u64, ApiError> {
    validate_new_comment(&body)?;
    let text = clean_body(body.body, 1)?;
    require_existing_version(s, p, body.version)?;
    let count: u64 = s.db.query_row(
        "SELECT count(*) FROM comments WHERE project=?1",
        [p],
        |row| row.get(0),
    )?;
    if count >= MAX_THREADS_PER_PROJECT {
        return Err(ApiError(
            StatusCode::INSUFFICIENT_STORAGE,
            "comment limit reached".into(),
        ));
    }
    let number = project(s, p)?.next_comment;
    let next_number = number.checked_add(1).ok_or_else(|| {
        ApiError(
            StatusCode::INSUFFICIENT_STORAGE,
            "comment number exhausted".into(),
        )
    })?;
    let now = crate::expiry::now();
    let tx = s.db.transaction()?;
    tx.execute(
        "UPDATE projects SET next_comment=?1 WHERE id=?2",
        params![next_number, p],
    )?;
    tx.execute(
        "INSERT INTO comments(project,number,version,path,selector,element_text,element_html,selected_text,viewport_width,viewport_height,body,status,fixed_in,created_at,updated_at,author,owner,edited_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,'open',NULL,?12,?12,?13,?14,NULL)",
        params![
            p,
            number,
            body.version,
            body.path,
            body.selector,
            body.element_text,
            body.element_html,
            body.selected_text,
            body.viewport.width,
            body.viewport.height,
            text,
            now,
            author.name,
            author.owner,
        ],
    )?;
    tx.commit()?;
    Ok(number)
}

fn patch_thread(
    s: &mut Store,
    p: &str,
    number: u64,
    caller: &Caller,
    patch: PatchComment,
) -> Result<(), ApiError> {
    if matches!(patch.status, PatchField::Missing)
        && matches!(patch.fixed_in, PatchField::Missing)
        && matches!(patch.body, PatchField::Missing)
    {
        return Err(bad("specify status, fixed_in, or body"));
    }
    if patch.reply.is_some() && !matches!(patch.status, PatchField::Value(_)) {
        return Err(bad("reply requires status"));
    }
    let comment = thread(&s.db, p, number)?;
    let edited_body = match patch.body {
        PatchField::Missing => None,
        PatchField::Null => return Err(bad("body must be a string")),
        PatchField::Value(body) => {
            if !caller.owns(comment.author.owner.as_deref()) {
                return Err(ApiError(
                    StatusCode::FORBIDDEN,
                    "only the author can edit this comment".into(),
                ));
            }
            Some(clean_body(body, 1)?)
        }
    };
    let status = match patch.status {
        PatchField::Null => return Err(bad("status must be open or resolved")),
        PatchField::Value(status) if status == "open" => {
            if matches!(patch.fixed_in, PatchField::Value(_)) {
                return Err(bad("fixed_in requires resolved status"));
            }
            CommentStatus::Open
        }
        PatchField::Value(status) if status == "resolved" => {
            let fixed_in = match patch.fixed_in {
                PatchField::Value(version) => {
                    require_existing_version(s, p, version)?;
                    Some(version)
                }
                PatchField::Missing | PatchField::Null => None,
            };
            CommentStatus::Resolved { fixed_in }
        }
        PatchField::Value(_) => return Err(bad("status must be open or resolved")),
        PatchField::Missing => match (comment.status, patch.fixed_in) {
            (CommentStatus::Open, PatchField::Value(_)) => {
                return Err(bad("fixed_in requires resolved status"));
            }
            (CommentStatus::Open, PatchField::Missing | PatchField::Null) => CommentStatus::Open,
            (CommentStatus::Resolved { .. }, PatchField::Missing) => comment.status,
            (CommentStatus::Resolved { .. }, PatchField::Null) => {
                CommentStatus::Resolved { fixed_in: None }
            }
            (CommentStatus::Resolved { .. }, PatchField::Value(version)) => {
                require_existing_version(s, p, version)?;
                CommentStatus::Resolved {
                    fixed_in: Some(version),
                }
            }
        },
    };
    let transition = match (comment.status, status) {
        (CommentStatus::Open, CommentStatus::Resolved { .. }) => Some(ReplyKind::Resolved),
        (CommentStatus::Resolved { .. }, CommentStatus::Open) => Some(ReplyKind::Reopened),
        _ => None,
    };
    let reply = patch.reply.map(|text| clean_body(text, 0)).transpose()?;
    if transition.is_none() && reply.as_deref().is_some_and(|text| !text.is_empty()) {
        return Err(bad("reply requires a status change"));
    }
    let entry_author = transition
        .map(|_| caller.author(patch.author))
        .transpose()?;
    let now = crate::expiry::now();
    let tx = s.db.transaction()?;
    tx.execute(
        "UPDATE comments SET body=coalesce(?1,body),edited_at=CASE WHEN ?1 IS NULL THEN edited_at ELSE ?4 END,status=?2,fixed_in=?3,updated_at=?4 WHERE project=?5 AND number=?6",
        params![
            edited_body,
            status.as_str(),
            status.fixed_in(),
            now,
            p,
            number
        ],
    )?;
    if let (Some(kind), Some(author)) = (transition, entry_author) {
        insert_reply(
            &tx,
            p,
            number,
            NewEntry {
                kind,
                author: &author,
                body: reply.as_deref().unwrap_or(""),
                fixed_in: status.fixed_in(),
                now,
            },
        )?;
    }
    tx.commit()?;
    Ok(())
}

fn thread_response(
    s: &Store,
    p: &str,
    number: u64,
    caller: &Caller,
) -> Result<Json<Value>, ApiError> {
    let comment = thread(&s.db, p, number)?;
    Ok(Json(comment.json(match caller {
        Caller::Publisher => None,
        viewer => Some(viewer),
    })))
}

pub(super) async fn comments_js(
    State(state): State<Shared>,
    Path(p): Path<String>,
    h: HeaderMap,
) -> Response {
    let s = state.lock().unwrap();
    if let Err(error) = view_project(&s, &h, &p, true) {
        return error.into_response();
    }
    (
        [
            ("content-type", "text/javascript; charset=utf-8"),
            ("cache-control", "no-store"),
            ("x-content-type-options", "nosniff"),
        ],
        include_str!("../comments.js"),
    )
        .into_response()
}

#[derive(Deserialize)]
pub(super) struct CommentListQuery {
    status: Option<String>,
}
pub(super) async fn list(
    State(state): State<Shared>,
    Path(p): Path<String>,
    matched: MatchedPath,
    h: HeaderMap,
    Query(query): Query<CommentListQuery>,
) -> ApiResult {
    let s = state.lock().unwrap();
    let (caller, row) = authorize(&s, &h, &p, &matched)?;
    let all = threads(&s.db, &p, None)?;
    if let Caller::Viewer { .. } = caller {
        return Ok(Json(json!({
            "comments": all.iter().map(|c| c.json(Some(&caller))).collect::<Vec<_>>(),
        })));
    }
    let filter = query.status.as_deref().unwrap_or("open");
    if !matches!(filter, "open" | "resolved" | "all") {
        return Err(bad("status must be open, resolved, or all"));
    }
    let comments = all
        .iter()
        .filter(|comment| filter == "all" || comment.status.as_str() == filter)
        .map(|comment| comment.json(None))
        .collect::<Vec<_>>();
    Ok(Json(json!({
        "project": p,
        "current": row.current,
        "comments_enabled": row.comments,
        "open": open_comment_count(&s.db, &p)?,
        "comments": comments,
    })))
}

pub(super) async fn create(
    State(state): State<Shared>,
    Path(p): Path<String>,
    matched: MatchedPath,
    h: HeaderMap,
    Json(value): Json<Value>,
) -> Result<Response, ApiError> {
    let mut s = state.lock().unwrap();
    guard_write(&h, &s, &matched)?;
    let (caller, _) = authorize(&s, &h, &p, &matched)?;
    let body: NewComment = parse(value)?;
    let author = caller.author(Some(body.author.clone()))?;
    let number = create_thread(&mut s, &p, author, body)?;
    let response = thread_response(&s, &p, number, &caller)?;
    Ok((StatusCode::CREATED, response).into_response())
}

pub(super) async fn update(
    State(state): State<Shared>,
    Path((p, number)): Path<(String, u64)>,
    matched: MatchedPath,
    h: HeaderMap,
    Json(value): Json<Value>,
) -> ApiResult {
    let mut s = state.lock().unwrap();
    guard_write(&h, &s, &matched)?;
    let (caller, _) = authorize(&s, &h, &p, &matched)?;
    patch_thread(&mut s, &p, number, &caller, parse(value)?)?;
    thread_response(&s, &p, number, &caller)
}

pub(super) async fn delete(
    State(state): State<Shared>,
    Path((p, number)): Path<(String, u64)>,
    matched: MatchedPath,
    h: HeaderMap,
) -> ApiResult {
    let s = state.lock().unwrap();
    guard_write(&h, &s, &matched)?;
    let (caller, _) = authorize(&s, &h, &p, &matched)?;
    let comment = thread(&s.db, &p, number)?;
    if !caller.owns(comment.author.owner.as_deref()) {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "only the author can delete this comment".into(),
        ));
    }
    s.db.execute(
        "DELETE FROM comments WHERE project=?1 AND number=?2",
        params![p, number],
    )?;
    Ok(Json(json!({"deleted":true,"number":number})))
}

pub(super) async fn create_reply(
    State(state): State<Shared>,
    Path((p, number)): Path<(String, u64)>,
    matched: MatchedPath,
    h: HeaderMap,
    Json(value): Json<Value>,
) -> Result<Response, ApiError> {
    let mut s = state.lock().unwrap();
    guard_write(&h, &s, &matched)?;
    let (caller, _) = authorize(&s, &h, &p, &matched)?;
    let body: NewReply = parse(value)?;
    let author = caller.author(body.author)?;
    let text = clean_body(body.body, 1)?;
    thread(&s.db, &p, number)?;
    let now = crate::expiry::now();
    let tx = s.db.transaction()?;
    insert_reply(
        &tx,
        &p,
        number,
        NewEntry {
            kind: ReplyKind::Reply,
            author: &author,
            body: &text,
            fixed_in: None,
            now,
        },
    )?;
    tx.commit()?;
    let response = thread_response(&s, &p, number, &caller)?;
    Ok((StatusCode::CREATED, response).into_response())
}

fn owned_reply(
    s: &Store,
    p: &str,
    number: u64,
    id: u64,
    caller: &Caller,
) -> Result<ReplyKind, ApiError> {
    let comment = thread(&s.db, p, number)?;
    let reply = find_reply(&comment, id)?;
    if caller.owns(reply.author.owner.as_deref()) {
        Ok(reply.kind)
    } else {
        Err(ApiError(
            StatusCode::FORBIDDEN,
            "only the author can change this reply".into(),
        ))
    }
}

pub(super) async fn update_reply(
    State(state): State<Shared>,
    Path((p, number, id)): Path<(String, u64, u64)>,
    matched: MatchedPath,
    h: HeaderMap,
    Json(value): Json<Value>,
) -> ApiResult {
    let s = state.lock().unwrap();
    guard_write(&h, &s, &matched)?;
    let (caller, _) = authorize(&s, &h, &p, &matched)?;
    let kind = owned_reply(&s, &p, number, id, &caller)?;
    let body: EditReply = parse(value)?;
    let min = if matches!(kind, ReplyKind::Reply) {
        1
    } else {
        0
    };
    let text = clean_body(body.body, min)?;
    s.db.execute(
        "UPDATE comment_replies SET body=?1,edited_at=?2 WHERE project=?3 AND comment=?4 AND id=?5",
        params![text, crate::expiry::now(), p, number, id],
    )?;
    thread_response(&s, &p, number, &caller)
}

pub(super) async fn delete_reply(
    State(state): State<Shared>,
    Path((p, number, id)): Path<(String, u64, u64)>,
    matched: MatchedPath,
    h: HeaderMap,
) -> ApiResult {
    let s = state.lock().unwrap();
    guard_write(&h, &s, &matched)?;
    let (caller, _) = authorize(&s, &h, &p, &matched)?;
    owned_reply(&s, &p, number, id, &caller)?;
    s.db.execute(
        "DELETE FROM comment_replies WHERE project=?1 AND comment=?2 AND id=?3",
        params![p, number, id],
    )?;
    Ok(Json(json!({"deleted":true,"number":number,"reply":id})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_format_7_comments_into_anonymous_threads() {
        let dir = tempfile::tempdir().unwrap();
        let db = Connection::open(dir.path().join("sss.db")).unwrap();
        db.execute_batch(
            "CREATE TABLE projects(id TEXT PRIMARY KEY,name TEXT NOT NULL,revision TEXT NOT NULL,current INTEGER NOT NULL DEFAULT 0,next INTEGER NOT NULL DEFAULT 1,auth TEXT NOT NULL,max_storage INTEGER NOT NULL DEFAULT 524288000,on_expire TEXT NOT NULL DEFAULT 'delete',comments INTEGER NOT NULL DEFAULT 0,next_comment INTEGER NOT NULL DEFAULT 1,closed_at INTEGER,events INTEGER NOT NULL DEFAULT 0,next_event INTEGER NOT NULL DEFAULT 1);
            CREATE TABLE versions(project TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,number INTEGER NOT NULL,PRIMARY KEY(project,number));
            CREATE TABLE expiry(project TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,lifetime INTEGER NOT NULL,expires_at INTEGER NOT NULL);
            CREATE TABLE comments(project TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,number INTEGER NOT NULL,version INTEGER NOT NULL,path TEXT NOT NULL,selector TEXT NOT NULL,element_text TEXT NOT NULL,element_html TEXT NOT NULL,selected_text TEXT,viewport_width INTEGER NOT NULL,viewport_height INTEGER NOT NULL,body TEXT NOT NULL,status TEXT NOT NULL,fixed_in INTEGER,created_at INTEGER NOT NULL,updated_at INTEGER NOT NULL,PRIMARY KEY(project,number));
            CREATE TABLE events(project TEXT NOT NULL,id INTEGER NOT NULL,version INTEGER NOT NULL,question TEXT NOT NULL,value TEXT NOT NULL,client_id TEXT NOT NULL,created_at INTEGER NOT NULL,PRIMARY KEY(project,id));
            INSERT INTO projects(id,name,revision,auth,comments,next_comment) VALUES('legacy','legacy','r','{}',1,2);
            INSERT INTO versions VALUES('legacy',1);
            INSERT INTO comments VALUES('legacy',1,1,'index.html','main','x','<main>',NULL,1,1,'old note','resolved',1,10,10);
            PRAGMA user_version=7;",
        )
        .unwrap();
        drop(db);

        let store = open(dir.path(), "http://localhost:8080", None).unwrap();
        let version: i64 = store
            .db
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, 8);
        let migrated = thread(&store.db, "legacy", 1).unwrap();
        assert_eq!(migrated.body, "old note");
        assert_eq!(migrated.author.name, "");
        assert!(migrated.replies.is_empty());
        let viewer = Caller::Viewer {
            owner: Some("someone".into()),
        };
        assert!(!viewer.owns(migrated.author.owner.as_deref()));
        assert!(Caller::Publisher.owns(migrated.author.owner.as_deref()));
    }
}
