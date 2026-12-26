#![warn(clippy::pedantic)]
#![allow(clippy::assert_is_empty)]
#![allow(
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate
)]

use std::io::{self, IsTerminal as _};
use std::path::{Path, PathBuf};

#[cfg(feature = "full")]
pub use crate::serve_args::{CodeNavigationAdmission, ServeAcpArgs, ServeArgs};
use anyhow::Context as _;
use clap::{Args, Parser, Subcommand};
#[cfg(feature = "full")]
pub mod cardea;
#[cfg(feature = "full")]
mod machine_owner;
#[cfg(feature = "full")]
pub mod model_audit;
#[cfg(feature = "full")]
pub mod transcript_check;

#[derive(Parser)]
#[command(
    name = "matrix",
    version,
    about = "Matrix — drive coding-agent CLIs from anywhere over ACP",
    after_help = "The legacy cowboy invocation remains supported. Product clients sign in with `matrix login https://<origin>`; Matrix opens the configured browser login and stores a sender-constrained device credential locally.\n\nMachine registration is separate:\n  1. In the Matrix UI, create a one-time Machine code\n  2. matrix register https://<origin>\n  3. Paste the one-time token when asked\n\nThe default register command runs Matrix Machine in the current terminal. Add --background to install and start a user background service.\nMatrix assigns the machine id. Each Service gets isolated Machine state under ~/.local/state/matrix-machine/services/ (existing Cowboy state is reused).\nMatrix Service stores only the public key."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Delegate bounded work to Codex on the current session's execution target.
    #[cfg(unix)]
    #[command(after_help = crate::managed_calls::cli::START_HELP)]
    Codex(crate::managed_calls::cli::StartArgs),
    /// Delegate bounded work to Claude on the current session's execution target.
    #[cfg(unix)]
    #[command(after_help = crate::managed_calls::cli::START_HELP)]
    Claude(crate::managed_calls::cli::StartArgs),
    /// Get a second-opinion review of this worktree's change from another
    /// agent. Optional focus text on stdin; prints only the findings, or one
    /// `skipped:` line when the session does not allow reviews.
    #[cfg(unix)]
    Review(crate::managed_calls::cli::ReviewArgs),
    /// Observe and control parent-scoped managed agent calls.
    #[cfg(unix)]
    Call(crate::managed_calls::cli::CallArgs),
    /// Serve this session's Matrix tools to its agent as a stdio MCP server.
    /// Outside a Matrix session it advertises no tools.
    #[cfg(unix)]
    Mcp(crate::agent_mcp::McpArgs),
    /// Query, aggregate and analyze `OTel` evidence where it is stored.
    Logs(Box<crate::logs::cli::LogsArgs>),
    /// Inspect, validate and safely change the Service or Device configuration
    /// file. See docs/configuration.md.
    Config(crate::config::cli::ConfigArgs),
    /// Run the Matrix daemon (HTTP + WebSocket). The long-running systemd
    /// service that owns the Hub + supervisor; every surface (Web UI, phone,
    /// native shell) connects to it as a client.
    #[cfg(feature = "full")]
    Serve(Box<ServeArgs>),
    /// Expose the running Matrix daemon as a stdio ACP agent for Zed or any
    /// other ACP client. This is a thin bridge; it never starts a second Hub.
    #[cfg(feature = "full")]
    ServeAcp(ServeAcpArgs),
    /// Sign this computer in through Matrix's browser login or the Cardea CLI broker.
    #[cfg(feature = "full")]
    Login(LoginArgs),
    /// List, update, reload, hibernate, prompt, clear, rename, delete or start
    /// sessions through this computer's login, as the Web UI does.
    #[cfg(feature = "full")]
    Session(crate::product_cli::SessionArgs),
    /// Inspect and configure inherited Sessions directory defaults.
    #[cfg(feature = "full")]
    Dir(crate::product_cli::DirArgs),
    /// Inspect Provider subscriptions and manage an explicit native login.
    #[cfg(feature = "full")]
    Account(crate::product_cli::accounts::AccountArgs),
    /// Author, validate, stage, inspect, and control Matrix Automations.
    #[cfg(feature = "full")]
    Automation(crate::product_cli::automations::AutomationArgs),
    /// Forward to the standalone Fleet CLI.
    #[cfg(feature = "full")]
    Fleet(crate::product_cli::fleet::FleetArgs),
    /// Manage declarative session A/B experiments, approval proposals, and telemetry reports.
    #[cfg(feature = "full")]
    Experiments(crate::product_cli::experiments::ExperimentsArgs),
    /// Call any authenticated Matrix HTTP route through this computer's login.
    #[cfg(feature = "full")]
    Api(crate::product_cli::ApiArgs),
    /// Send any Matrix WebSocket command through this computer's login.
    #[cfg(feature = "full")]
    Send(crate::product_cli::SendArgs),
    /// Operate the Controller through its explicitly enabled private host endpoint.
    #[cfg(all(feature = "full", unix))]
    Operator(crate::local_operator::OperatorArgs),
    /// Offline Cardea catalog preparation; human activation remains required.
    #[cfg(feature = "full")]
    Cardea {
        #[command(subcommand)]
        command: cardea::Command,
    },
    /// Debug: drive one provider end-to-end (spawn, initialize, prompt, stream).
    #[cfg(feature = "full")]
    TryAgent(TryAgentArgs),
    /// Create a short-lived, single-use token for enrolling a remote Machine.
    #[cfg(feature = "full")]
    MachineEnroll(MachineEnrollArgs),
    /// Revoke a remote Machine identity. Re-enrollment requires a new token
    /// and creates an explicit key-rotation boundary.
    #[cfg(feature = "full")]
    MachineRevoke(MachineRevokeArgs),
    /// Copy a complete Matrix `PostgreSQL` store into a new `SQLite` database.
    ///
    /// The destination must not exist. The source is read through one
    /// repeatable-read transaction, and the destination is committed only
    /// after every table and integrity check succeeds.
    #[cfg(feature = "full")]
    StoreCopy(StoreCopyArgs),
    /// Restore drill: move the sign-ins of a stopped private copy to auth.sqlite3.
    ///
    /// Only for a copy that still has the mark of a backup. Refuses the directories
    /// where a Service keeps live data. Prints how many rows moved, as JSON.
    #[cfg(feature = "full")]
    #[command(hide = true)]
    AuthMoveDrill(AuthMoveDrillArgs),
    /// Print, as JSON, what the daily model audit asks of the stores.
    ///
    /// Reads the database and the Home ledger beside a serving Controller. It
    /// takes no write lock, creates and migrates nothing.
    #[cfg(feature = "full")]
    ModelAudit {
        #[command(subcommand)]
        command: model_audit::Command,
    },
    /// Print, as JSON, which transcripts could move to the Home ledger, and why
    /// the others could not.
    ///
    /// Reads the database and the Home ledger beside a serving Controller. It
    /// moves nothing, takes no write lock, creates and migrates nothing.
    #[cfg(feature = "full")]
    TranscriptCheck(transcript_check::TranscriptCheckArgs),
    /// Register this computer with a Matrix instance.
    ///
    /// Create a one-time code in the web UI first, then run:
    ///   `matrix register https://matrix.example`
    /// and paste the token. Matrix assigns the machine id and generates an
    /// Ed25519 key on this computer (mode 0600). The private key never leaves
    /// this machine.
    Register(RegisterArgs),
    /// Show this computer's Machine fingerprint and private-key path.
    Identity(IdentityArgs),
    /// Check an untrusted composition proposal without installing or authorizing it.
    Composition {
        #[command(subcommand)]
        command: CompositionCommand,
    },
}

