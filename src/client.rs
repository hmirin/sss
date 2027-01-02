use crate::{auth::Rule, hash, valid_path, Cli, Command, CommentAction, ProjectArgs};
use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use reqwest::Method;
use semver::Version;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

#[derive(Clone, Default)]
struct ServerVersions {
    server: Option<Version>,
    latest: Option<String>,
    latest_checked_at: Option<i64>,
}

struct Client {
    http: reqwest::Client,
    upstream: String,
    credential: Option<String>,
    versions: Mutex<ServerVersions>,
}
impl Client {
    fn record_response(&self, headers: &reqwest::header::HeaderMap, body: Option<&Value>) {
        let Ok(mut versions) = self.versions.lock() else {
            return;
        };
        if let Some(version) = headers
            .get("x-sss-version")
            .and_then(|value| value.to_str().ok())
            .and_then(crate::notices::parse_stable_version)
        {
            versions.server = Some(version);
        }
        if let Some(version) = headers
            .get("x-sss-latest-version")
            .and_then(|value| value.to_str().ok())
        {
            versions.latest = Some(version.to_owned());
        }
        let checked_at = headers
            .get("x-sss-latest-checked-at")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<i64>().ok())
            .filter(|value| *value >= 0)
            .or_else(|| {
                body.and_then(|value| value.pointer("/update/checked_at"))
                    .and_then(Value::as_i64)
            });
        if let Some(checked_at) = checked_at {
            versions.latest_checked_at = Some(checked_at);
        }
    }

    fn version_snapshot(&self) -> ServerVersions {
        self.versions
            .lock()
            .map(|versions| versions.clone())
            .unwrap_or_default()
    }

    async fn latest(&self, check_locally: bool) -> Option<crate::notices::LatestVersion> {
        let versions = self.version_snapshot();
        if check_locally {
            crate::notices::resolve_latest(versions.latest.as_deref(), versions.latest_checked_at)
                .await
        } else {
            versions
                .latest
                .as_deref()
                .and_then(crate::notices::parse_stable_version)
                .map(|version| crate::notices::LatestVersion {
                    version,
                    checked_at: versions.latest_checked_at,
                    source: "server",
                })
        }
    }

    async fn notices(&self, check_locally: bool) -> Vec<Value> {
        if !crate::notices::notices_enabled() {
            return Vec::new();
        }
        let versions = self.version_snapshot();
        let latest = self.latest(check_locally).await;
        crate::notices::build_notices(
            &crate::notices::current_version(),
            versions.server.as_ref(),
            latest.as_ref().map(|value| &value.version),
        )
    }

    async fn call(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value> {
        let mut req = self
            .http
            .request(method, format!("{}{path}", self.upstream));
        if let Some(v) = &self.credential {
            let (u, p) = crate::auth::split(v)?;
            req = req.basic_auth(u, Some(p));
        }
        if let Some(b) = body {
            req = req.json(&b)
        }
        let resp = req.send().await.context("request failed")?;
        let status = resp.status();
        let headers = resp.headers().clone();
        let body = resp.text().await?;
        if !status.is_success() {
            self.record_response(&headers, None);
            bail!("server returned {status}: {body}")
        }
        let body: Value = serde_json::from_str(&body)?;
        self.record_response(&headers, Some(&body));
        Ok(body)
    }
}
fn project_body(args: &ProjectArgs) -> Result<Value> {
    let mut body = if let Some(p) = &args.config {
        let mut bytes = Vec::new();
        if p == Path::new("-") {
            std::io::stdin().take(1024 * 1024).read_to_end(&mut bytes)?;
        } else {
            bytes = fs::read(p)?;
        }
        serde_json::from_slice::<Value>(&bytes)
            .map_err(|_| anyhow::anyhow!("invalid project JSON"))?
    } else {
        json!({})
    };
    if !body.is_object() {
        bail!("project config must be an object")
    }
    if let Some(value) = &args.expires_in {
        crate::expiry::duration(value)?;
        body["expires_in"] = json!(value);
    }
    if let Some(value) = &args.on_expire {
        body["on_expire"] = serde_json::to_value(value)?;
    }
    if let Some(value) = &args.max_storage {
        body["max_storage"] = json!(value);
    }
    if let Some(value) = args.comments {
        body["comments"] = json!(value.enabled());
    }
    if let Some(value) = args.events {
        body["events"] = json!(value.enabled());
    }
    if let Some(name) = &args.name {
        body["name"] = json!(name)
    }
    if args.view.is_some() || args.write.is_some() {
        if body.get("auth").is_none() {
            body["auth"] = json!({})
        }
        if !body["auth"].is_object() {
            bail!("auth must be an object")
        }
        for (key, arg) in [("view", &args.view), ("write", &args.write)] {
            if let Some(v) = arg {
                body["auth"][key] = serde_json::to_value(Rule::argument(v)?)?;
            }
        }
    }
    Ok(body)
}

