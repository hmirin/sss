use crate::{
    auth::{Access, DefaultViewAuth, Rule, StoredAccess, StoredRule},
    expiry::ExpiryAction,
    hash, id, valid_path,
};
use anyhow::{bail, Context, Result};
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, patch, post},
    Json, Router,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Deserializer};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path as FsPath, PathBuf},
    sync::{Arc, Mutex},
};
const MAX_BYTES: usize = 50 * 1024 * 1024;
const MAX_FILES: usize = 5000;
const DEFAULT_PROJECT_MAX_STORAGE: i64 = 500 * 1024 * 1024;
const VERSION_CHARGE: u64 = 64 * 1024;
const ENTRY_CHARGE: u64 = 4 * 1024;
const PROJECT_CHARGE: u64 = ENTRY_CHARGE;
struct Store {
    db: Connection,
    root: PathBuf,
    public_url: String,
    admin: Option<StoredRule>,
    default_lifetime: Option<i64>,
    default_view_auth: DefaultViewAuth,
    default_on_expire: ExpiryAction,
    max_total_storage: u64,
    quota_used: u64,
    project_quota_used: BTreeMap<String, u64>,
    quota_poisoned: bool,
    update_check_enabled: bool,
    latest_version: Option<String>,
    latest_checked_at: Option<i64>,
}
type Shared = Arc<Mutex<Store>>;
#[derive(Clone)]
struct UpdateSnapshot {
    check_enabled: bool,
    latest_version: Option<String>,
    checked_at: Option<i64>,
}
#[derive(Debug)]
struct ApiError(StatusCode, String);
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut r = (self.0, Json(json!({"error":self.1}))).into_response();
        if self.0 == StatusCode::UNAUTHORIZED {
            r.headers_mut().insert(
                "www-authenticate",
                "Basic realm=\"sss\", charset=\"UTF-8\"".parse().unwrap(),
            );
        }
        r.headers_mut()
            .insert("cache-control", "no-store".parse().unwrap());
        r
    }
}
impl<E: Into<anyhow::Error>> From<E> for ApiError {
    fn from(error: E) -> Self {
        let e = error.into();
        eprintln!("server error: {e:#}");
        Self(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal server error".into(),
        )
    }
}
type ApiResult = std::result::Result<Json<Value>, ApiError>;
fn bad(s: &str) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, s.into())
}
fn missing() -> ApiError {
    ApiError(StatusCode::NOT_FOUND, "not found".into())
}
fn storage_size(value: &str) -> Result<u64> {
    let (number, multiplier) = [
        ("GiB", 1024u64.pow(3)),
        ("MiB", 1024u64.pow(2)),
        ("KiB", 1024),
        ("B", 1),
    ]
    .into_iter()
    .find_map(|(suffix, multiplier)| value.strip_suffix(suffix).map(|n| (n, multiplier)))
    .context("storage size must end in B, KiB, MiB, or GiB")?;
    if number.is_empty() || !number.bytes().all(|c| c.is_ascii_digit()) {
        bail!("storage size must be a positive whole number")
    }
    let bytes = number
        .parse::<u64>()?
        .checked_mul(multiplier)
        .context("storage size is too large")?;
    if bytes == 0 || bytes > i64::MAX as u64 {
        bail!("storage size must be between 1 and i64::MAX bytes")
    }
    Ok(bytes)
}
fn open(root: &FsPath, url: &str, credential: Option<&str>) -> Result<Store> {
    fs::create_dir_all(root.join("projects"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root, fs::Permissions::from_mode(0o700))?;
    }
    let mut db = Connection::open(root.join("sss.db"))?;
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='projects')",
        [],
        |r| r.get(0),
    )?;
    if (exists && !matches!(version, 2..=6)) || (!exists && version != 0) {
        bail!(
            "unsupported data format; expected format 2, 3, 4, 5, or 6 (existing data was not migrated)"
        )
    }
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")?;
    let tx = db.transaction()?;
    if exists && version == 2 {
        tx.execute_batch("ALTER TABLE projects ADD COLUMN max_storage INTEGER NOT NULL DEFAULT 524288000 CHECK(max_storage>0);")?;
    }
    if exists && version < 4 {
        tx.execute_batch("ALTER TABLE projects ADD COLUMN on_expire TEXT NOT NULL DEFAULT 'delete' CHECK(on_expire IN ('delete','retain'));")?;
    }
    if exists && version < 5 {
        tx.execute_batch("ALTER TABLE projects ADD COLUMN comments INTEGER NOT NULL DEFAULT 0 CHECK(comments IN (0,1)); ALTER TABLE projects ADD COLUMN next_comment INTEGER NOT NULL DEFAULT 1;")?;
    }
    if exists && version < 6 {
        tx.execute_batch("ALTER TABLE projects ADD COLUMN closed_at INTEGER;")?;
    }
    tx.execute_batch("CREATE TABLE IF NOT EXISTS projects(id TEXT PRIMARY KEY,name TEXT NOT NULL,revision TEXT NOT NULL,current INTEGER NOT NULL DEFAULT 0,next INTEGER NOT NULL DEFAULT 1,auth TEXT NOT NULL,max_storage INTEGER NOT NULL DEFAULT 524288000 CHECK(max_storage>0),on_expire TEXT NOT NULL DEFAULT 'delete' CHECK(on_expire IN ('delete','retain')),comments INTEGER NOT NULL DEFAULT 0 CHECK(comments IN (0,1)),next_comment INTEGER NOT NULL DEFAULT 1,closed_at INTEGER);
        CREATE TABLE IF NOT EXISTS versions(project TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,number INTEGER NOT NULL,PRIMARY KEY(project,number));
        CREATE TABLE IF NOT EXISTS expiry(project TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,lifetime INTEGER NOT NULL CHECK(lifetime>0),expires_at INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS comments(project TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,number INTEGER NOT NULL,version INTEGER NOT NULL,path TEXT NOT NULL,selector TEXT NOT NULL,element_text TEXT NOT NULL,element_html TEXT NOT NULL,selected_text TEXT,viewport_width INTEGER NOT NULL,viewport_height INTEGER NOT NULL,body TEXT NOT NULL,status TEXT NOT NULL CHECK(status IN ('open','resolved')),fixed_in INTEGER,created_at INTEGER NOT NULL,updated_at INTEGER NOT NULL,PRIMARY KEY(project,number));
        CREATE INDEX IF NOT EXISTS expiry_time ON expiry(expires_at);
        DROP TABLE IF EXISTS expirations;
        PRAGMA user_version=6;")?;
    tx.commit()?;
    let admin = credential
        .map(|v| {
            let (u, p) = crate::auth::split(v)?;
            Rule::Basic {
                username: u.into(),
                password: p.into(),
            }
            .store()
        })
        .transpose()?;
    Ok(Store {
        db,
        root: root.into(),
        public_url: url.trim_end_matches('/').into(),
        admin,
        default_lifetime: None,
        default_view_auth: DefaultViewAuth::default(),
        default_on_expire: ExpiryAction::default(),
        max_total_storage: 0,
        quota_used: 0,
        project_quota_used: BTreeMap::new(),
        quota_poisoned: false,
        update_check_enabled: true,
        latest_version: None,
        latest_checked_at: None,
    })
}
#[derive(Clone, Copy)]
struct Expiry {
    lifetime: i64,
    expires_at: i64,
}
struct Project {
    name: String,
    revision: String,
    current: u64,
    next: u64,
    access: StoredAccess,
    expiry: Option<Expiry>,
    max_storage: u64,
    on_expire: ExpiryAction,
    comments: bool,
    next_comment: u64,
}
fn expiry_for(lifetime: Option<i64>) -> Result<Option<Expiry>> {
    let Some(lifetime) = lifetime else {
        return Ok(None);
    };
    Ok(Some(Expiry {
        lifetime,
        expires_at: crate::expiry::deadline(lifetime)?,
    }))
}
fn expiry_row(r: &Row) -> rusqlite::Result<Expiry> {
    Ok(Expiry {
        lifetime: r.get(0)?,
        expires_at: r.get(1)?,
    })
}
fn renew_expiry(db: &Connection, p: &str) -> Result<Option<Expiry>> {
    Ok(db
        .query_row(
            "UPDATE expiry SET expires_at=?1+lifetime WHERE project=?2 RETURNING lifetime,expires_at",
            params![crate::expiry::now(), p],
            expiry_row,
        )
        .optional()?)
}
fn project(s: &Store, p: &str) -> std::result::Result<Project, ApiError> {
    let expiry: Option<Expiry> =
        s.db.query_row(
            "SELECT lifetime,expires_at FROM expiry WHERE project=?1",
            [p],
            expiry_row,
        )
        .optional()?;
    let row =
        s.db.query_row(
            "SELECT closed_at,name,revision,current,next,auth,max_storage,on_expire,comments,next_comment FROM projects WHERE id=?1",
            [p],
            |r| {
                Ok((
                    r.get::<_, Option<i64>>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, u64>(3)?,
                    r.get::<_, u64>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, u64>(6)?,
                    r.get::<_, ExpiryAction>(7)?,
                    r.get::<_, bool>(8)?,
                    r.get::<_, u64>(9)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(missing)?;
    if ProjectState::at(row.0, expiry.map(|e| e.expires_at), crate::expiry::now())
        != ProjectState::Open
    {
        return Err(missing());
    }
    Ok(Project {
        expiry,
        name: row.1,
        revision: row.2,
        current: row.3,
        next: row.4,
        access: serde_json::from_str(&row.5)?,
        max_storage: row.6,
        on_expire: row.7,
        comments: row.8,
        next_comment: row.9,
    })
}
fn auth(
    s: &Store,
    h: &HeaderMap,
    p: Option<&str>,
    scope: &str,
) -> std::result::Result<(), ApiError> {
    let credential = h
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("basic"))
        .and_then(|(_, v)| STANDARD.decode(v).ok())
        .and_then(|v| String::from_utf8(v).ok());
    if s.admin
        .as_ref()
        .is_some_and(|a| a.matches(credential.as_deref()))
    {
        return Ok(());
    }
    let rule = if scope == "admin" {
        StoredRule::Inherit
    } else {
        let row = project(s, p.ok_or_else(missing)?)?;
        if scope == "view" {
            row.access.view
        } else {
            row.access.write
        }
    };
    let allowed = match rule {
        StoredRule::None => true,
        StoredRule::Inherit => s.admin.is_none(),
        ref r => r.matches(credential.as_deref()),
    };
    if allowed {
        Ok(())
    } else {
        Err(ApiError(
            StatusCode::UNAUTHORIZED,
            "authentication required; supply --basic_auth or SSS_BASIC_AUTH".into(),
        ))
    }
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct NewProject {
    #[serde(default)]
    name: String,
    #[serde(default)]
    auth: PatchAccess,
    expires_in: Option<String>,
    max_storage: Option<String>,
    on_expire: Option<ExpiryAction>,
    #[serde(default)]
    comments: bool,
}
async fn new_project(
    State(state): State<Shared>,
    h: HeaderMap,
    Json(body): Json<NewProject>,
) -> ApiResult {
    let mut s = state.lock().unwrap();
    auth(&s, &h, None, "admin")?;
    if s.quota_poisoned {
        return Err(ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage quota needs recovery; restart server".into(),
        ));
    }
    let next_total = s
        .quota_used
        .checked_add(PROJECT_CHARGE)
        .ok_or_else(|| bad("server storage quota exceeded"))?;
    if next_total > s.max_total_storage {
        return Err(ApiError(
            StatusCode::INSUFFICIENT_STORAGE,
            "server storage quota exceeded".into(),
        ));
    }
    let lifetime = match &body.expires_in {
        Some(v) => crate::expiry::duration(v).map_err(|_| bad("invalid expires_in"))?,
        None => s.default_lifetime,
    };
    let expiry = expiry_for(lifetime).map_err(|_| bad("expiration too large"))?;
    let on_expire = body.on_expire.unwrap_or(s.default_on_expire);
    let max_storage = body
        .max_storage
        .as_deref()
        .map(storage_size)
        .transpose()
        .map_err(|_| bad("invalid max_storage"))?
        .unwrap_or(DEFAULT_PROJECT_MAX_STORAGE as u64);
    if body.name.len() > 256 {
        return Err(bad("name too long"));
    }
    let access = Access {
        view: body.auth.view.unwrap_or_else(|| s.default_view_auth.into()),
        write: body.auth.write.unwrap_or_default(),
    }
    .store()
    .map_err(|_| bad("invalid authentication settings"))?;
    let p = id(6);
    let rev = id(12);
    let tx = s.db.transaction()?;
    tx.execute(
        "INSERT INTO projects(id,name,revision,auth,max_storage,on_expire,comments) VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![
            p,
            body.name,
            rev,
            serde_json::to_string(&access)?,
            max_storage,
            on_expire,
            body.comments,
        ],
    )?;
    if let Some(expiry) = expiry {
        tx.execute(
            "INSERT INTO expiry(project,lifetime,expires_at) VALUES(?1,?2,?3)",
            params![p, expiry.lifetime, expiry.expires_at],
        )?;
    }
    tx.commit()?;
    s.quota_used = next_total;
    s.project_quota_used.insert(p.clone(), PROJECT_CHARGE);
    Ok(Json(
        json!({"id":p,"url":format!("{}/s/{p}/",s.public_url),"expires_at":expiry.map(|e|e.expires_at),"expires_in_seconds":expiry.map(|e|e.lifetime),"max_storage_bytes":max_storage,"on_expire":on_expire,"comments":body.comments}),
    ))
}
#[derive(Default, Deserialize)]
struct ProjectListQuery {
    closed: Option<bool>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum ProjectState {
    Open,
    Closed,
    Expired,
}

impl ProjectState {
    fn at(closed_at: Option<i64>, expires_at: Option<i64>, now: i64) -> Self {
        if expires_at.is_some_and(|at| at <= now) {
            Self::Expired
        } else if closed_at.is_some() {
            Self::Closed
        } else {
            Self::Open
        }
    }
}

async fn list_projects(
    State(state): State<Shared>,
    h: HeaderMap,
    Query(query): Query<ProjectListQuery>,
) -> ApiResult {
    let s = state.lock().unwrap();
    auth(&s, &h, None, "admin")?;
    project_list(&s, query.closed == Some(true), crate::expiry::now())
}

fn project_list(s: &Store, closed: bool, now: i64) -> ApiResult {
    if closed {
        let mut q = s
            .db
            .prepare("SELECT projects.id,projects.name,projects.current,projects.closed_at,expiry.lifetime,expiry.expires_at,projects.on_expire,projects.comments FROM projects LEFT JOIN expiry ON expiry.project=projects.id WHERE (projects.closed_at IS NOT NULL OR expiry.expires_at <= ?1) AND (expiry.expires_at IS NULL OR expiry.expires_at > ?1 OR projects.on_expire='retain') ORDER BY projects.id")?;
        let rows = q
            .query_map([now], |r| {
                let expires_at: Option<i64> = r.get(5)?;
                let closed_at = r.get(3)?;
                let state = ProjectState::at(closed_at, expires_at, now);
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "name": r.get::<_, String>(1)?,
                    "version": r.get::<_, u64>(2)?,
                    "state": state,
                    "closed_at": closed_at,
                    "expires_in_seconds": r.get::<_, Option<i64>>(4)?,
                    "expires_at": expires_at,
                    "on_expire": r.get::<_, ExpiryAction>(6)?,
                    "comments": r.get::<_, bool>(7)?
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        return Ok(Json(json!({"projects": rows})));
    }
    let mut q = s
        .db
        .prepare("SELECT projects.id,projects.name,projects.current,expiry.lifetime,expiry.expires_at,projects.on_expire,projects.comments FROM projects LEFT JOIN expiry ON expiry.project=projects.id WHERE projects.closed_at IS NULL AND (expiry.expires_at IS NULL OR expiry.expires_at > ?1) ORDER BY projects.id")?;
    let rows = q
        .query_map([now], |r| {
            Ok(json!({
                "id":r.get::<_,String>(0)?,
                "name":r.get::<_,String>(1)?,
                "version":r.get::<_,u64>(2)?,
                "expires_in_seconds":r.get::<_,Option<i64>>(3)?,
                "expires_at":r.get::<_,Option<i64>>(4)?,
                "on_expire":r.get::<_,ExpiryAction>(5)?,
                "comments":r.get::<_,bool>(6)?
            }))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(Json(json!({"projects":rows})))
}
async fn close_project(
    State(state): State<Shared>,
    Path(p): Path<String>,
    h: HeaderMap,
) -> ApiResult {
    let s = state.lock().unwrap();
    auth(&s, &h, None, "admin")?;
    let row: Option<(Option<i64>, Option<i64>)> = s
        .db
        .query_row(
            "SELECT projects.closed_at,expiry.expires_at FROM projects LEFT JOIN expiry ON expiry.project=projects.id WHERE projects.id=?1",
            [&p],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let (closed_at, expires_at) = row.ok_or_else(missing)?;
    let now = crate::expiry::now();
    if ProjectState::at(closed_at, expires_at, now) == ProjectState::Expired {
        return Err(missing());
    }
    let changed = closed_at.is_none();
    let closed_at = match closed_at {
        Some(value) => value,
        None => {
            s.db.execute(
                "UPDATE projects SET closed_at=?1 WHERE id=?2",
                params![now, p],
            )?;
            now
        }
    };
    Ok(Json(
        json!({"project":p,"state":"closed","closed_at":closed_at,"changed":changed}),
    ))
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ResumeProject {
    expires_in: Option<String>,
}
struct ResumeState {
    closed_at: Option<i64>,
    version: u64,
    comments: bool,
    on_expire: ExpiryAction,
    lifetime: Option<i64>,
    expires_at: Option<i64>,
}
async fn resume_project(
    State(state): State<Shared>,
    Path(p): Path<String>,
    h: HeaderMap,
    body: Bytes,
) -> ApiResult {
    let mut s = state.lock().unwrap();
    auth(&s, &h, None, "admin")?;
    let request: ResumeProject = if body.iter().all(u8::is_ascii_whitespace) {
        ResumeProject::default()
    } else {
        serde_json::from_slice(&body).map_err(|_| bad("invalid resume request"))?
    };
    let requested_lifetime = request
        .expires_in
        .as_deref()
        .map(|value| crate::expiry::duration(value).map_err(|_| bad("invalid expires_in")))
        .transpose()?;
    let row: Option<ResumeState> = s
        .db
        .query_row(
            "SELECT projects.closed_at,projects.current,projects.comments,projects.on_expire,expiry.lifetime,expiry.expires_at FROM projects LEFT JOIN expiry ON expiry.project=projects.id WHERE projects.id=?1",
            [&p],
            |r| {
                Ok(ResumeState {
                    closed_at: r.get(0)?,
                    version: r.get(1)?,
                    comments: r.get(2)?,
                    on_expire: r.get(3)?,
                    lifetime: r.get(4)?,
                    expires_at: r.get(5)?,
                })
            },
        )
        .optional()?;
    let ResumeState {
        closed_at,
        version,
        comments,
        on_expire,
        lifetime: old_lifetime,
        expires_at: old_expires_at,
    } = row.ok_or_else(missing)?;
    let now = crate::expiry::now();
    let state = ProjectState::at(closed_at, old_expires_at, now);
    if state == ProjectState::Expired && matches!(on_expire, ExpiryAction::Delete) {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "project expired with on_expire=delete and cannot be resumed".into(),
        ));
    }
    let changed = state != ProjectState::Open;
    let (lifetime, expires_at) = if changed {
        let lifetime = requested_lifetime.unwrap_or(old_lifetime);
        let expires_at = lifetime
            .map(|seconds| {
                now.checked_add(seconds)
                    .ok_or_else(|| bad("expiration too large"))
            })
            .transpose()?;
        let tx = s.db.transaction()?;
        tx.execute("UPDATE projects SET closed_at=NULL WHERE id=?1", [&p])?;
        if request.expires_in.is_some() {
            tx.execute("DELETE FROM expiry WHERE project=?1", [&p])?;
            if let (Some(lifetime), Some(expires_at)) = (lifetime, expires_at) {
                tx.execute(
                    "INSERT INTO expiry(project,lifetime,expires_at) VALUES(?1,?2,?3)",
                    params![p, lifetime, expires_at],
                )?;
            }
        } else if let Some(expires_at) = expires_at {
            tx.execute(
                "UPDATE expiry SET expires_at=?1 WHERE project=?2",
                params![expires_at, p],
            )?;
        }
        tx.commit()?;
        (lifetime, expires_at)
    } else {
        (old_lifetime, old_expires_at)
    };
    Ok(Json(json!({
        "project": p,
        "state": "open",
        "changed": changed,
        "url": format!("{}/s/{p}/", s.public_url),
        "version": version,
        "version_url": if version == 0 { Value::Null } else { json!(format!("{}/s/{p}/versions/{version}/", s.public_url)) },
        "expires_in_seconds": lifetime,
        "expires_at": expires_at,
        "on_expire": on_expire,
        "comments": comments
    })))
}
fn summary(s: &Store, p: &str, row: &Project) -> Value {
    json!({"project":p,"expires_at":row.expiry.map(|e|e.expires_at),"expires_in_seconds":row.expiry.map(|e|e.lifetime),"max_storage_bytes":row.max_storage,"on_expire":row.on_expire,"name":row.name,"revision":row.revision,"version":row.current,"url":format!("{}/s/{p}/",s.public_url),"version_url":if row.current==0 {Value::Null}else{json!(format!("{}/s/{p}/versions/{}/",s.public_url,row.current))}})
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
    body: String,
    status: CommentStatus,
    created_at: i64,
    updated_at: i64,
}
impl Comment {
    fn json(&self) -> Value {
        json!({
            "number": self.number,
            "version": self.version,
            "path": self.path,
            "selector": self.selector,
            "element_text": self.element_text,
            "element_html": self.element_html,
            "selected_text": self.selected_text,
            "viewport": {"width": self.viewport_width, "height": self.viewport_height},
            "body": self.body,
            "status": self.status.as_str(),
            "fixed_in": self.status.fixed_in(),
            "created_at": self.created_at,
            "updated_at": self.updated_at,
        })
    }
}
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
    })
}
const COMMENT_COLUMNS: &str = "number,version,path,selector,element_text,element_html,selected_text,viewport_width,viewport_height,body,status,fixed_in,created_at,updated_at";
fn open_comment_count(db: &Connection, p: &str) -> Result<u64> {
    Ok(db.query_row(
        "SELECT count(*) FROM comments WHERE project=?1 AND status='open'",
        [p],
        |row| row.get(0),
    )?)
}
fn all_comments(db: &Connection, p: &str) -> Result<Vec<Comment>> {
    let mut statement = db.prepare(&format!(
        "SELECT {COMMENT_COLUMNS} FROM comments WHERE project=?1 ORDER BY number"
    ))?;
    let comments = statement
        .query_map([p], comment_from_row)?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(comments)
}
fn find_comment(db: &Connection, p: &str, number: u64) -> Result<Option<Comment>> {
    Ok(db
        .query_row(
            &format!("SELECT {COMMENT_COLUMNS} FROM comments WHERE project=?1 AND number=?2"),
            params![p, number],
            comment_from_row,
        )
        .optional()?)
}
fn view_project(
    s: &Store,
    h: &HeaderMap,
    p: &str,
    require_comments: bool,
) -> Result<Project, ApiError> {
    auth(s, h, Some(p), "view")?;
    let row = project(s, p)?;
    if require_comments && !row.comments {
        return Err(missing());
    }
    Ok(row)
}
fn same_origin_request(h: &HeaderMap, public_url: &str) -> Result<(), ApiError> {
    let rejected = || {
        Err(ApiError(
            StatusCode::FORBIDDEN,
            "cross-site request rejected".into(),
        ))
    };
    if let Some(site) = h.get("sec-fetch-site") {
        if !site.as_bytes().eq_ignore_ascii_case(b"same-origin") {
            return rejected();
        }
    }
    let Some(origin) = h.get("origin") else {
        return Ok(());
    };
    let Some(origin) = origin
        .to_str()
        .ok()
        .and_then(|value| url::Url::parse(value).ok())
    else {
        return rejected();
    };
    let origin_authority = match (origin.host_str(), origin.port()) {
        (Some(host), Some(port)) => format!("{host}:{port}"),
        (Some(host), None) => host.to_owned(),
        (None, _) => return rejected(),
    };
    let host_matches = h
        .get("host")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|host| origin_authority.eq_ignore_ascii_case(host));
    // A reverse proxy such as Tailscale Serve may rewrite Host to the
    // loopback upstream, so the configured public URL also counts as ours.
    let public_matches =
        url::Url::parse(public_url).is_ok_and(|public| public.origin() == origin.origin());
    if host_matches || public_matches {
        Ok(())
    } else {
        rejected()
    }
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
fn validate_comment_text(value: &str, min: usize, max: usize) -> bool {
    let count = value.chars().count();
    (min..=max).contains(&count)
}
fn clean_comment_body(body: String) -> Result<String, ApiError> {
    let body = body.trim().to_owned();
    if validate_comment_text(&body, 1, 4000) {
        Ok(body)
    } else {
        Err(bad("body must contain 1 to 4000 characters"))
    }
}
fn validate_new_comment(body: NewComment) -> Result<(NewComment, String), ApiError> {
    if !valid_path(&body.path) {
        return Err(bad("invalid path"));
    }
    if !validate_comment_text(&body.selector, 1, 1000) {
        return Err(bad("selector must contain 1 to 1000 characters"));
    }
    if !validate_comment_text(&body.element_text, 0, 500) {
        return Err(bad("element_text must contain at most 500 characters"));
    }
    if !validate_comment_text(&body.element_html, 0, 2000) {
        return Err(bad("element_html must contain at most 2000 characters"));
    }
    if body
        .selected_text
        .as_deref()
        .is_some_and(|text| !validate_comment_text(text, 1, 1000))
    {
        return Err(bad("selected_text must contain 1 to 1000 characters"));
    }
    if !(1..=100_000).contains(&body.viewport.width)
        || !(1..=100_000).contains(&body.viewport.height)
    {
        return Err(bad("viewport dimensions must be between 1 and 100000"));
    }
    let clean_body = clean_comment_body(body.body.clone())?;
    Ok((body, clean_body))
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
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PatchComment {
    #[serde(default)]
    status: PatchField<String>,
    #[serde(default)]
    fixed_in: PatchField<u64>,
    #[serde(default)]
    body: PatchField<String>,
}
fn parse_comment_body<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, ApiError> {
    serde_json::from_value(value).map_err(|_| bad("invalid comment request"))
}
fn require_existing_version(s: &Store, p: &str, version: u64) -> Result<(), ApiError> {
    let exists: bool = s.db.query_row(
        "SELECT EXISTS(SELECT 1 FROM versions WHERE project=?1 AND number=?2)",
        params![p, version],
        |row| row.get(0),
    )?;
    if exists {
        Ok(())
    } else {
        Err(bad("version does not exist"))
    }
}
fn insert_comment(
    s: &mut Store,
    p: &str,
    body: NewComment,
    clean_body: String,
) -> Result<Comment, ApiError> {
    require_existing_version(s, p, body.version)?;
    let count: u64 = s.db.query_row(
        "SELECT count(*) FROM comments WHERE project=?1",
        [p],
        |row| row.get(0),
    )?;
    if count >= 1000 {
        return Err(ApiError(
            StatusCode::INSUFFICIENT_STORAGE,
            "comment limit reached".into(),
        ));
    }
    let project_row = project(s, p)?;
    let number = project_row.next_comment;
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
        "INSERT INTO comments(project,number,version,path,selector,element_text,element_html,selected_text,viewport_width,viewport_height,body,status,fixed_in,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,'open',NULL,?12,?12)",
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
            clean_body,
            now,
        ],
    )?;
    tx.commit()?;
    Ok(Comment {
        number,
        version: body.version,
        path: body.path,
        selector: body.selector,
        element_text: body.element_text,
        element_html: body.element_html,
        selected_text: body.selected_text,
        viewport_width: body.viewport.width,
        viewport_height: body.viewport.height,
        body: clean_body,
        status: CommentStatus::Open,
        created_at: now,
        updated_at: now,
    })
}
fn patch_comment(
    s: &mut Store,
    p: &str,
    number: u64,
    patch: PatchComment,
) -> Result<Comment, ApiError> {
    if matches!(patch.status, PatchField::Missing)
        && matches!(patch.fixed_in, PatchField::Missing)
        && matches!(patch.body, PatchField::Missing)
    {
        return Err(bad("specify status, fixed_in, or body"));
    }
    let mut comment = find_comment(&s.db, p, number)?.ok_or_else(missing)?;
    let updated_body = match patch.body {
        PatchField::Missing => comment.body.clone(),
        PatchField::Null => return Err(bad("body must be a string")),
        PatchField::Value(body) => clean_comment_body(body)?,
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
    let updated_at = crate::expiry::now();
    s.db.execute(
        "UPDATE comments SET body=?1,status=?2,fixed_in=?3,updated_at=?4 WHERE project=?5 AND number=?6",
        params![
            updated_body,
            status.as_str(),
            status.fixed_in(),
            updated_at,
            p,
            number,
        ],
    )?;
    comment.body = updated_body;
    comment.status = status;
    comment.updated_at = updated_at;
    Ok(comment)
}
async fn viewer_comments_js(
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
        include_str!("comments.js"),
    )
        .into_response()
}
async fn viewer_comments(
    State(state): State<Shared>,
    Path(p): Path<String>,
    h: HeaderMap,
) -> ApiResult {
    let s = state.lock().unwrap();
    view_project(&s, &h, &p, true)?;
    let comments = all_comments(&s.db, &p)?;
    Ok(Json(
        json!({"comments":comments.iter().map(Comment::json).collect::<Vec<_>>()}),
    ))
}
async fn create_viewer_comment(
    State(state): State<Shared>,
    Path(p): Path<String>,
    h: HeaderMap,
    Json(value): Json<Value>,
) -> Result<Response, ApiError> {
    let mut s = state.lock().unwrap();
    same_origin_request(&h, &s.public_url)?;
    view_project(&s, &h, &p, true)?;
    let body: NewComment = parse_comment_body(value)?;
    let (body, clean_body) = validate_new_comment(body)?;
    let comment = insert_comment(&mut s, &p, body, clean_body)?;
    Ok((StatusCode::CREATED, Json(comment.json())).into_response())
}
async fn viewer_patch_comment(
    State(state): State<Shared>,
    Path((p, number)): Path<(String, u64)>,
    h: HeaderMap,
    Json(value): Json<Value>,
) -> ApiResult {
    let mut s = state.lock().unwrap();
    same_origin_request(&h, &s.public_url)?;
    view_project(&s, &h, &p, true)?;
    let patch = parse_comment_body(value)?;
    Ok(Json(patch_comment(&mut s, &p, number, patch)?.json()))
}
async fn delete_viewer_comment(
    State(state): State<Shared>,
    Path((p, number)): Path<(String, u64)>,
    h: HeaderMap,
) -> ApiResult {
    let s = state.lock().unwrap();
    same_origin_request(&h, &s.public_url)?;
    view_project(&s, &h, &p, true)?;
    let deleted = s.db.execute(
        "DELETE FROM comments WHERE project=?1 AND number=?2",
        params![p, number],
    )?;
    if deleted == 0 {
        return Err(missing());
    }
    Ok(Json(json!({"deleted":true,"number":number})))
}
#[derive(Deserialize)]
struct CommentListQuery {
    status: Option<String>,
}
async fn publisher_comments(
    State(state): State<Shared>,
    Path(p): Path<String>,
    h: HeaderMap,
    Query(query): Query<CommentListQuery>,
) -> ApiResult {
    let s = state.lock().unwrap();
    auth(&s, &h, Some(&p), "write")?;
    let row = project(&s, &p)?;
    let filter = query.status.as_deref().unwrap_or("open");
    if !matches!(filter, "open" | "resolved" | "all") {
        return Err(bad("status must be open, resolved, or all"));
    }
    let open = open_comment_count(&s.db, &p)?;
    let comments = all_comments(&s.db, &p)?
        .into_iter()
        .filter(|comment| filter == "all" || comment.status.as_str() == filter)
        .map(|comment| comment.json())
        .collect::<Vec<_>>();
    Ok(Json(json!({
        "project":p,
        "current":row.current,
        "comments_enabled":row.comments,
        "open":open,
        "comments":comments,
    })))
}
async fn publisher_patch_comment(
    State(state): State<Shared>,
    Path((p, number)): Path<(String, u64)>,
    h: HeaderMap,
    Json(value): Json<Value>,
) -> ApiResult {
    let mut s = state.lock().unwrap();
    auth(&s, &h, Some(&p), "write")?;
    project(&s, &p)?;
    let patch = parse_comment_body(value)?;
    Ok(Json(patch_comment(&mut s, &p, number, patch)?.json()))
}
async fn manifest(State(state): State<Shared>, Path(p): Path<String>, h: HeaderMap) -> ApiResult {
    let s = state.lock().unwrap();
    auth(&s, &h, Some(&p), "write")?;
    let row = project(&s, &p)?;
    let mut value = summary(&s, &p, &row);
    value["files"] = json!(if row.current == 0 {
        BTreeMap::new()
    } else {
        files(
            &s.root
                .join("projects")
                .join(&p)
                .join(row.current.to_string()),
        )?
    });
    Ok(Json(value))
}
fn files(root: &FsPath) -> Result<BTreeMap<String, String>> {
    let mut result = BTreeMap::new();
    for e in walkdir::WalkDir::new(root).follow_links(false) {
        let e = e?;
        if e.file_type().is_symlink() {
            bail!("symlink in storage")
        };
        if e.file_type().is_file() {
            let path = e
                .path()
                .strip_prefix(root)?
                .to_str()
                .context("non UTF-8 path")?
                .replace('\\', "/");
            result.insert(path, hash(&fs::read(e.path())?));
        }
    }
    Ok(result)
}
fn charged_file_size(size: u64) -> Result<u64> {
    let blocks = size
        .checked_add(ENTRY_CHARGE - 1)
        .context("stored size overflow")?
        / ENTRY_CHARGE;
    blocks
        .checked_mul(ENTRY_CHARGE)
        .context("stored size overflow")?
        .checked_add(ENTRY_CHARGE)
        .context("stored size overflow")
}
fn quota_used(root: &FsPath, version_depth: usize) -> Result<u64> {
    if !root.exists() {
        return Ok(0);
    }
    let mut total = 0u64;
    for entry in walkdir::WalkDir::new(root).follow_links(false) {
        let entry = entry?;
        if entry.file_type().is_symlink() {
            bail!("symlink in storage")
        }
        let charge = if entry.depth() == 0 {
            0
        } else if entry.file_type().is_dir() && entry.depth() == version_depth {
            VERSION_CHARGE
        } else if entry.file_type().is_dir() {
            ENTRY_CHARGE
        } else if entry.file_type().is_file() {
            charged_file_size(entry.metadata()?.len())?
        } else {
            bail!("unexpected entry in storage")
        };
        total = total.checked_add(charge).context("stored size overflow")?;
    }
    Ok(total)
}
fn rebuild_quota(s: &mut Store) -> Result<()> {
    let mut query = s.db.prepare("SELECT id FROM projects")?;
    let ids = query
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut projects = BTreeMap::new();
    let mut total = 0u64;
    for id in ids {
        let used = PROJECT_CHARGE
            .checked_add(quota_used(&s.root.join("projects").join(&id), 1)?)
            .context("project quota overflow")?;
        total = total.checked_add(used).context("server quota overflow")?;
        projects.insert(id, used);
    }
    s.project_quota_used = projects;
    s.quota_used = total;
    s.quota_poisoned = false;
    Ok(())
}
fn snapshot_charge(
    old_root: &FsPath,
    desired: &BTreeMap<String, String>,
    decoded: &BTreeMap<String, Vec<u8>>,
) -> Result<u64> {
    let mut total = VERSION_CHARGE;
    let mut directories = BTreeSet::new();
    for path in desired.keys() {
        let size = match decoded.get(path) {
            Some(bytes) => bytes.len() as u64,
            None => fs::metadata(old_root.join(path))?.len(),
        };
        total = total
            .checked_add(charged_file_size(size)?)
            .context("snapshot charge overflow")?;
        let mut parent = FsPath::new(path).parent();
        while let Some(dir) = parent.filter(|dir| !dir.as_os_str().is_empty()) {
            directories.insert(dir.to_path_buf());
            parent = dir.parent();
        }
    }
    total = total
        .checked_add(directories.len() as u64 * ENTRY_CHARGE)
        .context("snapshot charge overflow")?;
    Ok(total)
}
#[derive(Deserialize)]
struct Update {
    mode: String,
    #[serde(default)]
    files: BTreeMap<String, String>,
    keep: Option<Vec<String>>,
    delete: Option<Vec<String>>,
    base_revision: Option<String>,
}
async fn update(
    State(state): State<Shared>,
    Path(p): Path<String>,
    h: HeaderMap,
    Json(body): Json<Update>,
) -> ApiResult {
    if !matches!(body.mode.as_str(), "upload" | "sync" | "delete") {
        return Err(bad("invalid mode"));
    }
    let mut s = state.lock().unwrap();
    auth(&s, &h, Some(&p), &body.mode)?;
    if s.quota_poisoned {
        return Err(ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage quota needs recovery; restart server".into(),
        ));
    }
    let row = project(&s, &p)?;
    let old = row.revision.clone();
    if body.base_revision.as_deref() != Some(&old) {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "revision changed; retry operation".into(),
        ));
    }
    if body.files.len() > MAX_FILES
        || body.keep.as_ref().is_some_and(|x| x.len() > MAX_FILES)
        || body.delete.as_ref().is_some_and(|x| x.len() > MAX_FILES)
    {
        return Err(bad("too many files"));
    }
    for path in body
        .files
        .keys()
        .chain(body.keep.iter().flatten())
        .chain(body.delete.iter().flatten())
    {
        if !valid_path(path) {
            return Err(bad("unsafe or excluded path"));
        }
    }
    if body.delete.is_some() && body.mode != "delete" {
        return Err(bad("delete only allowed in delete mode"));
    }
    if body.mode == "sync" && body.keep.is_none() {
        return Err(bad("sync requires keep manifest"));
    }
    if body.mode == "delete" && (!body.files.is_empty() || body.keep.is_some()) {
        return Err(bad("invalid delete request"));
    }
    let old_root = s
        .root
        .join("projects")
        .join(&p)
        .join(row.current.to_string());
    let mut desired = if row.current == 0 {
        BTreeMap::new()
    } else {
        files(&old_root)?
    };
    if let Some(keep) = &body.keep {
        if body.mode != "sync" {
            return Err(bad("keep only allowed in sync"));
        };
        desired.retain(|k, _| keep.contains(k));
    }
    if let Some(del) = &body.delete {
        for k in del {
            desired.remove(k);
        }
    }
    let mut decoded = BTreeMap::new();
    let mut total = 0usize;
    for (k, v) in body.files {
        let bytes = STANDARD.decode(v).map_err(|_| bad("invalid base64"))?;
        total = total
            .checked_add(bytes.len())
            .ok_or_else(|| bad("quota exceeded"))?;
        if total > MAX_BYTES {
            return Err(bad("quota exceeded"));
        };
        desired.insert(k.clone(), hash(&bytes));
        decoded.insert(k, bytes);
    }
    if let Some(keep) = &body.keep {
        if keep.iter().any(|k| !desired.contains_key(k))
            || desired.keys().any(|k| !keep.contains(k))
        {
            return Err(bad("sync manifest must match resulting files"));
        }
    }
    if desired.len() > MAX_FILES {
        return Err(bad("too many files"));
    }
    for k in desired.keys().filter(|k| !decoded.contains_key(*k)) {
        total = total
            .checked_add(usize::try_from(fs::metadata(old_root.join(k))?.len())?)
            .ok_or_else(|| bad("project quota exceeded"))?;
    }
    if total > MAX_BYTES {
        return Err(bad("project quota exceeded"));
    }
    let charge = snapshot_charge(&old_root, &desired, &decoded)?;
    let next_project_bytes = s
        .project_quota_used
        .get(&p)
        .copied()
        .context("missing project quota state")?
        .checked_add(charge)
        .ok_or_else(|| bad("project storage quota exceeded"))?;
    let next_all_bytes = s
        .quota_used
        .checked_add(charge)
        .ok_or_else(|| bad("server storage quota exceeded"))?;
    if next_project_bytes > row.max_storage {
        return Err(ApiError(
            StatusCode::INSUFFICIENT_STORAGE,
            "project storage quota exceeded; delete an old version or raise max_storage".into(),
        ));
    }
    if next_all_bytes > s.max_total_storage {
        return Err(ApiError(
            StatusCode::INSUFFICIENT_STORAGE,
            "server storage quota exceeded; delete old versions or raise max-total-storage".into(),
        ));
    }
    let rev = id(12);
    let version = row.next;
    let root = s.root.join("projects").join(&p).join(version.to_string());
    let result = (|| -> Result<Option<Expiry>> {
        fs::create_dir_all(&root)?;
        for k in desired.keys() {
            let dest = root.join(k);
            fs::create_dir_all(dest.parent().unwrap())?;
            if let Some(bytes) = decoded.get(k) {
                fs::write(dest, bytes)?
            } else {
                fs::copy(old_root.join(k), dest)?;
            }
        }
        let tx = s.db.transaction()?;
        tx.execute(
            "INSERT INTO versions(project,number) VALUES(?1,?2)",
            params![p, version],
        )?;
        tx.execute(
            "UPDATE projects SET revision=?1,current=?2,next=?3 WHERE id=?4",
            params![rev, version, version + 1, p],
        )?;
        let expiry = renew_expiry(&tx, &p)?;
        tx.commit()?;
        Ok(expiry)
    })();
    let expiry = match result {
        Ok(expiry) => expiry,
        Err(e) => {
            if root.exists() && fs::remove_dir_all(&root).is_err() {
                s.quota_poisoned = true;
            }
            return Err(e.into());
        }
    };
    s.quota_used = next_all_bytes;
    s.project_quota_used.insert(p.clone(), next_project_bytes);
    let open_comments = open_comment_count(&s.db, &p)?;
    Ok(Json(
        json!({"project":p,"revision":rev,"version":version,"version_url":format!("{}/s/{p}/versions/{version}/",s.public_url),"files":desired.len(),"bytes":total,"url":format!("{}/s/{p}/",s.public_url),"expires_at":expiry.map(|e|e.expires_at),"open_comments":open_comments}),
    ))
}

async fn delete_project(
    State(state): State<Shared>,
    Path(p): Path<String>,
    h: HeaderMap,
) -> ApiResult {
    let mut s = state.lock().unwrap();
    auth(&s, &h, Some(&p), "write")?;
    project(&s, &p)?;
    s.db.execute("DELETE FROM projects WHERE id=?1", [&p])?;
    let root = s.root.join("projects").join(&p);
    if root.exists() {
        fs::remove_dir_all(root)?;
    }
    if let Some(used) = s.project_quota_used.remove(&p) {
        s.quota_used = s.quota_used.saturating_sub(used);
    }
    Ok(Json(json!({"deleted":p})))
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct PatchAccess {
    view: Option<Rule>,
    write: Option<Rule>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PatchProject {
    name: Option<String>,
    auth: Option<PatchAccess>,
    expires_in: Option<String>,
    max_storage: Option<String>,
    on_expire: Option<ExpiryAction>,
    comments: Option<bool>,
}
async fn config(
    State(state): State<Shared>,
    Path(p): Path<String>,
    h: HeaderMap,
    Json(body): Json<PatchProject>,
) -> ApiResult {
    let mut s = state.lock().unwrap();
    auth(&s, &h, None, "admin")?;
    let row = project(&s, &p)?;
    if body.name.is_none()
        && body.auth.is_none()
        && body.expires_in.is_none()
        && body.max_storage.is_none()
        && body.on_expire.is_none()
        && body.comments.is_none()
    {
        return Err(bad(
            "specify name, auth, expires_in, max_storage, on_expire, or comments",
        ));
    }
    let mut access = row.access;
    if let Some(a) = body.auth {
        if let Some(v) = a.view {
            access.view = v.store().map_err(|_| bad("invalid view authentication"))?;
        }
        if let Some(v) = a.write {
            access.write = v.store().map_err(|_| bad("invalid write authentication"))?;
        }
    }
    let name = body.name.unwrap_or(row.name);
    let max_storage = body
        .max_storage
        .as_deref()
        .map(storage_size)
        .transpose()
        .map_err(|_| bad("invalid max_storage"))?
        .unwrap_or(row.max_storage);
    if name.len() > 256 {
        return Err(bad("name too long"));
    }
    let update_expiry = body.expires_in.is_some();
    let on_expire = body.on_expire.unwrap_or(row.on_expire);
    let comments = body.comments.unwrap_or(row.comments);
    let expiry = match body.expires_in {
        None => row.expiry,
        Some(v) => expiry_for(crate::expiry::duration(&v).map_err(|_| bad("invalid expires_in"))?)
            .map_err(|_| bad("expiration too large"))?,
    };
    let tx = s.db.transaction()?;
    tx.execute(
        "UPDATE projects SET name=?1,auth=?2,max_storage=?3,on_expire=?4,comments=?5 WHERE id=?6",
        params![
            name,
            serde_json::to_string(&access)?,
            max_storage,
            on_expire,
            comments,
            p,
        ],
    )?;
    if update_expiry {
        tx.execute("DELETE FROM expiry WHERE project=?1", [&p])?;
        if let Some(expiry) = expiry {
            tx.execute(
                "INSERT INTO expiry(project,lifetime,expires_at) VALUES(?1,?2,?3)",
                params![p, expiry.lifetime, expiry.expires_at],
            )?;
        }
    }
    tx.commit()?;
    Ok(Json(
        json!({"project":p,"updated":true,"expires_at":expiry.map(|e|e.expires_at),"expires_in_seconds":expiry.map(|e|e.lifetime),"max_storage_bytes":max_storage,"on_expire":on_expire,"comments":comments}),
    ))
}
fn access_summary(rule: &StoredRule, admin: bool) -> Value {
    match rule {
        StoredRule::Inherit => json!({"mode":"inherit","authentication_required":admin}),
        StoredRule::None => json!({"mode":"none","authentication_required":false}),
        StoredRule::Basic { username, .. } => {
            json!({"mode":"basic","username":username,"authentication_required":true})
        }
    }
}
async fn info(State(state): State<Shared>, Path(p): Path<String>, h: HeaderMap) -> ApiResult {
    let s = state.lock().unwrap();
    auth(&s, &h, Some(&p), "write")?;
    let row = project(&s, &p)?;
    let mut result = summary(&s, &p, &row);
    result["comments"] = json!(row.comments);
    result["open_comments"] = json!(open_comment_count(&s.db, &p)?);
    let mut total_bytes = 0u64;
    let mut current_bytes = 0u64;
    let mut current_files = 0u64;
    let root = s.root.join("projects").join(&p);
    if root.exists() {
        for entry in walkdir::WalkDir::new(&root).follow_links(false) {
            let e = entry?;
            if e.file_type().is_file() {
                let size = e.metadata()?.len();
                total_bytes += size;
                if e.path().starts_with(root.join(row.current.to_string())) {
                    current_bytes += size;
                    current_files += 1;
                }
            }
        }
    }
    result["files"] = json!(current_files);
    result["bytes"] = json!(current_bytes);
    result["storage_bytes"] = json!(total_bytes);
    result["quota_used_bytes"] = json!(s
        .project_quota_used
        .get(&p)
        .copied()
        .context("missing project quota state")?);
    result["auth"] = json!({"view":access_summary(&row.access.view,s.admin.is_some()),"write":access_summary(&row.access.write,s.admin.is_some())});
    Ok(Json(result))
}
async fn status(
    State(state): State<Shared>,
    Extension(update): Extension<UpdateSnapshot>,
    h: HeaderMap,
) -> ApiResult {
    let s = state.lock().unwrap();
    auth(&s, &h, None, "admin")?;
    Ok(Json(
        json!({"version":env!("CARGO_PKG_VERSION"),"authentication_required":s.admin.is_some(),"default_expires_in_seconds":s.default_lifetime,"default_view_auth":s.default_view_auth,"max_total_storage_bytes":s.max_total_storage,"quota_used_bytes":s.quota_used,"default_on_expire":s.default_on_expire,"update":{"server_version":env!("CARGO_PKG_VERSION"),"latest_version":if update.check_enabled {update.latest_version} else {None},"checked_at":if update.check_enabled {update.checked_at} else {None}}}),
    ))
}
async fn snapshot_file(
    State(state): State<Shared>,
    Path((p, n, path)): Path<(String, u64, String)>,
    h: HeaderMap,
) -> Result<Response, ApiError> {
    let s = state.lock().unwrap();
    auth(&s, &h, Some(&p), "write")?;
    project(&s, &p)?;
    has_version(&s, &p, n)?;
    if !valid_path(&path) {
        return Err(bad("unsafe path"));
    }
    let root = s.root.join("projects").join(&p).join(n.to_string());
    let mut full = root;
    for part in path.split('/') {
        full.push(part);
        if fs::symlink_metadata(&full).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(missing());
        }
    }
    let bytes = fs::read(full).map_err(|_| missing())?;
    Ok((
        [
            ("content-type", "application/octet-stream"),
            ("cache-control", "no-store"),
        ],
        bytes,
    )
        .into_response())
}
fn purge_expired(s: &mut Store) -> Result<()> {
    purge_expired_at(s, crate::expiry::now())
}

fn purge_expired_at(s: &mut Store, now: i64) -> Result<()> {
    let mut q =
        s.db.prepare("SELECT project FROM expiry JOIN projects ON projects.id=expiry.project WHERE expires_at <= ?1 AND on_expire=?2")?;
    let ids = q
        .query_map(params![now, ExpiryAction::Delete], |r| {
            r.get::<_, String>(0)
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    for p in ids {
        let result = (|| -> Result<()> {
            let root = s.root.join("projects").join(&p);
            if root.exists() {
                fs::remove_dir_all(root)?;
            }
            s.db.execute("DELETE FROM projects WHERE id=?1", [&p])?;
            Ok(())
        })();
        if let Err(e) = result {
            eprintln!("expiry cleanup failed for {p}; will retry: {e}");
        } else if let Some(used) = s.project_quota_used.remove(&p) {
            s.quota_used = s.quota_used.saturating_sub(used);
        }
    }
    Ok(())
}
async fn versions(State(state): State<Shared>, Path(p): Path<String>, h: HeaderMap) -> ApiResult {
    let s = state.lock().unwrap();
    auth(&s, &h, Some(&p), "write")?;
    let row = project(&s, &p)?;
    let mut q =
        s.db.prepare("SELECT number FROM versions WHERE project=?1 ORDER BY number")?;
    let nums = q
        .query_map([&p], |r| r.get::<_, u64>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(Json(
        json!({"project":p,"current":row.current,"versions":nums}),
    ))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SelectVersion {
    version: u64,
    base_revision: String,
}
fn has_version(s: &Store, p: &str, n: u64) -> std::result::Result<(), ApiError> {
    let exists: bool = s.db.query_row(
        "SELECT EXISTS(SELECT 1 FROM versions WHERE project=?1 AND number=?2)",
        params![p, n],
        |r| r.get(0),
    )?;
    if exists {
        Ok(())
    } else {
        Err(missing())
    }
}
async fn rollback(
    State(state): State<Shared>,
    Path(p): Path<String>,
    h: HeaderMap,
    Json(body): Json<SelectVersion>,
) -> ApiResult {
    let mut s = state.lock().unwrap();
    auth(&s, &h, Some(&p), "write")?;
    let row = project(&s, &p)?;
    if row.revision != body.base_revision {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "revision changed; retry operation".into(),
        ));
    }
    has_version(&s, &p, body.version)?;
    let tx = s.db.transaction()?;
    tx.execute(
        "UPDATE projects SET current=?1,revision=?2 WHERE id=?3",
        params![body.version, id(12), p],
    )?;
    renew_expiry(&tx, &p)?;
    tx.commit()?;
    Ok(Json(summary(&s, &p, &project(&s, &p)?)))
}
async fn delete_version(
    State(state): State<Shared>,
    Path((p, n)): Path<(String, u64)>,
    h: HeaderMap,
) -> ApiResult {
    let mut s = state.lock().unwrap();
    auth(&s, &h, Some(&p), "write")?;
    let row = project(&s, &p)?;
    has_version(&s, &p, n)?;
    if row.current == n {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "cannot delete the current version".into(),
        ));
    }
    let path = s.root.join("projects").join(&p).join(n.to_string());
    let charge = VERSION_CHARGE
        .checked_add(quota_used(&path, usize::MAX)?)
        .context("version charge overflow")?;
    s.db.execute(
        "DELETE FROM versions WHERE project=?1 AND number=?2",
        params![p, n],
    )?;
    fs::remove_dir_all(path)?;
    s.quota_used = s.quota_used.saturating_sub(charge);
    if let Some(used) = s.project_quota_used.get_mut(&p) {
        *used = used.saturating_sub(charge);
    }
    Ok(Json(json!({"project":p,"deleted_version":n})))
}
async fn static_root(State(s): State<Shared>, Path(p): Path<String>, h: HeaderMap) -> Response {
    static_file(s, p, "".into(), h)
}
async fn static_asset(
    State(s): State<Shared>,
    Path((p, path)): Path<(String, String)>,
    h: HeaderMap,
) -> Response {
    static_file(s, p, path, h)
}
fn static_file(state: Shared, p: String, path: String, h: HeaderMap) -> Response {
    let s = state.lock().unwrap();
    if let Err(e) = auth(&s, &h, Some(&p), "view") {
        return e.into_response();
    }
    let row = match project(&s, &p) {
        Ok(r) => r,
        Err(e) => return e.into_response(),
    };
    let (n, mut path) = if let Some(rest) = path.strip_prefix("versions/") {
        let Some((version, path)) = rest.split_once('/') else {
            return missing().into_response();
        };
        let Ok(n) = version.parse::<u64>() else {
            return missing().into_response();
        };
        if n.to_string() != version || has_version(&s, &p, n).is_err() {
            return missing().into_response();
        }
        (n, path.to_owned())
    } else {
        (row.current, path)
    };
    if path.is_empty() || path.ends_with('/') {
        path.push_str("index.html")
    }
    if n == 0 || !valid_path(&path) {
        return missing().into_response();
    }
    let root = s.root.join("projects").join(&p).join(n.to_string());
    let mut full = root.clone();
    for part in path.split('/') {
        full.push(part);
        if fs::symlink_metadata(&full).is_ok_and(|m| m.file_type().is_symlink()) {
            return missing().into_response();
        }
    }
    let Ok(data) = fs::read(&full) else {
        return missing().into_response();
    };
    let content_type = mime_guess::from_path(&path)
        .first_or_octet_stream()
        .to_string();
    let data = if row.comments && content_type == "text/html" {
        inject_comment_script(data, &p, n, &path)
    } else {
        data
    };
    (
        [
            ("content-type", content_type),
            ("cache-control", "no-store".into()),
            ("x-content-type-options", "nosniff".into()),
            (
                "content-security-policy",
                "frame-ancestors 'self'; worker-src 'none'".into(),
            ),
            ("referrer-policy", "no-referrer".into()),
        ],
        data,
    )
        .into_response()
}
fn escape_html_attribute(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        escaped.push_str(match character {
            '&' => "&amp;",
            '"' => "&quot;",
            '\'' => "&#39;",
            '<' => "&lt;",
            '>' => "&gt;",
            _ => {
                escaped.push(character);
                continue;
            }
        });
    }
    escaped
}
fn inject_comment_script(mut html: Vec<u8>, project: &str, version: u64, path: &str) -> Vec<u8> {
    let tag = format!(
        "<script src=\"/s/{}/_sss/comments.js\" data-sss-project=\"{}\" data-sss-version=\"{}\" data-sss-path=\"{}\" defer></script>",
        escape_html_attribute(project),
        escape_html_attribute(project),
        version,
        escape_html_attribute(path),
    );
    html.extend_from_slice(tag.as_bytes());
    html
}
pub struct ServeOptions<'a> {
    pub default_expires_in: &'a str,
    pub default_on_expire: ExpiryAction,
    pub default_view_auth: DefaultViewAuth,
    pub request_timeout: std::time::Duration,
    pub max_total_storage: &'a str,
    pub update_check: bool,
}