#[derive(Subcommand)]
pub enum CompositionCommand {
    /// Validate scopes, placements and explicit dependencies; print a read-only report.
    Check { file: PathBuf },
}

#[cfg(test)]
mod composition_cli_tests {
    use super::*;

    #[test]
    fn composition_is_an_explicit_read_only_command() {
        let cli = Cli::try_parse_from(["cowboy", "composition", "check", "proposal.json"]).unwrap();
        assert!(matches!(cli.command, Command::Composition {
            command: CompositionCommand::Check { file }
        } if file == Path::new("proposal.json")));
        assert!(
            Cli::try_parse_from(["cowboy", "composition", "activate", "proposal.json"]).is_err()
        );
        assert!(
            Cli::try_parse_from([
                "cowboy",
                "composition",
                "check",
                "--authorize",
                "proposal.json"
            ])
            .is_err()
        );
    }

    #[cfg(feature = "full")]
    #[test]
    fn experiments_cli_parses_all_lifecycle_subcommands() {
        assert!(Cli::try_parse_from(["cowboy", "experiments", "apply", "spec.toml"]).is_ok());
        assert!(
            Cli::try_parse_from([
                "cowboy",
                "experiments",
                "list",
                "--state",
                "running",
                "--layer",
                "cowboy_mcp",
                "--format",
                "text",
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from(["cowboy", "experiments", "show", "exp-1", "--revision", "2",])
                .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "cowboy",
                "experiments",
                "report",
                "exp-1",
                "--mode",
                "exploratory",
                "--provider",
                "codex",
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "cowboy",
                "experiments",
                "approve",
                "prop-1",
                "--operation",
                "op-1",
                "--reason",
                "lgtm",
            ])
            .is_ok()
        );
        assert!(Cli::try_parse_from(["cowboy", "experiments", "reject", "prop-1"]).is_ok());
        assert!(Cli::try_parse_from(["cowboy", "experiments", "pause", "exp-1"]).is_ok());
        assert!(Cli::try_parse_from(["cowboy", "experiments", "fence", "exp-1"]).is_ok());
        assert!(Cli::try_parse_from(["cowboy", "experiments", "clear-fence", "exp-1"]).is_ok());
        assert!(
            Cli::try_parse_from([
                "cowboy",
                "experiments",
                "conclude",
                "exp-1",
                "--winner",
                "v2_compact",
            ])
            .is_ok()
        );
    }
}

