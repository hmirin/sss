use anyhow::{bail, Context, Result};
use attestation_verify::{Bundle, GithubPolicy, RepositoryIdentity, Verifier};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
const REPO: &str = "hmirin/sss";
const WORKFLOW: &str = ".github/workflows/release.yml";
const SKILL: &str = include_str!("../skill.md");
#[derive(Deserialize)]
struct Asset {
    name: String,
    url: String,
}
#[derive(Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
    draft: bool,
    prerelease: bool,
}
struct Github {
    client: reqwest::Client,
    token: Option<String>,
}
impl Github {
    async fn download(&self, url: &str, limit: usize, asset: bool) -> Result<Vec<u8>> {
        let parsed = url::Url::parse(url)?;
        if parsed.scheme() != "https" || parsed.host_str() != Some("api.github.com") {
            bail!("unexpected GitHub API asset URL")
        }
        let mut request = self.client.get(url).header(
            "accept",
            if asset {
                "application/octet-stream"
            } else {
                "application/vnd.github+json"
            },
        );
        if let Some(token) = &self.token {
            request = request.bearer_auth(token)
        }
        let mut response = request
            .send()
            .await?
            .error_for_status()
            .context("GitHub release unavailable; private repositories require GH_TOKEN")?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if bytes.len() + chunk.len() > limit {
                bail!("release download exceeds size limit")
            };
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }
    async fn asset(&self, release: &Release, name: &str, limit: usize) -> Result<Vec<u8>> {
        let asset = release
            .assets
            .iter()
            .find(|a| a.name == name)
            .with_context(|| format!("release missing {name}"))?;
        self.download(&asset.url, limit, true).await
    }
}
pub async fn run(check: bool) -> Result<()> {
    let github = Github {
        client: reqwest::Client::builder()
            .user_agent(concat!("sss/", env!("CARGO_PKG_VERSION")))
            .https_only(true)
            .timeout(Duration::from_secs(120))
            .build()?,
        token: std::env::var("GH_TOKEN").ok(),
    };
    let release: Release = serde_json::from_slice(
        &github
            .download(
                &format!("https://api.github.com/repos/{REPO}/releases/latest"),
                2 * 1024 * 1024,
                false,
            )
            .await?,
    )?;
    let version = semver::Version::parse(
        release
            .tag_name
            .strip_prefix('v')
            .context("release tag must start with v")?,
    )?;
    if release.draft || release.prerelease || !version.pre.is_empty() {
        bail!("expected a stable release")
    }
    let current = semver::Version::parse(env!("CARGO_PKG_VERSION"))?;
    if check || version <= current {
        let output = json!({"updated":false,"update_available":version>current,"current_version":current.to_string(),"latest_version":version.to_string()});
        if check {
            println!("{output}");
            return Ok(());
        }
        let skills = SkillRefresh::prepare(skill_paths(), SKILL, &skill_backups()?)?.commit();
        return print_with_skills(output, &skills);
    }
    let target = target()?;
    let manifest_name = format!("sss-{}-checksums.txt", release.tag_name);
    let archive_name = format!("sss-{}-{target}.tar.gz", release.tag_name);
    let manifest = github.asset(&release, &manifest_name, 1024 * 1024).await?;
    let bundle = github
        .asset(
            &release,
            &format!("{manifest_name}.sigstore.json"),
            4 * 1024 * 1024,
        )
        .await?;
    verify_manifest(&release.tag_name, &manifest, &bundle)?;
    let digest = manifest_digest(std::str::from_utf8(&manifest)?, &archive_name)?;
    let archive = github
        .asset(&release, &archive_name, 128 * 1024 * 1024)
        .await?;
    let binary = verified_binary(&archive, &digest)?;
    let exe = std::env::current_exe()?.canonicalize()?;
    install_binary(&binary, &version, &exe, skill_paths(), &skill_backups()?)?;
    Ok(())
}
fn install_binary(
    binary: &[u8],
    version: &semver::Version,
    exe: &Path,
    skills: Vec<PathBuf>,
    backups: &Path,
) -> Result<()> {
    let parent = exe.parent().context("executable has no parent")?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(parent.join(".sss-update.lock"))?;
    fs2::FileExt::try_lock_exclusive(&lock).context("another update is running")?;
    let current = env!("CARGO_PKG_VERSION");
    let mut candidate =
        tempfile::NamedTempFile::new_in(exe.parent().context("executable has no parent")?)?;
    candidate.write_all(binary)?;
    candidate.as_file().sync_all()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        candidate
            .as_file()
            .set_permissions(fs::Permissions::from_mode(0o755))?;
    }
    let candidate = candidate.into_temp_path();
    let output = candidate_output(&candidate, "--version")?;
    if !output.status.success()
        || String::from_utf8(output.stdout)?.trim() != format!("sss {version}")
    {
        bail!("release binary version mismatch")
    }
    let skill = candidate_output(&candidate, "--skill")?;
    if !skill.status.success() {
        bail!("release binary could not emit its skill")
    }
    let skill = String::from_utf8(skill.stdout)?;
    if !skill.starts_with("---\n") || !skill.lines().any(|l| l == "name: sss") {
        bail!("release skill is malformed")
    }
    // Back up and stage skills before replacing the running executable, so a failure changes neither.
    let refresh = SkillRefresh::prepare(skills, &skill, backups)?;
    candidate
        .persist(exe)
        .map_err(|e| e.error)
        .context("could not replace sss binary")?;
    let skills = refresh.commit();
    print_with_skills(
        json!({"updated":true,"previous_version":current,"version":version.to_string(),"binary":exe,"attestation_verified":true,"server_restart_required":true}),
        &skills,
    )
}
#[derive(Serialize)]
struct SkillBackup {
    skill: PathBuf,
    backup: PathBuf,
}
#[derive(Default, Serialize)]
struct SkillReport {
    skills_updated: Vec<PathBuf>,
    skills_backed_up: Vec<SkillBackup>,
    skills_failed: Vec<PathBuf>,
}
struct SkillRefresh {
    staged: Vec<(PathBuf, PathBuf, tempfile::NamedTempFile)>,
    backed_up: Vec<SkillBackup>,
}
impl SkillRefresh {
    fn prepare(paths: Vec<PathBuf>, skill: &str, backups: &Path) -> Result<Self> {
        let mut staged = Vec::new();
        let mut backed_up = Vec::new();
        for path in paths {
            if !path.exists() {
                continue;
            }
            let installed = fs::read(&path)?;
            if installed == skill.as_bytes() {
                continue;
            }
            if installed != SKILL.as_bytes() {
                backed_up.push(SkillBackup {
                    backup: back_up(&installed, backups)?,
                    skill: path.clone(),
                });
            }
            // Persisting over a symlink would replace the link instead of the shared file.
            let target = path.canonicalize()?;
            let mut file = tempfile::NamedTempFile::new_in(target.parent().unwrap())?;
            file.write_all(skill.as_bytes())?;
            file.as_file().sync_all()?;
            staged.push((path, target, file));
        }
        Ok(Self { staged, backed_up })
    }
    fn commit(self) -> SkillReport {
        let mut report = SkillReport {
            skills_backed_up: self.backed_up,
            ..Default::default()
        };
        for (path, target, file) in self.staged {
            match file.persist(&target) {
                Ok(_) => report.skills_updated.push(path),
                Err(_) => report.skills_failed.push(path),
            }
        }
        report
    }
}
fn back_up(content: &[u8], backups: &Path) -> Result<PathBuf> {
    fs::create_dir_all(backups)?;
    let backup = backups.join(format!("SKILL-{}.md", &crate::hash(content)[..16]));
    let mut file = tempfile::NamedTempFile::new_in(backups)?;
    file.write_all(content)?;
    file.as_file().sync_all()?;
    file.persist(&backup)
        .map_err(|e| e.error)
        .context("could not back up the installed skill")?;
    Ok(backup)
}
fn print_with_skills(mut output: serde_json::Value, skills: &SkillReport) -> Result<()> {
    let serde_json::Value::Object(report) = serde_json::to_value(skills)? else {
        unreachable!()
    };
    output.as_object_mut().unwrap().extend(report);
    println!("{output}");
    for SkillBackup { skill, backup } in &skills.skills_backed_up {
        eprintln!(
            "sss: replaced {}; previous content saved to {}",
            skill.display(),
            backup.display()
        );
    }
    if !skills.skills_failed.is_empty() {
        bail!("some skills could not be refreshed; regenerate them with sss --skill")
    }
    Ok(())
}
// A concurrent fork can briefly inherit a writable descriptor even after this
// process closes it. Linux then rejects exec with ETXTBSY until that child execs.
// Retry only that transient spawn error, never a failed candidate or verification.
fn candidate_output(path: &Path, argument: &str) -> std::io::Result<std::process::Output> {
    retry_text_busy(|| std::process::Command::new(path).arg(argument).output())
}
fn retry_text_busy<T>(mut operation: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    for attempt in 0..10 {
        match operation() {
            Err(error)
                if cfg!(target_os = "linux") && error.raw_os_error() == Some(26) && attempt < 9 =>
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            result => return result,
        }
    }
    unreachable!()
}
fn skill_backups() -> Result<PathBuf> {
    Ok(crate::notices::cache_root()
        .context("HOME or XDG_CACHE_HOME is required to back up skills")?
        .join("skill-backups"))
}
fn skill_paths() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Vec::new();
    };
    let codex = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"));
    let mut paths = vec![
        codex.join("skills/sss/SKILL.md"),
        home.join(".claude/skills/sss/SKILL.md"),
        home.join(".agents/skills/sss/SKILL.md"),
    ];
    paths.sort();
    paths.dedup();
    paths
}
fn target() -> Result<String> {
    let arch = std::env::consts::ARCH;
    if !matches!(arch, "aarch64" | "x86_64") {
        bail!("no release target for this CPU")
    }
    match std::env::consts::OS {
        "macos" => Ok(format!("{arch}-apple-darwin")),
        "linux" => Ok(format!(
            "{arch}-unknown-linux-{}",
            if cfg!(target_env = "musl") {
                "musl"
            } else {
                "gnu"
            }
        )),
        _ => bail!("self-update supports macOS and Linux"),
    }
}
fn verify_manifest(tag: &str, manifest: &[u8], bundle: &[u8]) -> Result<()> {
    let repository = RepositoryIdentity::parse(REPO)?
        .with_owner_id(1284876)
        .with_repository_id(1373982914);
    let policy = GithubPolicy::tag_release(repository, WORKFLOW, tag)?;
    let verifier = Verifier::github_public_good(policy)?;
    verifier
        .verify_bytes(manifest, &Bundle::from_json(bundle)?)
        .context("release checksum attestation did not verify")?;
    Ok(())
}
fn manifest_digest(manifest: &str, name: &str) -> Result<String> {
    let matches: Vec<_> = manifest
        .lines()
        .filter_map(|line| {
            let fields: Vec<_> = line.split_whitespace().collect();
            if fields.len() == 2
                && fields[1].trim_start_matches('*') == name
                && fields[0].len() == 64
                && fields[0].bytes().all(|b| b.is_ascii_hexdigit())
            {
                Some(fields[0].to_ascii_lowercase())
            } else {
                None
            }
        })
        .collect();
    if matches.len() != 1 {
        bail!("checksum manifest must contain exactly one digest for {name}")
    }
    Ok(matches[0].clone())
}
fn verified_binary(archive: &[u8], digest: &str) -> Result<Vec<u8>> {
    if crate::hash(archive) != digest {
        bail!("release archive checksum mismatch")
    }
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    let mut binary = None;
    for entry in tar.entries()? {
        let mut entry = entry?;
        if entry.path()?.as_ref() != Path::new("sss") {
            continue;
        }
        if !entry.header().entry_type().is_file()
            || binary.is_some()
            || entry.size() > 256 * 1024 * 1024
        {
            bail!("invalid release binary entry")
        }
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes)?;
        binary = Some(bytes);
    }
    binary.context("archive does not contain sss")
}
#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "linux")]
    #[test]
    fn retries_only_transient_text_busy_with_a_bound() {
        let mut attempts = 0;
        let result = retry_text_busy(|| {
            attempts += 1;
            if attempts < 3 {
                Err(std::io::Error::from_raw_os_error(26))
            } else {
                Ok("started")
            }
        });
        assert_eq!(result.unwrap(), "started");
        assert_eq!(attempts, 3);
        let mut attempts = 0;
        let error = retry_text_busy::<()>(|| {
            attempts += 1;
            Err(std::io::Error::from_raw_os_error(26))
        })
        .unwrap_err();
        assert_eq!(error.raw_os_error(), Some(26));
        assert_eq!(attempts, 10);
        let mut attempts = 0;
        let error = retry_text_busy::<()>(|| {
            attempts += 1;
            Err(std::io::Error::from_raw_os_error(13))
        })
        .unwrap_err();
        assert_eq!(error.raw_os_error(), Some(13));
        assert_eq!(attempts, 1);
    }
    // Public release assets from https://github.com/hmirin/sss/releases/tag/v0.7.0
    #[test]
    fn verifies_manifest_after_rekor_rollover() -> Result<()> {
        let manifest = include_bytes!("../tests/fixtures/rekor/sss-v0.7.0-checksums.txt");
        let bundle =
            include_bytes!("../tests/fixtures/rekor/sss-v0.7.0-checksums.txt.sigstore.json");
        verify_manifest("v0.7.0", manifest, bundle)?;
        assert!(verify_manifest("v0.7.1", manifest, bundle).is_err());
        assert!(verify_manifest("v0.7.0", b"tampered", bundle).is_err());
        Ok(())
    }

    #[test]
    fn rejects_untrusted_manifest() {
        assert!(verify_manifest("v0.2.0", b"fake", b"{}").is_err())
    }
    #[test]
    fn checksum_is_unambiguous() {
        let d = "a".repeat(64);
        assert_eq!(manifest_digest(&format!("{d}  x"), "x").unwrap(), d);
        assert!(manifest_digest(&format!("{d} x\n{d} x"), "x").is_err());
        assert!(manifest_digest("bad x", "x").is_err());
    }
    fn archive(link: bool) -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        let mut tar = tar::Builder::new(gz);
        let mut header = tar::Header::new_gnu();
        header.set_size(if link { 0 } else { 3 });
        header.set_mode(0o755);
        if link {
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_link_name("/tmp/other").unwrap();
        }
        header.set_cksum();
        tar.append_data(
            &mut header,
            "sss",
            if link { &b""[..] } else { &b"abc"[..] },
        )
        .unwrap();
        tar.into_inner().unwrap().finish().unwrap()
    }
    #[test]
    fn verifies_archive_before_extracting() {
        let a = archive(false);
        assert_eq!(verified_binary(&a, &crate::hash(&a)).unwrap(), b"abc");
        assert!(verified_binary(&a, &"0".repeat(64)).is_err());
        let a = archive(true);
        assert!(verified_binary(&a, &crate::hash(&a)).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn replacement_updates_every_skill_and_backs_up_other_content() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("sss");
        fs::write(&exe, b"old binary").unwrap();
        let skill = dir.path().join("SKILL.md");
        fs::write(&skill, SKILL).unwrap();
        let custom = dir.path().join("custom.md");
        fs::write(&custom, "custom skill").unwrap();
        let link = dir.path().join("link.md");
        std::os::unix::fs::symlink(&custom, &link).unwrap();
        let missing = dir.path().join("missing.md");
        let backups = dir.path().join("backups");
        let script=b"#!/bin/sh\ncase \"$1\" in\n--version) echo 'sss 9.0.0';;\n--skill) printf '%s\\n' '---' 'name: sss' 'description: Updated skill' '---';;\nesac\n";
        install_binary(
            script,
            &semver::Version::parse("9.0.0").unwrap(),
            &exe,
            vec![skill.clone(), custom.clone(), link.clone(), missing.clone()],
            &backups,
        )
        .unwrap();
        assert_eq!(fs::read(&exe).unwrap(), script);
        assert!(fs::read_to_string(skill).unwrap().contains("Updated skill"));
        assert!(fs::read_to_string(custom)
            .unwrap()
            .contains("Updated skill"));
        assert!(fs::symlink_metadata(link).unwrap().is_symlink());
        assert!(!missing.exists());
        let saved: Vec<_> = fs::read_dir(backups)
            .unwrap()
            .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
            .collect();
        assert_eq!(saved, ["custom skill"]);
    }
    #[cfg(unix)]
    #[test]
    fn failed_backup_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("sss");
        fs::write(&exe, b"old binary").unwrap();
        let custom = dir.path().join("custom.md");
        fs::write(&custom, "custom skill").unwrap();
        let blocked = dir.path().join("blocked");
        fs::write(&blocked, "not a directory").unwrap();
        let script = b"#!/bin/sh\ncase \"$1\" in\n--version) echo 'sss 9.0.0';;\n--skill) printf '%s\\n' '---' 'name: sss' '---';;\nesac\n";
        assert!(install_binary(
            script,
            &semver::Version::parse("9.0.0").unwrap(),
            &exe,
            vec![custom.clone()],
            &blocked,
        )
        .is_err());
        assert_eq!(fs::read(exe).unwrap(), b"old binary");
        assert_eq!(fs::read_to_string(custom).unwrap(), "custom skill");
    }
    #[cfg(unix)]
    #[test]
    fn wrong_candidate_preserves_installation() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("sss");
        fs::write(&exe, b"old binary").unwrap();
        let script = b"#!/bin/sh\necho 'sss 0.0.0'\n";
        assert!(install_binary(
            script,
            &semver::Version::parse("9.0.0").unwrap(),
            &exe,
            vec![],
            &dir.path().join("backups"),
        )
        .is_err());
        assert_eq!(fs::read(exe).unwrap(), b"old binary");
    }
}
