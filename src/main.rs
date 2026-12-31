mod auth;
mod client;
mod expiry;
mod notices;
mod server;
mod update;
use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "sss",
    version,
    about = "Simple Static Server: publish static files from any machine",
    subcommand_required = false
)]
pub struct Cli {
    #[arg(
        long,
        global = true,
        env = "SSS_UPSTREAM",
        default_value = "http://localhost:8080"
    )]
    pub upstream: String,
    #[arg(long, global = true)]
    pub project: Option<String>,
    #[arg(
        long = "basic_auth",
        global = true,
        env = "SSS_BASIC_AUTH",
        hide_env_values = true
    )]
    pub basic_auth: Option<String>,
    #[arg(long)]
    pub skill: bool,
    #[command(subcommand)]
    pub command: Option<Command>,
}
#[derive(Subcommand)]
pub enum Command {
    /// Run the HTTP server.
    Serve {
        #[arg(long, env = "SSS_LISTEN", default_value = "127.0.0.1")]
        listen: std::net::IpAddr,
        #[arg(long, env = "SSS_PORT", default_value_t = 8080)]
        port: u16,
        #[arg(long, env = "SSS_DATA_DIR")]
        data_dir: Option<PathBuf>,
        #[arg(long, env = "SSS_PUBLIC_URL")]
        public_url: Option<String>,
        /// Server Write requires Admin and a JSON array of username:password strings. For new/config, pass one project rule instead.
        #[arg(
            long = "basic_auth_write",
            env = "SSS_BASIC_AUTH_WRITE",
            hide_env_values = true
        )]
        server_write: Option<String>,
        /// Basic credentials for viewing projects with inherited view access. Requires admin.
        #[arg(
            long = "basic_auth_view",
            env = "SSS_BASIC_AUTH_VIEW",
            hide_env_values = true
        )]
        server_view: Option<String>,
        /// Default idle lifetime for new projects (e.g. 7d, 12h, or none).
        #[arg(long, env = "SSS_DEFAULT_EXPIRES_IN", default_value = "none")]
        default_expires_in: String,
        /// Viewing policy for new projects when no viewing rule is supplied.
        #[arg(
            long,
            env = "SSS_DEFAULT_VIEW_AUTH",
            value_enum,
            default_value = "inherit"
        )]
        default_view_auth: auth::DefaultViewAuth,
        /// Default cleanup action at expiration for new projects.
        #[arg(long, env = "SSS_DEFAULT_ON_EXPIRE", default_value = "delete")]
        default_on_expire: expiry::ExpiryAction,
        /// Maximum time to process one request, including receiving its body.
        #[arg(long, env = "SSS_REQUEST_TIMEOUT_SECONDS", default_value_t = 180)]
        request_timeout_seconds: u64,
        /// Maximum charged storage across all projects.
        #[arg(long, env = "SSS_MAX_TOTAL_STORAGE", default_value = "10GiB")]
        max_total_storage: String,
        /// Check the latest stable release for update notices.
        #[arg(long, env = "SSS_UPDATE_CHECK", value_enum, default_value = "on")]
        update_check: OnOff,
    },
    /// Create a project (Server Write). Policy overrides require Admin.
    New(ProjectArgs),
    /// List projects (Server Write).
    List {
        /// List only closed projects and expired projects retained by policy.
        #[arg(long)]
        closed: bool,
    },
    /// Close a project without changing its content or expiration.
    Close,
    /// Resume a closed or retained expired project.
    Resume {
        /// Replace the idle lifetime when resuming (e.g. 30d or none).
        #[arg(long)]
        expires_in: Option<String>,
    },
    /// Show project URLs, storage usage, access rules, and expiration.
    Info,
    /// Diagnose server connectivity and authentication.
    Doctor,
    /// Compare local files with the published snapshot without changing it.
    Diff { dir: PathBuf },
    /// Add or replace selected files.
    Upload {
        #[arg(required = true)]
        files: Vec<PathBuf>,
    },
    /// Mirror a directory, including deletions.
    Sync {
        dir: PathBuf,
        #[arg(long)]
        dry_run: bool,
        /// Publish after changes settle; Ctrl-C stops watching.
        #[arg(long, conflicts_with = "dry_run")]
        watch: bool,
    },
    /// Delete selected files (Project Write), or the entire project with no files (Admin).
    Delete { files: Vec<String> },
    /// Edit name, comments or events. Authentication, expiration and storage require Admin.
    Config(ProjectArgs),
    /// List, resolve, or reopen page comments.
    #[command(args_conflicts_with_subcommands = true)]
    Comments {
        #[command(subcommand)]
        action: Option<CommentAction>,
        #[arg(long, value_enum)]
        status: Option<CommentFilter>,
        /// Return threads whose latest message is from a viewer, polling for up to this duration (e.g. 30s or 30m).
        #[arg(long, value_parser = parse_wait_duration, conflicts_with = "status")]
        wait: Option<std::time::Duration>,
    },
    /// List project viewer events after a cursor.
    Events {
        /// Return events after this cursor.
        #[arg(long, default_value_t = 0)]
        after: u64,
        /// Poll for events until this duration elapses (e.g. 30s or 2m).
        #[arg(long, value_parser = parse_wait_duration)]
        wait: Option<std::time::Duration>,
    },
    /// List retained versions.
    Versions,
    /// Select a retained version as current.
    Rollback { version: u64 },
    /// Delete a retained version other than the current version (Admin).
    DeleteVersion { version: u64 },
    /// Install the latest verified release and refresh registered embedded skills.
    Update {
        #[arg(long)]
        check: bool,
    },
}
#[derive(Subcommand)]
pub enum CommentAction {
    /// Reply in a comment thread.
    Reply {
        number: u64,
        #[arg(long)]
        body: String,
        /// Name shown on the reply (default: Publisher).
        #[arg(long)]
        author: Option<String>,
    },
    /// Resolve a comment thread after publishing its fix.
    Resolve {
        number: u64,
        #[arg(long)]
        fixed_in: Option<u64>,
        /// Text left in the thread with the resolution.
        #[arg(long)]
        message: Option<String>,
        #[arg(long)]
        author: Option<String>,
    },
    /// Reopen a comment thread.
    Reopen {
        number: u64,
        #[arg(long)]
        message: Option<String>,
        #[arg(long)]
        author: Option<String>,
    },
    /// Delete a comment thread, or one reply with --reply.
    Delete {
        number: u64,
        #[arg(long)]
        reply: Option<u64>,
    },
}
#[derive(Clone, Copy, ValueEnum)]
pub enum CommentFilter {
    Open,
    Resolved,
    All,
}
impl CommentFilter {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Resolved => "resolved",
            Self::All => "all",
        }
    }
}
#[derive(Clone, Copy, ValueEnum)]
pub enum OnOff {
    On,
    Off,
}
impl OnOff {
    pub fn enabled(self) -> bool {
        matches!(self, Self::On)
    }
}
fn parse_wait_duration(value: &str) -> std::result::Result<std::time::Duration, String> {
    match expiry::duration(value) {
        Ok(Some(seconds)) => Ok(std::time::Duration::from_secs(seconds as u64)),
        Ok(None) => Err("wait duration must be finite".into()),
        Err(_) => Err("expected a positive duration such as 30s, 2m, or 1h".into()),
    }
}
#[derive(Args)]
pub struct ProjectArgs {
    #[arg(long)]
    pub name: Option<String>,
    /// Idle lifetime; resets on publish, rollback, or setting it (e.g. 7d, 12h, or none).
    #[arg(long)]
    pub expires_in: Option<String>,
    /// Delete expired content or retain it in storage while keeping it inaccessible.
    #[arg(long)]
    pub on_expire: Option<expiry::ExpiryAction>,
    /// Maximum charged storage for this project.
    #[arg(long)]
    pub max_storage: Option<String>,
    #[arg(long, value_enum)]
    pub comments: Option<OnOff>,
    #[arg(long, value_enum)]
    pub events: Option<OnOff>,
    #[arg(long)]
    pub config: Option<PathBuf>,
    #[arg(long = "basic_auth_view")]
    pub view: Option<String>,
    #[arg(long = "basic_auth_write")]
    pub write: Option<String>,
}
#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    if cli.skill {
        print!("{}", include_str!("../skill.md"));
        return;
    }
    let result = match &cli.command {
        Some(Command::Serve {
            listen,
            port,
            data_dir,
            public_url,
            server_write,
            server_view,
            default_expires_in,
            default_view_auth,
            default_on_expire,
            request_timeout_seconds,
            max_total_storage,
            update_check,
        }) => match data_dir.clone().map(Ok).unwrap_or_else(default_data_dir) {
            Ok(root) => {
                let url = public_url
                    .clone()
                    .unwrap_or_else(|| format!("http://localhost:{port}"));
                server::serve(
                    std::net::SocketAddr::new(*listen, *port),
                    &root,
                    &url,
                    cli.basic_auth.as_deref(),
                    server::ServeOptions {
                        server_write: server_write.as_deref(),
                        server_view: server_view.as_deref(),
                        default_expires_in,
                        default_on_expire: *default_on_expire,
                        default_view_auth: *default_view_auth,
                        request_timeout: std::time::Duration::from_secs(*request_timeout_seconds),
                        max_total_storage,
                        update_check: update_check.enabled(),
                    },
                )
                .await
            }
            Err(e) => Err(e),
        },
        Some(Command::Update { check }) => update::run(*check).await,
        Some(_) => client::run(&cli).await,
        None => {
            use clap::CommandFactory;
            Cli::command().print_help().map_err(Into::into)
        }
    };
    if let Err(e) = result {
        eprintln!("{}", serde_json::json!({"error":format!("{e:#}")}));
        std::process::exit(1);
    }
}
fn default_data_dir() -> anyhow::Result<PathBuf> {
    Ok(PathBuf::from(
        std::env::var_os("HOME")
            .ok_or_else(|| anyhow::anyhow!("HOME is unset; provide --data-dir"))?,
    )
    .join(".sss"))
}
pub fn hash(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(bytes))
}
pub fn id(bytes: usize) -> String {
    use rand::RngCore;
    let mut data = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut data);
    hex::encode(data)
}
pub fn valid_path(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= 1024
        && !p.contains(['\\', '\0', ':'])
        && p.split('/').all(|x| {
            !x.is_empty()
                && x != "."
                && x != ".."
                && !x.starts_with('.')
                && !matches!(x, "node_modules" | "target")
                && !x.ends_with(".pem")
                && !x.ends_with(".key")
        })
        && p.split('/').next() != Some("versions")
        && p.split('/').next() != Some("_sss")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wait_duration() {
        assert_eq!(parse_wait_duration("30s").unwrap().as_secs(), 30);
        assert_eq!(parse_wait_duration("2m").unwrap().as_secs(), 120);
        for value in [
            "",
            "0s",
            "-1s",
            "1",
            "1ms",
            "none",
            "999999999999999999999w",
        ] {
            assert!(parse_wait_duration(value).is_err(), "{value}");
        }
    }

    #[test]
    fn parses_events_command_options() {
        let cli = Cli::try_parse_from([
            "sss",
            "events",
            "--project",
            "abc123",
            "--after",
            "7",
            "--wait",
            "30s",
        ])
        .unwrap();
        assert_eq!(cli.project.as_deref(), Some("abc123"));
        match cli.command {
            Some(Command::Events { after, wait }) => {
                assert_eq!(after, 7);
                assert_eq!(wait.unwrap().as_secs(), 30);
            }
            _ => panic!("expected events command"),
        }
    }
}