#[cfg(feature = "full")]
#[derive(Args)]
pub struct AuthMoveDrillArgs {
    /// The main Store of the copy. Its directory is the data directory.
    #[arg(long)]
    pub database: PathBuf,
    /// The state directory of the restored Home.
    #[arg(long)]
    pub home: PathBuf,
}

#[cfg(feature = "full")]
#[derive(Args)]
pub struct StoreCopyArgs {
    /// `PostgreSQL` source URL.
    #[arg(long)]
    pub source: String,
    /// New `SQLite` destination URL. The database file must not exist.
    #[arg(long)]
    pub destination: String,
    /// Matrix data directory whose artifacts remain shared across the cutover.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_DATA_DIR", "COWBOY_DATA_DIR"), default_value_os_t = crate::config::compat::service_data_dir())]
    pub data_dir: PathBuf,
}

#[cfg(feature = "full")]
#[derive(Args)]
pub struct MachineEnrollArgs {
    #[command(flatten)]
    owner: machine_owner::Target,
    #[arg(long, env = crate::config::compat::env_name("MATRIX_DATABASE_URL", "COWBOY_DATABASE_URL"))]
    database_url: Option<String>,
    /// Legacy PostgreSQL-only spelling. Kept for deployed callers while the
    /// backend-neutral flag becomes canonical.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_POSTGRES_URL", "COWBOY_POSTGRES_URL"), hide = true)]
    postgres_url: Option<String>,
    #[arg(long, env = crate::config::compat::env_name("MATRIX_DATA_DIR", "COWBOY_DATA_DIR"), default_value_os_t = crate::config::compat::service_data_dir())]
    data_dir: PathBuf,
    #[arg(long)]
    machine_id: String,
    #[arg(long)]
    display_name: String,
    #[arg(long, default_value_t = 600)]
    ttl_seconds: i64,
}

