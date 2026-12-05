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
        update_check: CommentSetting,
    },
    /// Create a project. Does not change the working directory or save credentials.
    New(ProjectArgs),
    /// List projects (shared authentication).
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
    /// Delete selected files, or the entire project when no files are specified.
    Delete { files: Vec<String> },
    /// Change project name, authentication, expiration, or storage limit (shared authentication).
    Config(ProjectArgs),
    /// List, resolve, or reopen page comments.
    #[command(args_conflicts_with_subcommands = true)]
    Comments {
        #[command(subcommand)]
        action: Option<CommentAction>,
        #[arg(long, value_enum)]
        status: Option<CommentFilter>,
    },
    /// List retained versions.
    Versions,
    /// Select a retained version as current.
    Rollback { version: u64 },
    /// Delete a retained version other than the current version.
    DeleteVersion { version: u64 },
    /// Install the latest verified release and refresh registered embedded skills.
    Update {
        #[arg(long)]
        check: bool,
    },
}
#[derive(Subcommand)]
pub enum CommentAction {
    /// Resolve a comment after publishing its fix.
    Resolve {
        number: u64,
        #[arg(long)]
        fixed_in: Option<u64>,
    },
    /// Reopen a comment.
    Reopen { number: u64 },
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
pub enum CommentSetting {
    On,
    Off,
}
impl CommentSetting {
    pub fn enabled(self) -> bool {
        matches!(self, Self::On)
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
    pub comments: Option<CommentSetting>,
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
