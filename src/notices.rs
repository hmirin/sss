use anyhow::{bail, Context, Result};
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    net::IpAddr,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub const DEFAULT_RELEASE_URL: &str = "https://github.com/hmirin/sss/releases/latest";
pub const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone, Debug)]
pub struct LatestVersion {
    pub version: Version,
    pub checked_at: Option<i64>,
    pub source: &'static str,
}

#[derive(Serialize, Deserialize)]
struct CacheEntry {
    latest_version: String,
    checked_at: i64,
}

pub fn release_url() -> Result<String> {
    let value = std::env::var("SSS_RELEASE_URL").unwrap_or_else(|_| DEFAULT_RELEASE_URL.into());
    validate_release_url(&value)?;
    Ok(value)
}

fn validate_release_url(value: &str) -> Result<url::Url> {
    let parsed = url::Url::parse(value).context("invalid SSS_RELEASE_URL")?;
    let host = parsed.host_str().context("release URL must have a host")?;
    if !matches!(parsed.scheme(), "http" | "https")
        || (parsed.scheme() == "http" && !is_loopback_host(host))
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        bail!("release URL must be HTTPS, or HTTP on a loopback host, without credentials or query")
    }
    Ok(parsed)
}

fn is_loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host.to_ascii_lowercase().ends_with(".localhost")
        || host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

pub fn parse_redirect_location(location: &str, release_url: &str) -> Result<Version> {
    let base = validate_release_url(release_url)?;
    let target = base.join(location).context("invalid release redirect")?;
    let parts: Vec<_> = target
        .path_segments()
        .context("release redirect has no path")?
        .collect();
    if parts.len() < 3 || parts[parts.len() - 3] != "releases" || parts[parts.len() - 2] != "tag" {
        bail!("release redirect path must end with /releases/tag/vX.Y.Z")
    }
    let tag_name = parts[parts.len() - 1];
    let version = Version::parse(
        tag_name
            .strip_prefix('v')
            .context("release tag must start with v")?,
    )?;
    if !version.pre.is_empty() {
        bail!("release tag must be stable")
    }
    Ok(version)
}

pub async fn lookup_latest(release_url: &str) -> Result<Version> {
    let release_url = validate_release_url(release_url)?;
    let response = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(LOOKUP_TIMEOUT)
        .build()?
        .get(release_url.clone())
        .send()
        .await?;
    if !response.status().is_redirection() {
        bail!("release lookup did not redirect")
    }
    let location = response
        .headers()
        .get(reqwest::header::LOCATION)
        .context("release redirect has no Location header")?
        .to_str()?;
    parse_redirect_location(location, release_url.as_str())
}

pub fn now_unix_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .try_into()
        .unwrap_or(i64::MAX)
}

pub fn cache_path() -> Option<PathBuf> {
    let root = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))?;
    Some(root.join("sss").join("update-check.json"))
}

pub fn parse_stable_version(value: &str) -> Option<Version> {
    let version = Version::parse(value).ok()?;
    version.pre.is_empty().then_some(version)
}

fn read_fresh_cache(path: &Path, now: i64) -> Option<LatestVersion> {
    let entry: CacheEntry = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    let age = now.checked_sub(entry.checked_at)?;
    if !(0..=CHECK_INTERVAL.as_secs() as i64).contains(&age) {
        return None;
    }
    Some(LatestVersion {
        version: parse_stable_version(&entry.latest_version)?,
        checked_at: Some(entry.checked_at),
        source: "cache",
    })
}

fn write_cache(path: &Path, version: &Version, checked_at: i64) -> Result<()> {
    let parent = path.parent().context("cache path has no parent")?;
    fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(
        &mut file,
        &CacheEntry {
            latest_version: version.to_string(),
            checked_at,
        },
    )?;
    file.write_all(b"\n")?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

pub async fn resolve_latest(
    server_latest: Option<&str>,
    server_checked_at: Option<i64>,
) -> Option<LatestVersion> {
    if let Some(version) = server_latest.and_then(parse_stable_version) {
        return Some(LatestVersion {
            version,
            checked_at: server_checked_at,
            source: "server",
        });
    }

    let now = now_unix_seconds();
    let path = cache_path();
    if let Some(cached) = path.as_deref().and_then(|path| read_fresh_cache(path, now)) {
        return Some(cached);
    }

    let version = lookup_latest(&release_url().ok()?).await.ok()?;
    let checked_at = now_unix_seconds();
    if let Some(path) = path {
        let _ = write_cache(&path, &version, checked_at);
    }
    Some(LatestVersion {
        version,
        checked_at: Some(checked_at),
        source: "cli",
    })
}

pub fn build_notices(
    cli: &Version,
    server: Option<&Version>,
    latest: Option<&Version>,
) -> Vec<Value> {
    let mut notices = Vec::new();
    let cli_target = [server, latest]
        .into_iter()
        .flatten()
        .max()
        .filter(|version| *version > cli);
    if let Some(version) = cli_target {
        notices.push(json!({
            "code":"UPDATE_AVAILABLE",
            "target":"cli",
            "current_version":cli.to_string(),
            "latest_version":version.to_string(),
            "command":"sss update"
        }));
    }
    if let (Some(server), Some(latest)) = (server, latest) {
        if server < latest {
            notices.push(json!({
                "code":"SERVER_UPDATE_AVAILABLE",
                "target":"server",
                "current_version":server.to_string(),
                "latest_version":latest.to_string(),
                "message":"Run `sss update` on the server host, then restart sss."
            }));
        }
    }
    notices
}

pub fn print_notices(notices: &[Value]) {
    for notice in notices {
        match notice["code"].as_str() {
            Some("UPDATE_AVAILABLE") => eprintln!(
                "sss: update available: cli {} -> {} (run: sss update)",
                notice["current_version"].as_str().unwrap_or_default(),
                notice["latest_version"].as_str().unwrap_or_default()
            ),
            Some("SERVER_UPDATE_AVAILABLE") => eprintln!(
                "sss: server update available: {} -> {} (run sss update on the server host, then restart sss)",
                notice["current_version"].as_str().unwrap_or_default(),
                notice["latest_version"].as_str().unwrap_or_default()
            ),
            _ => {}
        }
    }
}

pub fn add_info(value: &mut Value, notices: Vec<Value>) {
    if !notices.is_empty() {
        value["info"] = json!(notices);
        print_notices(&notices);
    }
}

pub fn notices_enabled() -> bool {
    std::env::var("SSS_NO_UPDATE_NOTICE").as_deref() != Ok("1")
}

pub fn current_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("package version is valid semver")
}