#[cfg(feature = "full")]
#[derive(Args)]
pub struct MachineRevokeArgs {
    #[command(flatten)]
    owner: machine_owner::Target,
    #[arg(long, env = crate::config::compat::env_name("MATRIX_DATABASE_URL", "COWBOY_DATABASE_URL"))]
    database_url: Option<String>,
    /// Legacy PostgreSQL-only spelling. Kept for deployed callers while the
    /// backend-neutral flag becomes canonical.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_POSTGRES_URL", "COWBOY_POSTGRES_URL"), hide = true)]
    postgres_url: Option<String>,
    #[arg(long, env = crate::config::compat::env_name("MATRIX_DATA_DIR", "COWBOY_DATA_DIR"), default_value_os_t = crate::config::compat::service_data_dir())]
    data_dir: PathBuf,
    #[arg(long)]
    machine_id: String,
}

#[derive(Args)]
pub struct RegisterArgs {
    /// Published HTTPS origin of the Matrix instance.
    pub origin: String,
    /// Optional override. When omitted, Matrix assigns the id from the
    /// enrollment token when this computer first connects.
    pub machine_id: Option<String>,
    #[arg(long)]
    pub display_name: Option<String>,
    /// `id=/absolute/path` workspace the Machine may use. Defaults to `home=$HOME`.
    #[arg(long = "workspace")]
    pub workspaces: Vec<String>,
    /// Read the one-time token from a mode-0600 file instead of the TTY.
    #[arg(long)]
    pub token_file: Option<PathBuf>,
    /// Install and keep Matrix Machine running as a background service.
    #[arg(long, default_value_t = false)]
    pub background: bool,
    /// Override the Service-scoped Machine state directory.
    #[arg(long)]
    pub state_dir: Option<PathBuf>,
}

#[derive(Args)]
pub struct IdentityArgs {
    /// Override the Machine state directory (default ~/.local/state/matrix-machine, existing Cowboy state reused).
    #[arg(long)]
    state_dir: Option<PathBuf>,
}

#[cfg(feature = "full")]
#[derive(Args)]
pub struct LoginArgs {
    /// Published HTTPS origin of the Matrix instance.
    pub origin: String,

    /// Override the private device-credential directory.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_AUTH_STATE_DIR", "COWBOY_AUTH_STATE_DIR"))]
    pub auth_state_dir: Option<PathBuf>,

    /// Name shown when approving this computer and in Account → Devices.
    #[arg(long)]
    pub device_name: Option<String>,
    /// Use the native Cardea device broker instead of a Matrix browser login.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_CARDEA_PROFILE", "COWBOY_CARDEA_PROFILE"))]
    pub cardea_profile: Option<String>,
}

#[cfg(feature = "full")]
#[derive(Args)]
pub struct TryAgentArgs {
    /// Agent Plugin id from the active Matrix Plugin Catalog.
    #[arg(long)]
    provider: String,
    /// Working directory for the session.
    #[arg(long, default_value = ".")]
    cwd: PathBuf,
    /// The prompt to send.
    prompt: String,
}