fn event_items(response: &Value) -> Result<&[Value]> {
    response
        .get("events")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .context("server returned an invalid events response")
}

fn has_events(response: &Value) -> Result<bool> {
    Ok(!event_items(response)?.is_empty())
}

fn comment_threads(response: &Value) -> Result<&Vec<Value>> {
    response
        .get("comments")
        .and_then(Value::as_array)
        .context("server returned an invalid comments response")
}

fn awaits_publisher(thread: &Value) -> bool {
    let latest = thread["replies"]
        .as_array()
        .and_then(|replies| replies.last())
        .unwrap_or(thread);
    latest["author"]["publisher"] != json!(true)
}

fn has_comments_awaiting_publisher(response: &Value) -> Result<bool> {
    Ok(comment_threads(response)?.iter().any(awaits_publisher))
}

async fn poll_until<F, Fut>(
    wait: Duration,
    ready: fn(&Value) -> Result<bool>,
    mut fetch: F,
) -> Result<Value>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<Value>>,
{
    use tokio::time::{sleep_until, timeout_at, Instant};

    let deadline = Instant::now()
        .checked_add(wait)
        .context("wait duration is too large")?;
    let mut response = timeout_at(deadline, fetch())
        .await
        .context("request did not complete before the --wait deadline")??;
    let remaining = deadline.saturating_duration_since(Instant::now());
    let interval = (remaining / 2).clamp(Duration::from_millis(1), Duration::from_secs(1));
    while !ready(&response)? {
        sleep_until((Instant::now() + interval).min(deadline)).await;
        if Instant::now() >= deadline {
            break;
        }
        match timeout_at(deadline, fetch()).await {
            Ok(result) => response = result?,
            Err(_) => break,
        }
    }
    Ok(response)
}