pub async fn serve(
    listen: std::net::SocketAddr,
    root: &FsPath,
    url: &str,
    credential: Option<&str>,
    options: ServeOptions<'_>,
) -> Result<()> {
    let ServeOptions {
        default_expires_in,
        default_on_expire,
        default_view_auth,
        request_timeout,
        max_total_storage,
        update_check,
    } = options;
    if request_timeout.is_zero() {
        bail!("request timeout must be positive")
    }
    let parsed = url::Url::parse(url)?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
        || parsed.path() != "/"
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        bail!("public-url must be an HTTP(S) origin")
    }
    fs::create_dir_all(root)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join("serve.lock"))?;
    fs2::FileExt::try_lock_exclusive(&lock)
        .context("another sss server is using this data directory")?;
    let mut store = open(root, url, credential)?;
    store.default_lifetime = crate::expiry::duration(default_expires_in)?;
    store.default_on_expire = default_on_expire;
    store.default_view_auth = default_view_auth;
    store.max_total_storage = storage_size(max_total_storage)?;
    store.update_check_enabled = update_check;
    purge_expired(&mut store)?;
    // Only remove uncommitted or deleted versions; retained snapshots survive restarts.
    for entry in fs::read_dir(root.join("projects"))? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            bail!("unexpected entry in project storage")
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        for release in fs::read_dir(entry.path())? {
            let release = release?;
            if !release.file_type()?.is_dir() {
                bail!("unexpected version entry")
            }
            let keep = release
                .file_name()
                .to_str()
                .and_then(|n| n.parse::<u64>().ok())
                .is_some_and(|n| has_version(&store, &name, n).is_ok());
            if !keep {
                fs::remove_dir_all(release.path())?
            }
        }
        let exists: bool = store.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
            [&name],
            |r| r.get(0),
        )?;
        if !exists {
            fs::remove_dir(entry.path())?
        }
    }
    rebuild_quota(&mut store)?;
    let state = Arc::new(Mutex::new(store));
    let cleanup = state.clone();
    let janitor = tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(30));
        loop {
            interval.tick().await;
            if let Err(e) = purge_expired(&mut cleanup.lock().unwrap()) {
                eprintln!("expiry cleanup failed: {e}");
            }
        }
    });
    let update_check_task = if update_check {
        let update_state = state.clone();
        crate::notices::release_url().ok().map(|release_url| {
            tokio::spawn(async move {
                let mut interval = tokio::time::interval(crate::notices::CHECK_INTERVAL);
                interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop {
                    interval.tick().await;
                    if let Ok(version) = crate::notices::lookup_latest(&release_url).await {
                        if let Ok(mut store) = update_state.lock() {
                            store.latest_version = Some(version.to_string());
                            store.latest_checked_at = Some(crate::notices::now_unix_seconds());
                        }
                    }
                }
            })
        })
    } else {
        None
    };
    let permits = Arc::new(tokio::sync::Semaphore::new(2));
    let app = Router::new()
        .route(
            "/health",
            get(|| async { Json(json!({"status":"ok","version":env!("CARGO_PKG_VERSION")})) }),
        )
        .route("/api/status", get(status))
        .route("/api/projects", post(new_project).get(list_projects))
        .route("/api/projects/{p}/close", post(close_project))
        .route("/api/projects/{p}/resume", post(resume_project))
        .route("/api/projects/{p}/comments", get(publisher_comments))
        .route(
            "/api/projects/{p}/comments/{n}",
            patch(publisher_patch_comment),
        )
        .route(
            "/api/projects/{p}",
            get(info).patch(config).delete(delete_project),
        )
        .route("/api/projects/{p}/manifest", get(manifest))
        .route("/api/projects/{p}/versions", get(versions).post(update))
        .route(
            "/api/projects/{p}/versions/{n}",
            axum::routing::delete(delete_version),
        )
        .route(
            "/api/projects/{p}/versions/{n}/files/{*path}",
            get(snapshot_file),
        )
        .route("/api/projects/{p}/current", axum::routing::put(rollback))
        .route("/s/{p}/_sss/comments.js", get(viewer_comments_js))
        .route(
            "/s/{p}/_sss/comments",
            get(viewer_comments).post(create_viewer_comment),
        )
        .route(
            "/s/{p}/_sss/comments/{n}",
            patch(viewer_patch_comment).delete(delete_viewer_comment),
        )
        .route("/s/{p}/", get(static_root))
        .route("/s/{p}/{*path}", get(static_asset))
        .layer(DefaultBodyLimit::max(72 * 1024 * 1024))
        .layer(axum::middleware::from_fn(
            move |request: axum::extract::Request, next: axum::middleware::Next| {
                let permits = permits.clone();
                async move {
                    let Ok(_permit) = permits.try_acquire_owned() else {
                        return (StatusCode::SERVICE_UNAVAILABLE, "server busy; retry")
                            .into_response();
                    };
                    match tokio::time::timeout(request_timeout, next.run(request)).await {
                        Ok(response) => response,
                        Err(_) => {
                            (StatusCode::REQUEST_TIMEOUT, "request timed out").into_response()
                        }
                    }
                }
            },
        ))
        .layer(axum::middleware::from_fn({
            let update_state = state.clone();
            move |mut request: axum::extract::Request, next: axum::middleware::Next| {
                let update_state = update_state.clone();
                async move {
                    let path = request.uri().path().to_owned();
                    let update_path = path == "/health" || path.starts_with("/api/");
                    let snapshot = if update_path {
                        update_state.lock().ok().map(|store| UpdateSnapshot {
                            check_enabled: store.update_check_enabled,
                            latest_version: store.latest_version.clone(),
                            checked_at: store.latest_checked_at,
                        })
                    } else {
                        None
                    };
                    if let Some(snapshot) = &snapshot {
                        request.extensions_mut().insert(snapshot.clone());
                    }
                    let mut response = next.run(request).await;
                    if let Some(snapshot) = snapshot {
                        response
                            .headers_mut()
                            .insert("x-sss-version", env!("CARGO_PKG_VERSION").parse().unwrap());
                        if snapshot.check_enabled {
                            if let (Some(version), Some(checked_at)) =
                                (&snapshot.latest_version, snapshot.checked_at)
                            {
                                if let Ok(value) = version.parse() {
                                    response.headers_mut().insert("x-sss-latest-version", value);
                                    response.headers_mut().insert(
                                        "x-sss-latest-checked-at",
                                        checked_at.to_string().parse().unwrap(),
                                    );
                                }
                            }
                        }
                    }
                    response
                }
            }
        }))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind(listen).await?;
    eprintln!("sss listening on {}", listener.local_addr()?);
    let served = axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await;
    janitor.abort();
    if let Some(task) = update_check_task {
        task.abort();
    }
    served?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_lists_and_purge_match_lifecycle_at_the_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = open(dir.path(), "http://localhost", None).unwrap();
        let now = 100;
        let mut expected_open = Vec::new();
        let mut expected_closed = Vec::new();
        let mut expected_kept = Vec::new();
        let mut id = 0;
        for closed_at in [None, Some(50)] {
            for expires_at in [None, Some(99), Some(100), Some(101)] {
                for action in [ExpiryAction::Delete, ExpiryAction::Retain] {
                    id += 1;
                    let key = format!("p{id:02}");
                    store.db.execute("INSERT INTO projects(id,name,revision,auth,closed_at,on_expire) VALUES(?1,'test','rev','{}',?2,?3)", params![key, closed_at, action]).unwrap();
                    if let Some(at) = expires_at {
                        store
                            .db
                            .execute("INSERT INTO expiry VALUES(?1,10,?2)", params![key, at])
                            .unwrap();
                    }
                    let state = ProjectState::at(closed_at, expires_at, now);
                    if state == ProjectState::Expired && matches!(action, ExpiryAction::Delete) {
                        continue;
                    }
                    expected_kept.push(key.clone());
                    if state == ProjectState::Open {
                        expected_open.push(json!(key));
                    } else {
                        expected_closed.push(json!([key, state]));
                    }
                }
            }
        }
        let open = project_list(&store, false, now).unwrap().0;
        let closed = project_list(&store, true, now).unwrap().0;
        assert_eq!(
            open["projects"]
                .as_array()
                .unwrap()
                .iter()
                .map(|row| row["id"].clone())
                .collect::<Vec<_>>(),
            expected_open
        );
        assert_eq!(
            closed["projects"]
                .as_array()
                .unwrap()
                .iter()
                .map(|row| json!([row["id"], row["state"]]))
                .collect::<Vec<_>>(),
            expected_closed
        );
        purge_expired_at(&mut store, now).unwrap();
        let mut query = store
            .db
            .prepare("SELECT id FROM projects ORDER BY id")
            .unwrap();
        let kept = query
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(kept, expected_kept);
    }

    #[test]
    fn storage_sizes_reject_zero_and_overflow() {
        assert_eq!(storage_size("500MiB").unwrap(), 500 * 1024 * 1024);
        assert_eq!(storage_size("10GiB").unwrap(), 10 * 1024 * 1024 * 1024);
        for value in ["0B", "-1B", "1MB", "1.5MiB", "9223372036854775808B"] {
            assert!(storage_size(value).is_err(), "{value}");
        }
    }

    #[test]
    fn upgrades_existing_projects_without_deleting_versions() {
        let dir = tempfile::tempdir().unwrap();
        let db = Connection::open(dir.path().join("sss.db")).unwrap();
        db.execute_batch("CREATE TABLE projects(id TEXT PRIMARY KEY,name TEXT NOT NULL,revision TEXT NOT NULL,current INTEGER NOT NULL DEFAULT 0,next INTEGER NOT NULL DEFAULT 1,auth TEXT NOT NULL); CREATE TABLE versions(project TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,number INTEGER NOT NULL,PRIMARY KEY(project,number)); PRAGMA user_version=2;").unwrap();
        db.execute(
            "INSERT INTO projects(id,name,revision,current,next,auth) VALUES('abc','existing','rev',1,2,?1)",
            [serde_json::to_string(&Access::default().store().unwrap()).unwrap()],
        )
        .unwrap();
        db.execute("INSERT INTO versions(project,number) VALUES('abc',1)", [])
            .unwrap();
        drop(db);

        let store = open(dir.path(), "http://localhost:8080", None).unwrap();
        assert_eq!(
            project(&store, "abc").unwrap().max_storage,
            500 * 1024 * 1024
        );
        assert_eq!(
            store
                .db
                .query_row("SELECT count(*) FROM versions", [], |r| r.get::<_, u64>(0))
                .unwrap(),
            1
        );
        assert_eq!(
            store
                .db
                .query_row("PRAGMA user_version", [], |r| r.get::<_, u64>(0))
                .unwrap(),
            6
        );
    }

    #[test]
    fn upgrades_format_four_projects_with_existing_rows() {
        let dir = tempfile::tempdir().unwrap();
        let db = Connection::open(dir.path().join("sss.db")).unwrap();
        db.execute_batch("CREATE TABLE projects(id TEXT PRIMARY KEY,name TEXT NOT NULL,revision TEXT NOT NULL,current INTEGER NOT NULL DEFAULT 0,next INTEGER NOT NULL DEFAULT 1,auth TEXT NOT NULL,max_storage INTEGER NOT NULL DEFAULT 524288000 CHECK(max_storage>0),on_expire TEXT NOT NULL DEFAULT 'delete' CHECK(on_expire IN ('delete','retain'))); CREATE TABLE versions(project TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,number INTEGER NOT NULL,PRIMARY KEY(project,number)); CREATE TABLE expiry(project TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,lifetime INTEGER NOT NULL CHECK(lifetime>0),expires_at INTEGER NOT NULL); PRAGMA user_version=4;").unwrap();
        let access = serde_json::to_string(&Access::default().store().unwrap()).unwrap();
        db.execute(
            "INSERT INTO projects(id,name,revision,current,next,auth,max_storage,on_expire) VALUES('v4','kept','rev-v4',2,3,?1,777777,'retain')",
            [access],
        )
        .unwrap();
        db.execute(
            "INSERT INTO versions(project,number) VALUES('v4',1),('v4',2)",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO expiry(project,lifetime,expires_at) VALUES('v4',3600,2000000000)",
            [],
        )
        .unwrap();
        drop(db);

        let store = open(dir.path(), "http://localhost:8080", None).unwrap();
        let project = project(&store, "v4").unwrap();
        assert_eq!(project.current, 2);
        assert!(!project.comments);
        assert_eq!(project.next_comment, 1);
        assert_eq!(project.max_storage, 777777);
        assert!(matches!(project.on_expire, ExpiryAction::Retain));
        assert_eq!(
            store
                .db
                .query_row(
                    "SELECT count(*) FROM versions WHERE project='v4'",
                    [],
                    |r| r.get::<_, u64>(0)
                )
                .unwrap(),
            2
        );
        assert_eq!(
            store
                .db
                .query_row("SELECT lifetime FROM expiry WHERE project='v4'", [], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap(),
            3600
        );
        assert_eq!(
            store
                .db
                .query_row("PRAGMA user_version", [], |r| r.get::<_, u64>(0))
                .unwrap(),
            6
        );
    }

    #[test]
    fn upgrades_format_five_projects_preserving_data() {
        let dir = tempfile::tempdir().unwrap();
        let db = Connection::open(dir.path().join("sss.db")).unwrap();
        db.execute_batch("CREATE TABLE projects(id TEXT PRIMARY KEY,name TEXT NOT NULL,revision TEXT NOT NULL,current INTEGER NOT NULL DEFAULT 0,next INTEGER NOT NULL DEFAULT 1,auth TEXT NOT NULL,max_storage INTEGER NOT NULL DEFAULT 524288000 CHECK(max_storage>0),on_expire TEXT NOT NULL DEFAULT 'delete' CHECK(on_expire IN ('delete','retain')),comments INTEGER NOT NULL DEFAULT 0 CHECK(comments IN (0,1)),next_comment INTEGER NOT NULL DEFAULT 1); CREATE TABLE versions(project TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,number INTEGER NOT NULL,PRIMARY KEY(project,number)); CREATE TABLE expiry(project TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,lifetime INTEGER NOT NULL CHECK(lifetime>0),expires_at INTEGER NOT NULL); CREATE TABLE comments(project TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,number INTEGER NOT NULL,version INTEGER NOT NULL,path TEXT NOT NULL,selector TEXT NOT NULL,element_text TEXT NOT NULL,element_html TEXT NOT NULL,selected_text TEXT,viewport_width INTEGER NOT NULL,viewport_height INTEGER NOT NULL,body TEXT NOT NULL,status TEXT NOT NULL CHECK(status IN ('open','resolved')),fixed_in INTEGER,created_at INTEGER NOT NULL,updated_at INTEGER NOT NULL,PRIMARY KEY(project,number)); PRAGMA user_version=5;").unwrap();
        let access = serde_json::to_string(&Access::default().store().unwrap()).unwrap();
        db.execute(
            "INSERT INTO projects(id,name,revision,current,next,auth,max_storage,on_expire,comments,next_comment) VALUES('v5','kept','rev-v5',2,3,?1,777777,'retain',1,2)",
            [access],
        )
        .unwrap();
        db.execute(
            "INSERT INTO versions(project,number) VALUES('v5',1),('v5',2)",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO expiry(project,lifetime,expires_at) VALUES('v5',3600,?1)",
            [crate::expiry::now() + 3600],
        )
        .unwrap();
        db.execute(
            "INSERT INTO comments(project,number,version,path,selector,element_text,element_html,selected_text,viewport_width,viewport_height,body,status,fixed_in,created_at,updated_at) VALUES('v5',1,2,'index.html','main > h1','Title','<h1>Title</h1>',NULL,390,844,'keep this comment','open',NULL,100,101)",
            [],
        )
        .unwrap();
        drop(db);

        let store = open(dir.path(), "http://localhost:8080", None).unwrap();
        let project = project(&store, "v5").unwrap();
        assert_eq!(project.name, "kept");
        assert_eq!(project.revision, "rev-v5");
        assert_eq!(project.current, 2);
        assert_eq!(project.next, 3);
        assert_eq!(project.max_storage, 777777);
        assert!(matches!(project.on_expire, ExpiryAction::Retain));
        assert!(project.comments);
        assert_eq!(project.next_comment, 2);
        assert_eq!(project.expiry.unwrap().lifetime, 3600);
        assert_eq!(
            store
                .db
                .query_row(
                    "SELECT count(*) FROM versions WHERE project='v5'",
                    [],
                    |r| r.get::<_, u64>(0)
                )
                .unwrap(),
            2
        );
        assert_eq!(
            store
                .db
                .query_row(
                    "SELECT body FROM comments WHERE project='v5' AND number=1",
                    [],
                    |r| r.get::<_, String>(0)
                )
                .unwrap(),
            "keep this comment"
        );
        assert!(store
            .db
            .query_row(
                "SELECT closed_at IS NULL FROM projects WHERE id='v5'",
                [],
                |r| r.get::<_, bool>(0)
            )
            .unwrap());
        assert_eq!(
            store
                .db
                .query_row("PRAGMA user_version", [], |r| r.get::<_, u64>(0))
                .unwrap(),
            6
        );
        drop(store);
        assert!(open(dir.path(), "http://localhost:8080", None).is_ok());
    }

    #[test]
    fn unsupported_format_message_lists_format_six() {
        let dir = tempfile::tempdir().unwrap();
        let db = Connection::open(dir.path().join("sss.db")).unwrap();
        db.execute_batch("CREATE TABLE projects(id TEXT PRIMARY KEY); PRAGMA user_version=7;")
            .unwrap();
        drop(db);

        let error = open(dir.path(), "http://localhost:8080", None)
            .err()
            .unwrap();
        assert!(error.to_string().contains("format 2, 3, 4, 5, or 6"));
    }
}