impl Cli {
    /// Runs the selected Matrix command until it exits.
    ///
    /// # Errors
    ///
    /// Returns an error when command validation, startup, or the selected
    /// long-running service fails.
    #[allow(clippy::too_many_lines)]
    #[cfg_attr(not(feature = "full"), allow(clippy::unused_async))]
    pub async fn run(self) -> anyhow::Result<()> {
        // Reqwest is deliberately provider-neutral. Install the one selected
        // rustls provider before any command can construct an HTTPS client;
        // background startup order must not decide whether TLS panics.
        let _ = rustls::crypto::ring::default_provider().install_default();
        match self.command {
            Command::Logs(args) => args.run().await,
            #[cfg(unix)]
            Command::Codex(args) => crate::managed_calls::cli::start("codex", args).await,
            #[cfg(unix)]
            Command::Claude(args) => crate::managed_calls::cli::start("claude-code", args).await,
            #[cfg(unix)]
            Command::Review(args) => crate::managed_calls::cli::review(args).await,
            #[cfg(unix)]
            Command::Call(args) => crate::managed_calls::cli::call(args).await,
            #[cfg(unix)]
            Command::Mcp(args) => crate::agent_mcp::serve(args).await,
            Command::Config(args) => args.run(),
            #[cfg(feature = "full")]
            Command::Serve(args) => crate::controller_hooks::serve(*args).await,
            #[cfg(feature = "full")]
            Command::ServeAcp(args) => {
                crate::controller_hooks::init_tracing();
                crate::acp_bridge::serve(args).await
            }
            #[cfg(feature = "full")]
            Command::Login(args) => login_client(args).await,
            #[cfg(feature = "full")]
            Command::Session(args) => Box::pin(crate::product_cli::run_session(args)).await,
            #[cfg(feature = "full")]
            Command::Dir(args) => Box::pin(crate::product_cli::run_dir(args)).await,
            #[cfg(feature = "full")]
            Command::Account(args) => Box::pin(crate::product_cli::accounts::run(args)).await,
            #[cfg(feature = "full")]
            Command::Automation(args) => Box::pin(crate::product_cli::automations::run(args)).await,
            #[cfg(feature = "full")]
            Command::Fleet(args) => Box::pin(crate::product_cli::fleet::run(args)).await,
            #[cfg(feature = "full")]
            Command::Experiments(args) => {
                Box::pin(crate::product_cli::experiments::run(args)).await
            }
            #[cfg(feature = "full")]
            Command::Api(args) => Box::pin(crate::product_cli::run_api(args)).await,
            #[cfg(feature = "full")]
            Command::Send(args) => Box::pin(crate::product_cli::run_send(args)).await,
            #[cfg(all(feature = "full", unix))]
            Command::Operator(args) => crate::local_operator::run(args).await,
            #[cfg(feature = "full")]
            Command::Cardea { command } => cardea::run(command),
            #[cfg(feature = "full")]
            Command::TryAgent(args) => run_trial_agent(args).await,
            #[cfg(feature = "full")]
            Command::MachineEnroll(args) => enroll_machine(args).await,
            #[cfg(feature = "full")]
            Command::MachineRevoke(args) => {
                if args.owner.selected()? {
                    return args
                        .owner
                        .send(
                            &args.data_dir,
                            crate::store::machine_commands::Command::Revoke {
                                machine_id: args.machine_id,
                            },
                        )
                        .await;
                }
                let database_url =
                    machine_database_url(args.database_url, args.postgres_url, &args.data_dir)?;
                let store =
                    crate::store::Store::connect(&database_url, args.data_dir.join("artifacts"))
                        .await?;
                store.migrate().await?;
                store.revoke_machine(&args.machine_id).await
            }
            #[cfg(feature = "full")]
            Command::StoreCopy(args) => run_store_copy(args).await,
            #[cfg(feature = "full")]
            Command::AuthMoveDrill(args) => run_auth_move_drill(args).await,
            #[cfg(feature = "full")]
            Command::ModelAudit { command } => model_audit::run(command).await,
            #[cfg(feature = "full")]
            Command::TranscriptCheck(args) => transcript_check::run(args).await,
            Command::Register(args) => register_computer(args).await,
            Command::Composition {
                command: CompositionCommand::Check { file },
            } => crate::composition::check_file(&file),
            Command::Identity(args) => show_machine_identity(args),
        }
    }
}