fn matcher(root: &Path) -> Result<Gitignore> {
    let mut b = GitignoreBuilder::new(root);
    let path = root.join(".sssignore");
    if path.exists() {
        if let Some(e) = b.add(path) {
            return Err(e.into());
        }
    }
    Ok(b.build()?)
}
fn open_source(root: &fs::File, relative: &Path) -> Result<fs::File> {
    use rustix::fs::{openat, Mode, OFlags};

    let parts: Vec<_> = relative
        .components()
        .filter_map(|part| match part {
            Component::CurDir => None,
            other => Some(other),
        })
        .collect();
    if parts.is_empty()
        || parts
            .iter()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        bail!("source path must be relative")
    }
    let mut dir = root.try_clone()?;
    for (index, part) in parts.iter().enumerate() {
        let Component::Normal(name) = part else {
            unreachable!()
        };
        let last = index + 1 == parts.len();
        let flags = if last {
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC
        } else {
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
        };
        let opened = fs::File::from(openat(&dir, Path::new(name), flags, Mode::empty())?);
        if last {
            if !opened.metadata()?.is_file() {
                bail!("source must be a regular file")
            }
            return Ok(opened);
        }
        dir = opened;
    }
    unreachable!()
}
fn collect(root: &Path, inputs: &[PathBuf], directory: bool) -> Result<BTreeMap<String, Vec<u8>>> {
    use rustix::fs::{open, Mode, OFlags};

    let root_file = fs::File::from(open(
        root,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let mut result = BTreeMap::new();
    let rules = matcher(root)?;
    let mut total = 0usize;
    let mut add = |path: &Path, relative: &Path| -> Result<()> {
        let name = relative
            .to_str()
            .context("path must be UTF-8")?
            .replace('\\', "/");
        if !valid_path(&name) || rules.matched_path_or_any_parents(path, false).is_ignore() {
            if directory {
                return Ok(());
            }
            bail!("excluded path: {name}")
        };
        let file = open_source(&root_file, relative)
            .with_context(|| format!("cannot safely open source: {name}"))?;
        let limit = 50 * 1024 * 1024;
        if file.metadata()?.len() > (limit - total) as u64 {
            bail!("project upload exceeds quota");
        }
        let mut bytes = Vec::new();
        file.take((limit - total + 1) as u64)
            .read_to_end(&mut bytes)?;
        total += bytes.len();
        if total > 50 * 1024 * 1024 || result.len() >= 5000 {
            bail!("project upload exceeds quota")
        };
        result.insert(name, bytes);
        Ok(())
    };
    if directory {
        for e in walkdir::WalkDir::new(root)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| {
                e.depth() == 0
                    || (!e.file_name().to_string_lossy().starts_with('.')
                        && !matches!(e.file_name().to_str(), Some("node_modules" | "target"))
                        && !rules
                            .matched_path_or_any_parents(e.path(), e.file_type().is_dir())
                            .is_ignore())
            })
        {
            let e = e?;
            if e.file_type().is_symlink() {
                bail!("symlinks are not allowed: {}", e.path().display())
            }
            if e.file_type().is_file() {
                add(e.path(), e.path().strip_prefix(root)?)?
            }
        }
    } else {
        for input in inputs {
            if input.is_absolute()
                || input.components().any(|c| {
                    matches!(
                        c,
                        Component::ParentDir | Component::RootDir | Component::Prefix(_)
                    )
                })
            {
                bail!("upload paths must be relative to the current directory")
            };
            let path = root.join(input);
            let relative = input
                .components()
                .filter(|c| !matches!(c, Component::CurDir))
                .collect::<PathBuf>();
            add(&path, &relative)?
        }
    }
    Ok(result)
}

pub async fn run(cli: &Cli) -> Result<()> {
    let url = url::Url::parse(&cli.upstream)?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        bail!("upstream must be an HTTP(S) origin URL")
    }
    if let Some(v) = &cli.basic_auth {
        crate::auth::split(v)?;
    }
    let client = Client {
        http: reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(
                if matches!(cli.command, Some(Command::Doctor)) {
                    15
                } else {
                    120
                },
            ))
            .build()?,
        upstream: cli.upstream.trim_end_matches('/').into(),
        credential: cli.basic_auth.clone(),
        versions: Mutex::default(),
    };
    let project = cli.project.as_deref();
    if let Some(p) = project {
        if p.is_empty() || !p.bytes().all(|c| c.is_ascii_alphanumeric()) {
            bail!("invalid project ID")
        }
    }
    let p = || project.context("specify --project ID");
    let result = match cli.command.as_ref().unwrap() {
        Command::New(a) => {
            client
                .call(Method::POST, "/api/projects", Some(project_body(a)?))
                .await?
        }
        Command::List { closed } => {
            let path = if *closed {
                "/api/projects?closed=true"
            } else {
                "/api/projects"
            };
            client.call(Method::GET, path, None).await?
        }
        Command::Close => {
            client
                .call(Method::POST, &format!("/api/projects/{}/close", p()?), None)
                .await?
        }
        Command::Resume { expires_in } => {
            let body = if let Some(value) = expires_in {
                crate::expiry::duration(value)?;
                Some(json!({"expires_in":value}))
            } else {
                None
            };
            client
                .call(
                    Method::POST,
                    &format!("/api/projects/{}/resume", p()?),
                    body,
                )
                .await?
        }
        Command::Info => {
            client
                .call(Method::GET, &format!("/api/projects/{}", p()?), None)
                .await?
        }
        Command::Doctor => return doctor(&client, project).await,
        Command::Diff { dir } => diff(&client, p()?, collect(dir, &[], true)?).await?,
        Command::Upload { files } => {
            publish(
                &client,
                p()?,
                collect(&std::env::current_dir()?, files, false)?,
                false,
                false,
            )
            .await?
        }
        Command::Sync {
            dir,
            dry_run,
            watch,
        } => {
            if *watch {
                return watch_directory(&client, p()?, dir).await;
            }
            publish(&client, p()?, collect(dir, &[], true)?, true, *dry_run).await?
        }
        Command::Delete { files } => {
            let p = p()?;
            if files.is_empty() {
                client
                    .call(Method::DELETE, &format!("/api/projects/{p}"), None)
                    .await?
            } else {
                for f in files {
                    if !valid_path(f) {
                        bail!("unsafe path")
                    }
                }
                let m = client
                    .call(Method::GET, &format!("/api/projects/{p}/manifest"), None)
                    .await?;
                client
                    .call(
                        Method::POST,
                        &format!("/api/projects/{p}/versions"),
                        Some(json!({"mode":"delete","delete":files,"base_revision":m["revision"]})),
                    )
                    .await?
            }
        }
        Command::Config(a) => {
            let body = project_body(a)?;
            client
                .call(
                    Method::PATCH,
                    &format!("/api/projects/{}", p()?),
                    Some(body),
                )
                .await?
        }
        Command::Comments {
            action,
            status,
            wait,
        } => {
            let project = p()?;
            match action {
                None => {
                    let path = format!("/api/projects/{project}/comments");
                    match wait {
                        Some(duration) => {
                            let mut response =
                                poll_until(*duration, has_comments_awaiting_publisher, || {
                                    client.call(Method::GET, &path, None)
                                })
                                .await?;
                            let awaiting: Vec<_> = comment_threads(&response)?
                                .iter()
                                .filter(|thread| awaits_publisher(thread))
                                .cloned()
                                .collect();
                            response["comments"] = json!(awaiting);
                            response
                        }
                        None => {
                            let suffix = status
                                .map(|value| format!("?status={}", value.as_str()))
                                .unwrap_or_default();
                            client
                                .call(Method::GET, &format!("{path}{suffix}"), None)
                                .await?
                        }
                    }
                }
                Some(CommentAction::Reply {
                    number,
                    body,
                    author,
                }) => {
                    let mut request = json!({"body":body});
                    if let Some(author) = author {
                        request["author"] = json!(author);
                    }
                    client
                        .call(
                            Method::POST,
                            &format!("/api/projects/{project}/comments/{number}/replies"),
                            Some(request),
                        )
                        .await?
                }
                Some(CommentAction::Resolve {
                    number,
                    fixed_in,
                    message,
                    author,
                }) => {
                    let mut body = json!({"status":"resolved"});
                    if let Some(version) = fixed_in {
                        body["fixed_in"] = json!(version);
                    }
                    status_message(&mut body, message, author);
                    client
                        .call(
                            Method::PATCH,
                            &format!("/api/projects/{project}/comments/{number}"),
                            Some(body),
                        )
                        .await?
                }
                Some(CommentAction::Reopen {
                    number,
                    message,
                    author,
                }) => {
                    let mut body = json!({"status":"open"});
                    status_message(&mut body, message, author);
                    client
                        .call(
                            Method::PATCH,
                            &format!("/api/projects/{project}/comments/{number}"),
                            Some(body),
                        )
                        .await?
                }
                Some(CommentAction::Delete { number, reply }) => {
                    let path = match reply {
                        Some(id) => {
                            format!("/api/projects/{project}/comments/{number}/replies/{id}")
                        }
                        None => format!("/api/projects/{project}/comments/{number}"),
                    };
                    client.call(Method::DELETE, &path, None).await?
                }
            }
        }
        Command::Events { after, wait } => {
            let path = format!("/api/projects/{}/events?after={after}", p()?);
            let mut response = match wait {
                Some(duration) => {
                    poll_until(*duration, has_events, || {
                        client.call(Method::GET, &path, None)
                    })
                    .await?
                }
                None => client.call(Method::GET, &path, None).await?,
            };
            event_items(&response)?;
            crate::notices::add_info(&mut response, client.notices(false).await);
            println!("{response}");
            return Ok(());
        }
        Command::Versions => {
            client
                .call(
                    Method::GET,
                    &format!("/api/projects/{}/versions", p()?),
                    None,
                )
                .await?
        }
        Command::Rollback { version } => {
            let p = p()?;
            let m = client
                .call(Method::GET, &format!("/api/projects/{p}/manifest"), None)
                .await?;
            client
                .call(
                    Method::PUT,
                    &format!("/api/projects/{p}/current"),
                    Some(json!({"version":version,"base_revision":m["revision"]})),
                )
                .await?
        }
        Command::DeleteVersion { version } => {
            client
                .call(
                    Method::DELETE,
                    &format!("/api/projects/{}/versions/{version}", p()?),
                    None,
                )
                .await?
        }
        _ => unreachable!(),
    };
    let mut result = result;
    crate::notices::add_info(&mut result, client.notices(true).await);
    println!("{result}");
    Ok(())
}
async fn publish(
    c: &Client,
    p: &str,
    local: BTreeMap<String, Vec<u8>>,
    sync: bool,
    dry: bool,
) -> Result<Value> {
    let m = c
        .call(Method::GET, &format!("/api/projects/{p}/manifest"), None)
        .await?;
    let remote: BTreeMap<String, String> = serde_json::from_value(m["files"].clone())?;
    let changed: BTreeMap<String, String> = local
        .iter()
        .filter(|(k, v)| remote.get(*k) != Some(&hash(v)))
        .map(|(k, v)| (k.clone(), STANDARD.encode(v)))
        .collect();
    let removed: Vec<_> = if sync {
        remote
            .keys()
            .filter(|k| !local.contains_key(*k))
            .cloned()
            .collect()
    } else {
        vec![]
    };
    if dry {
        let added: Vec<_> = changed
            .keys()
            .filter(|k| !remote.contains_key(*k))
            .collect();
        let modified: Vec<_> = changed.keys().filter(|k| remote.contains_key(*k)).collect();
        return Ok(
            json!({"project":p,"dry_run":true,"added":added,"modified":modified,"deleted":removed}),
        );
    }
    if changed.is_empty() && removed.is_empty() && m["version"].as_u64() != Some(0) {
        let mut result = m.clone();
        result.as_object_mut().unwrap().remove("files");
        result["unchanged"] = json!(true);
        return Ok(result);
    }
    let mut body =
        json!({"mode":if sync{"sync"}else{"upload"},"files":changed,"base_revision":m["revision"]});
    if sync {
        body["keep"] = json!(local.keys().collect::<Vec<_>>())
    };
    c.call(
        Method::POST,
        &format!("/api/projects/{p}/versions"),
        Some(body),
    )
    .await
}
async fn doctor(c: &Client, project: Option<&str>) -> Result<()> {
    let health = c.call(Method::GET, "/health", None).await;
    let mut report = json!({"upstream":c.upstream,"client_version":env!("CARGO_PKG_VERSION"),"credentials_supplied":c.credential.is_some(),"checks":{}});
    let reachable = health.is_ok();
    report["checks"]["health"] = match health {
        Ok(v) => json!({"ok":true,"response":v}),
        Err(e) => json!({"ok":false,"error":format!("{e:#}")}),
    };
    let mut authorized = false;
    if reachable {
        let path = project
            .map(|p| format!("/api/projects/{p}"))
            .unwrap_or_else(|| "/api/status".into());
        let check = c.call(Method::GET, &path, None).await;
        authorized = check.is_ok();
        report["checks"][if project.is_some() {
            "project_edit_access"
        } else {
            "server_admin_access"
        }] = match check {
            Ok(v) => json!({"ok":true,"response":v}),
            Err(e) => json!({"ok":false,"error":format!("{e:#}")}),
        };
    }
    report["ok"] = json!(reachable && authorized);
    let server_versions = c.version_snapshot();
    let command_succeeded = reachable && authorized;
    let notices_enabled = crate::notices::notices_enabled();
    let latest = c.latest(command_succeeded && notices_enabled).await;
    report["update"] = crate::notices::doctor_update(
        &crate::notices::current_version(),
        server_versions.server.as_ref(),
        latest.as_ref(),
    );
    if command_succeeded && notices_enabled {
        let notices = crate::notices::build_notices(
            &crate::notices::current_version(),
            server_versions.server.as_ref(),
            latest.as_ref().map(|value| &value.version),
        );
        crate::notices::add_info(&mut report, notices);
    }
    println!("{}", serde_json::to_string_pretty(&report)?);
    if !reachable || !authorized {
        bail!("doctor found a connection or access problem; see checks");
    }
    Ok(())
}