pub fn doctor_update(
    cli: &Version,
    server: Option<&Version>,
    latest: Option<&LatestVersion>,
) -> Value {
    json!({
        "cli":cli.to_string(),
        "server":server.map(ToString::to_string),
        "latest":latest.map(|latest| latest.version.to_string()),
        "checked_at":latest.and_then(|latest| latest.checked_at),
        "source":latest.map(|latest| latest.source)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(value: &str) -> Version {
        Version::parse(value).unwrap()
    }

    #[test]
    fn redirect_parser_accepts_stable_release_tags_only() {
        let base = "http://127.0.0.1:1234/releases/latest";
        assert_eq!(
            parse_redirect_location("https://github.com/hmirin/sss/releases/tag/v1.2.3", base)
                .unwrap(),
            version("1.2.3")
        );
        for location in [
            "https://github.com/hmirin/sss/releases/tag/v1.2.3-rc.1",
            "https://github.com/hmirin/sss/releases/tag/vgarbage",
            "https://github.com/hmirin/sss/releases/tag/1.2.3",
            "https://github.com/hmirin/sss/releases/1.2.3",
        ] {
            assert!(
                parse_redirect_location(location, base).is_err(),
                "{location}"
            );
        }
    }

    #[test]
    fn plain_http_release_urls_are_loopback_only() {
        assert!(validate_release_url("http://127.0.0.1:1234/releases/latest").is_ok());
        assert!(validate_release_url("http://[::1]:1234/releases/latest").is_ok());
        assert!(validate_release_url("http://localhost:1234/releases/latest").is_ok());
        assert!(validate_release_url("http://example.com/releases/latest").is_err());
    }

    #[test]
    fn version_comparison_emits_expected_notices() {
        let cli = version("1.0.0");
        let server = version("2.0.0");
        let latest = version("3.0.0");
        let notices = build_notices(&cli, Some(&server), Some(&latest));
        assert_eq!(notices.len(), 2);
        assert_eq!(notices[0]["code"], "UPDATE_AVAILABLE");
        assert_eq!(notices[0]["current_version"], "1.0.0");
        assert_eq!(notices[0]["latest_version"], "3.0.0");
        assert_eq!(notices[1]["code"], "SERVER_UPDATE_AVAILABLE");
        assert_eq!(notices[1]["current_version"], "2.0.0");
        assert_eq!(notices[1]["latest_version"], "3.0.0");
        assert!(
            build_notices(
                &version("3.0.0"),
                Some(&version("2.0.0")),
                Some(&version("2.5.0"))
            )
            .len()
                == 1
        );
        let server_only = build_notices(
            &version("2.0.0"),
            Some(&version("1.0.0")),
            Some(&version("1.5.0")),
        );
        assert_eq!(server_only.len(), 1);
        assert_eq!(server_only[0]["code"], "SERVER_UPDATE_AVAILABLE");
        let cli_only = build_notices(
            &version("1.5.0"),
            Some(&version("2.0.0")),
            Some(&version("1.8.0")),
        );
        assert_eq!(cli_only.len(), 1);
        assert_eq!(cli_only[0]["code"], "UPDATE_AVAILABLE");
        assert_eq!(cli_only[0]["latest_version"], "2.0.0");
    }

    #[test]
    fn cache_freshness_uses_success_time_and_six_hour_window() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("update-check.json");
        write_cache(&path, &version("1.2.3"), 10_000).unwrap();
        assert_eq!(read_fresh_cache(&path, 10_000).unwrap().source, "cache");
        assert_eq!(
            read_fresh_cache(&path, 10_000 + 21_600).unwrap().checked_at,
            Some(10_000)
        );
        assert!(read_fresh_cache(&path, 10_000 + 21_601).is_none());
        assert!(read_fresh_cache(&path, 9_999).is_none());
    }
}