fn show_machine_identity(args: IdentityArgs) -> anyhow::Result<()> {
    let state_dirs = crate::machine_install::identity_state_dirs(args.state_dir)?;
    anyhow::ensure!(
        !state_dirs.is_empty(),
        "this computer has no Machine key yet; run matrix register (or cowboy register) first"
    );
    for (index, state_dir) in state_dirs.iter().enumerate() {
        let identity = crate::machine_auth::MachineIdentity::load_or_create(state_dir)?;
        let fingerprint = crate::machine_auth::fingerprint(identity.public_key())?;
        if index > 0 {
            println!();
        }
        if let Some(service_id) = state_dir.file_name().and_then(|name| name.to_str())
            && crate::service_identity::valid_service_id(service_id)
        {
            println!("Service id:      {service_id}");
        }
        let origin = std::fs::read_to_string(state_dir.join("service-origin"))
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        if let Some(origin) = origin {
            println!("Service origin:  {origin}");
        }
        println!("Fingerprint:     {fingerprint}");
        println!("Private key:     {}", identity.private_key_path().display());
        println!("State:           {}", state_dir.display());
    }
    println!("Keep the private key on this computer. Matrix Service stores only the public key.");
    Ok(())
}

#[cfg(feature = "full")]
fn machine_database_url(
    database: Option<String>,
    postgres: Option<String>,
    root: &Path,
) -> anyhow::Result<String> {
    match database.or(postgres) {
        Some(url) => Ok(url),
        None => crate::config::compat::existing_sqlite_url(root)?
            .context("--database-url is required when no existing SQLite database is selected"),
    }
}

#[cfg(feature = "full")]
async fn enroll_machine(args: MachineEnrollArgs) -> anyhow::Result<()> {
    if args.owner.selected()? {
        return args
            .owner
            .send(
                &args.data_dir,
                crate::store::machine_commands::Command::Enroll {
                    machine_id: args.machine_id,
                    display_name: args.display_name,
                    ttl_seconds: args.ttl_seconds,
                },
            )
            .await;
    }
    let database_url = machine_database_url(args.database_url, args.postgres_url, &args.data_dir)?;
    let store =
        crate::store::Store::connect(&database_url, args.data_dir.join("artifacts")).await?;
    store.migrate().await?;
    let token = store
        .create_machine_enrollment(&args.machine_id, &args.display_name, args.ttl_seconds)
        .await?;
    println!("{token}");
    Ok(())
}

#[cfg(feature = "full")]
async fn login_client(args: LoginArgs) -> anyhow::Result<()> {
    crate::controller_hooks::init_tracing();
    let base_url = crate::client_auth_client::normalized_base_url(&args.origin)?;
    let authentication = crate::client_auth_client::ClientAuthentication::new(
        base_url.clone(),
        None,
        args.auth_state_dir,
        args.device_name,
    )?;
    if let Some(profile) = args.cardea_profile.as_deref() {
        authentication.ensure_cardea_login(profile).await?;
    } else {
        authentication.ensure_login().await?;
    }
    eprintln!("Matrix login ready for {base_url}");
    Ok(())
}

#[cfg(feature = "full")]
async fn run_trial_agent(args: TryAgentArgs) -> anyhow::Result<()> {
    crate::controller_hooks::init_tracing();
    let spec = crate::provider::lookup(&args.provider)
        .ok_or_else(|| anyhow::anyhow!("unknown provider {:?}", args.provider))?;
    tokio::task::LocalSet::new()
        .run_until(crate::acp::run_oneshot(&spec, args.cwd, args.prompt))
        .await
}

#[cfg(feature = "full")]
async fn run_auth_move_drill(args: AuthMoveDrillArgs) -> anyhow::Result<()> {
    let live = [
        PathBuf::from("/var/lib"),
        PathBuf::from("/var/lib/matrix"),
        PathBuf::from("/var/lib/matrix-home-admission"),
        crate::config::compat::service_data_dir(),
    ];
    let moved = crate::store::move_a_copy(&args.database, &args.home, &live).await?;
    let rows: std::collections::BTreeMap<_, _> = moved.into_iter().collect();
    println!("{}", serde_json::json!({"moved": rows, "equal": true}));
    Ok(())
}