async fn watch_directory(c: &Client, p: &str, dir: &Path) -> Result<()> {
    let initial = collect(dir, &[], true)?;
    let mut result = publish(c, p, initial.clone(), true, false).await?;
    crate::notices::add_info(&mut result, c.notices(true).await);
    println!("{}", serde_json::to_string_pretty(&result)?);
    eprintln!(
        "watching {}; publishing after changes settle (Ctrl-C to stop)",
        dir.display()
    );
    let mut published = initial.clone();
    let mut observed = initial;
    let mut changed = std::time::Instant::now();
    loop {
        tokio::select! {
            _=tokio::signal::ctrl_c()=>return Ok(()),
            _=tokio::time::sleep(std::time::Duration::from_millis(250))=>{}
        }
        let next = match collect(dir, &[], true) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("watch: local scan failed; nothing published: {e}");
                changed = std::time::Instant::now();
                continue;
            }
        };
        if next != observed {
            observed = next;
            changed = std::time::Instant::now();
            continue;
        }
        if observed == published || changed.elapsed() < std::time::Duration::from_millis(750) {
            continue;
        }
        // Stop on server errors or a concurrent revision conflict rather than overwriting it automatically.
        let result = tokio::select! {
            _=tokio::signal::ctrl_c()=>return Ok(()),
            result=publish(c,p,observed.clone(),true,false)=>result?
        };
        println!("{result}");
        published = observed.clone();
    }
}