#[cfg(feature = "full")]
async fn run_store_copy(args: StoreCopyArgs) -> anyhow::Result<()> {
    let report = crate::store::postgres_to_sqlite(
        &args.source,
        &args.destination,
        args.data_dir.join("artifacts"),
    )
    .await?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

async fn register_computer(args: RegisterArgs) -> anyhow::Result<()> {
    let token = read_enrollment_token(args.token_file.as_deref())?;
    let workspaces = if args.workspaces.is_empty() {
        default_home_workspace()?
    } else {
        args.workspaces
    };
    let report = crate::machine_install::register(
        &args.origin,
        args.machine_id.as_deref(),
        args.display_name.as_deref(),
        &workspaces,
        &token,
        args.background,
        args.state_dir,
    )
    .await?;
    print_register_report(&report);
    if args.background {
        println!("Matrix Machine is starting in the background.");
        return Ok(());
    }
    println!();
    println!("Matrix Machine is running in this terminal.");
    println!("Keep this terminal open; press Ctrl-C to take this computer offline.");
    println!("For a future background registration, add --background to the register command.");
    crate::machine_install::run_foreground(&report).await
}

fn print_register_report(report: &crate::machine_install::RegisterReport) {
    println!("Registration prepared for {}", report.origin);
    println!("Service id:      {}", report.service_id);
    match report.machine_id.as_deref() {
        Some(machine_id) => println!("Machine id:     {machine_id}"),
        None => println!("Machine id:     assigned when this computer enrolls"),
    }
    println!("Fingerprint:    {}", report.fingerprint);
    println!("Private key:    {}", report.private_key.display());
    println!("State:          {}", report.state_dir.display());
    println!("Keep the private key on this computer. Matrix Service stores only the public key.");
}

fn default_home_workspace() -> anyhow::Result<Vec<String>> {
    let home = std::env::var("HOME").context("HOME is not set")?;
    Ok(vec![format!("home={home}")])
}

fn read_enrollment_token(token_file: Option<&Path>) -> anyhow::Result<String> {
    if let Some(path) = token_file {
        let token = std::fs::read_to_string(path)
            .with_context(|| format!("reading enrollment token {}", path.display()))?;
        anyhow::ensure!(!token.trim().is_empty(), "enrollment token file is empty");
        return Ok(token);
    }
    anyhow::ensure!(
        io::stdin().is_terminal(),
        "pass --token-file; refusing to read a token from a non-TTY stdin"
    );
    let config = rpassword::ConfigBuilder::new()
        .password_feedback_mask('*')
        .build();
    let token = rpassword::prompt_password_with_config(
        "Paste the enrollment token from Matrix, then press Enter: ",
        config,
    )
    .context("reading enrollment token from the terminal")?;
    let token = token.trim().to_owned();
    anyhow::ensure!(!token.is_empty(), "enrollment token is required");
    eprintln!("Token received: {}", mask_secret(&token));
    Ok(token)
}

pub fn mask_secret(value: &str) -> String {
    let length = value.chars().count();
    let hidden = length.saturating_sub(4);
    format!(
        "{}{}",
        "*".repeat(hidden),
        value.chars().skip(hidden).collect::<String>()
    )
}

#[cfg(feature = "full")]
#[cfg(all(test, feature = "full"))]
#[test]
fn background_and_legacy_cli_modes_are_mutually_exclusive() {
    use clap::Parser as _;
    assert!(
        Cli::try_parse_from([
            "cowboy",
            "serve",
            "--telemetry-plugin-config",
            "/private/legacy.json",
            "--telemetry-managed-export-policy",
            "/private/managed.json",
        ])
        .is_err()
    );
    assert!(
        Cli::try_parse_from([
            "cowboy",
            "serve",
            "--telemetry-managed-export-policy",
            "/private/managed.json",
        ])
        .is_ok()
    );
}