fn text_patch(path: &str, old: &[u8], new: &[u8]) -> Option<String> {
    if old.len() + new.len() > 1024 * 1024 || old.contains(&0) || new.contains(&0) {
        return None;
    }
    let before = std::str::from_utf8(old).ok()?;
    let after = std::str::from_utf8(new).ok()?;
    let a: Vec<_> = before.split_inclusive('\n').collect();
    let b: Vec<_> = after.split_inclusive('\n').collect();
    let prefix = a.iter().zip(&b).take_while(|(a, b)| a == b).count();
    let suffix = a[prefix..]
        .iter()
        .rev()
        .zip(b[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let start = prefix.saturating_sub(3);
    let ae = (a.len() - suffix + 3).min(a.len());
    let be = (b.len() - suffix + 3).min(b.len());
    let mut patch = format!(
        "--- a/{path}\n+++ b/{path}\n@@ -{},{} +{},{} @@\n",
        if ae == start { 0 } else { start + 1 },
        ae - start,
        if be == start { 0 } else { start + 1 },
        be - start
    );
    let mut line = |sign: char, value: &str| {
        patch.push(sign);
        patch.push_str(value);
        if !value.ends_with('\n') {
            patch.push_str("\n\\ No newline at end of file\n");
        }
    };
    for v in &a[start..prefix] {
        line(' ', v);
    }
    for v in &a[prefix..a.len() - suffix] {
        line('-', v);
    }
    for v in &b[prefix..b.len() - suffix] {
        line('+', v);
    }
    for v in &a[a.len() - suffix..ae] {
        line(' ', v);
    }
    Some(patch)
}
async fn diff(c: &Client, p: &str, local: BTreeMap<String, Vec<u8>>) -> Result<Value> {
    let m = c
        .call(Method::GET, &format!("/api/projects/{p}/manifest"), None)
        .await?;
    let remote: BTreeMap<String, String> = serde_json::from_value(m["files"].clone())?;
    let version = m["version"].as_u64().context("invalid version")?;
    let names: std::collections::BTreeSet<_> = local.keys().chain(remote.keys()).collect();
    let mut changes = Vec::new();
    for name in names {
        if local
            .get(name)
            .is_some_and(|bytes| remote.get(name) == Some(&hash(bytes)))
        {
            continue;
        }
        let old = if remote.contains_key(name) {
            let mut url = url::Url::parse(&format!(
                "{}/api/projects/{p}/versions/{version}/files/",
                c.upstream
            ))?;
            url.path_segments_mut()
                .unwrap()
                .pop_if_empty()
                .extend(name.split('/'));
            let mut req = c.http.get(url);
            if let Some(v) = &c.credential {
                let (u, p) = crate::auth::split(v)?;
                req = req.basic_auth(u, Some(p));
            }
            let bytes = req
                .send()
                .await
                .context("fetching published file")?
                .error_for_status()?
                .bytes()
                .await?
                .to_vec();
            if remote.get(name) != Some(&hash(&bytes)) {
                bail!("published file changed; retry diff");
            }
            bytes
        } else {
            Vec::new()
        };
        let new = local.get(name).map(Vec::as_slice).unwrap_or_default();
        let kind = if !remote.contains_key(name) {
            "added"
        } else if !local.contains_key(name) {
            "deleted"
        } else {
            "modified"
        };
        let patch = text_patch(name, &old, new);
        changes.push(json!({"path":name,"kind":kind,"before_bytes":old.len(),"after_bytes":new.len(),"patch":patch,"content_omitted":patch.is_none()}));
    }
    let latest = c
        .call(Method::GET, &format!("/api/projects/{p}/manifest"), None)
        .await?;
    if latest["revision"] != m["revision"] {
        bail!("revision changed; retry diff");
    }
    Ok(json!({"project":p,"version":version,"revision":m["revision"],"changes":changes}))
}

fn status_message(body: &mut Value, message: &Option<String>, author: &Option<String>) {
    if let Some(message) = message {
        body["reply"] = json!(message);
    }
    if let Some(author) = author {
        body["author"] = json!(author);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, rc::Rc};

    #[test]
    fn event_setting_preserves_json_and_explicit_flag_overrides_it() {
        let file = tempfile::NamedTempFile::new().unwrap();
        fs::write(file.path(), r#"{"events":true}"#).unwrap();
        let args = ProjectArgs {
            name: None,
            expires_in: None,
            on_expire: None,
            max_storage: None,
            comments: None,
            events: None,
            config: Some(file.path().to_path_buf()),
            view: None,
            write: None,
        };
        assert_eq!(project_body(&args).unwrap()["events"], true);
        let args = ProjectArgs {
            events: Some(crate::OnOff::Off),
            ..args
        };
        assert_eq!(project_body(&args).unwrap()["events"], false);
    }

    #[tokio::test]
    async fn event_poll_returns_first_nonempty_response() {
        let calls = Rc::new(Cell::new(0));
        let calls_in_fetch = Rc::clone(&calls);
        let response = poll_until(Duration::from_millis(800), has_events, move || {
            let call = calls_in_fetch.get();
            calls_in_fetch.set(call + 1);
            async move {
                if call == 0 {
                    tokio::time::sleep(Duration::from_millis(400)).await;
                    Ok(json!({"events": [], "next": 0}))
                } else {
                    Ok(json!({"events": [{"id": 1}], "next": 1}))
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(response["events"][0]["id"], 1);
        assert_eq!(calls.get(), 2);
    }

    #[tokio::test]
    async fn event_poll_returns_unchanged_cursor_when_idle() {
        let calls = Rc::new(Cell::new(0));
        let calls_in_fetch = Rc::clone(&calls);
        let response = poll_until(Duration::from_millis(80), has_events, move || {
            calls_in_fetch.set(calls_in_fetch.get() + 1);
            async { Ok(json!({"events": [], "next": 9})) }
        })
        .await
        .unwrap();
        assert_eq!(response["events"], json!([]));
        assert_eq!(response["next"], 9);
        assert_eq!(calls.get(), 2);
    }

    #[tokio::test]
    async fn event_poll_keeps_last_empty_response_if_later_poll_hits_deadline() {
        let calls = Rc::new(Cell::new(0));
        let calls_in_fetch = Rc::clone(&calls);
        let response = poll_until(Duration::from_millis(500), has_events, move || {
            let call = calls_in_fetch.get();
            calls_in_fetch.set(call + 1);
            async move {
                if call == 0 {
                    Ok(json!({"events": [], "next": 4}))
                } else {
                    tokio::time::sleep(Duration::from_secs(10)).await;
                    Ok(json!({"events": [], "next": 5}))
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(response["events"], json!([]));
        assert_eq!(response["next"], 4);
        assert_eq!(calls.get(), 2);
    }

    #[tokio::test]
    async fn event_poll_reports_a_slow_upstream_without_repolling() {
        let calls = Rc::new(Cell::new(0));
        let calls_in_fetch = Rc::clone(&calls);
        let result = poll_until(Duration::from_millis(80), has_events, move || {
            calls_in_fetch.set(calls_in_fetch.get() + 1);
            async {
                tokio::time::sleep(Duration::from_secs(10)).await;
                Ok(json!({"events": [], "next": 0}))
            }
        })
        .await;
        assert!(result.unwrap_err().to_string().contains("did not complete"));
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn thread_awaits_publisher_when_viewer_spoke_last() {
        let viewer = json!({"author": {"publisher": false}});
        let publisher = json!({"author": {"publisher": true}});
        for (replies, expected) in [
            (json!([]), true),
            (json!([publisher]), false),
            (json!([publisher, viewer]), true),
        ] {
            let thread = json!({"author": {"publisher": false}, "replies": replies});
            assert_eq!(awaits_publisher(&thread), expected, "{thread}");
        }
    }

    #[test]
    fn diff_context_and_missing_newline() {
        let patch = text_patch("index.html", b"keep\nold\ntail\n", b"keep\nnew\ntail\n").unwrap();
        assert!(patch.contains("@@ -1,3 +1,3 @@\n keep\n-old\n+new\n tail\n"));
        let patch = text_patch("a", b"old", b"new").unwrap();
        assert_eq!(patch.matches("No newline at end of file").count(), 2);
        assert!(text_patch("a", b"\0", b"new").is_none());
    }
    #[test]
    fn rejects_paths() {
        for p in [
            "../a",
            "/a",
            "a//b",
            ".env",
            "a/.git/config",
            "x\\y",
            "x.key",
        ] {
            assert!(!valid_path(p), "{p}")
        }
        assert!(valid_path("assets/app.js"));
    }
    #[test]
    fn ignores_secrets_and_patterns() {
        let t = tempfile::tempdir().unwrap();
        fs::write(t.path().join("index.html"), "ok").unwrap();
        fs::write(t.path().join(".env"), "secret").unwrap();
        fs::write(t.path().join("secret.txt"), "secret").unwrap();
        fs::write(t.path().join(".sssignore"), "secret.txt\n").unwrap();
        let f = collect(t.path(), &[], true).unwrap();
        assert_eq!(f.len(), 1);
        assert!(f.contains_key("index.html"));
    }
    #[cfg(unix)]
    #[test]
    fn rejects_symlinks() {
        let t = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("/etc/passwd", t.path().join("link")).unwrap();
        assert!(collect(t.path(), &[], true).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn source_descriptor_stays_inside_pinned_root() {
        use rustix::fs::{open, Mode, OFlags};
        use std::os::unix::fs::symlink;

        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("site");
        let outside = t.path().join("outside");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::create_dir(root.join("assets")).unwrap();
        fs::write(root.join("assets/app.js"), b"safe").unwrap();
        fs::write(outside.join("app.js"), b"secret").unwrap();
        let explicit = [PathBuf::from("assets/app.js")];
        assert_eq!(
            collect(&root, &explicit, false).unwrap()["assets/app.js"],
            b"safe"
        );
        let root_fd = fs::File::from(
            open(
                &root,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW,
                Mode::empty(),
            )
            .unwrap(),
        );

        let mut opened = open_source(&root_fd, Path::new("assets/app.js")).unwrap();
        fs::rename(root.join("assets/app.js"), root.join("assets/old.js")).unwrap();
        symlink(outside.join("app.js"), root.join("assets/app.js")).unwrap();
        let mut bytes = Vec::new();
        opened.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"safe");
        assert!(open_source(&root_fd, Path::new("assets/app.js")).is_err());

        fs::rename(root.join("assets"), root.join("old-assets")).unwrap();
        symlink(&outside, root.join("assets")).unwrap();
        assert!(open_source(&root_fd, Path::new("assets/app.js")).is_err());
        assert!(collect(&root, &explicit, false).is_err());

        fs::rename(&root, t.path().join("old-site")).unwrap();
        symlink(&outside, &root).unwrap();
        let mut original = open_source(&root_fd, Path::new("old-assets/old.js")).unwrap();
        bytes.clear();
        original.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"safe");
    }
}
