//! Arguments of the long-running `serve` and `serve-acp` commands. Plugin
//! activation, telemetry policy and the Controller hooks read them, so they
//! live below `cli`, which only parses and dispatches.

#![allow(clippy::struct_excessive_bools)]

use std::net::SocketAddr;
use std::path::PathBuf;

use clap::Args;

/// The variable that names the main Store, for every command that opens it.
#[must_use]
pub fn database_url_name() -> &'static str {
    crate::config::compat::env_name("MATRIX_DATABASE_URL", "COWBOY_DATABASE_URL")
}

#[cfg(feature = "full")]
#[derive(Args)]
pub struct ServeAcpArgs {
    /// Only expose sessions for this provider. Register one Zed External Agent
    /// entry per provider to preserve the provider identity and logo.
    #[arg(long, default_value = "codex")]
    pub provider: String,

    /// Place newly created sessions on this registered Machine. Existing
    /// sessions retain their original placement when loaded.
    #[arg(long, default_value = "local")]
    pub machine: String,

    /// Run the AI on this enrolled Machine while --machine owns the Project.
    /// Uses Matrix's native Remote execution interface; no local fallback.
    #[arg(long, requires = "workspace")]
    pub runtime_machine: Option<String>,

    /// Registered workspace ID for new sessions on a non-local Machine.
    /// Required for remote creation; ACP's cwd remains a local-client path.
    #[arg(long)]
    pub workspace: Option<String>,

    /// Base URL of the already-running Matrix daemon.
    #[arg(
        long,
        env = crate::config::compat::env_name("MATRIX_DAEMON_URL", "COWBOY_DAEMON_URL"),
        default_value = "http://127.0.0.1:3333"
    )]
    pub daemon_url: String,

    /// Legacy personal access token. New clients authorize automatically in
    /// the browser and do not need this option.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_USER_TOKEN", "COWBOY_USER_TOKEN"), hide = true)]
    pub token: Option<String>,

    /// Override the private device-credential directory.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_AUTH_STATE_DIR", "COWBOY_AUTH_STATE_DIR"))]
    pub auth_state_dir: Option<PathBuf>,

    /// Name shown when approving this computer and in Account → Devices.
    #[arg(long)]
    pub device_name: Option<String>,
}

#[cfg(feature = "full")]
#[derive(Args)]
pub struct ServeArgs {
    /// Opt into SessionHome admission with a local, pinned JSON configuration.
    #[arg(long, env = "MATRIX_HOME_ADMISSION_CONFIG")]
    pub home_admission_config: Option<PathBuf>,

    /// Private Controller mount for the local Blueprint mirror.
    #[arg(long, hide = true)]
    pub config_dir: Option<PathBuf>,
    /// Service-wired HTTPS receiver for ordered mirror delivery.
    #[arg(long, hide = true, requires = "config_dir")]
    pub config_remote: Option<String>,
    #[arg(long, hide = true, requires = "config_dir")]
    pub config_defaults_owner: Option<String>,
    #[arg(long, hide = true, requires = "config_dir")]
    pub config_reconcile: bool,
    /// Address to bind the HTTP/WebSocket server to.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_BIND", "COWBOY_BIND"), default_value = "127.0.0.1:3333")]
    pub bind: SocketAddr,

    /// Root directory agents are allowed to operate within.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_WORKSPACE_ROOT", "COWBOY_WORKSPACE_ROOT"), default_value = ".")]
    pub workspace_root: PathBuf,

    /// State/data directory (config + secrets; transcript log persists in
    /// `--database-url` or an existing SQLite database in this directory).
    #[arg(long, visible_alias = "state-dir", env = crate::config::compat::env_name("MATRIX_DATA_DIR", "COWBOY_DATA_DIR"), default_value_os_t = crate::config::compat::service_data_dir())]
    pub data_dir: PathBuf,

    /// Built SPA directory. Static assets are loaded at request time instead
    /// of being embedded in the Rust binary, so a frontend-only rollout does
    /// not restart the API or any agent session.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_WEB_ROOT", "COWBOY_WEB_ROOT"), default_value = "web/dist")]
    pub web_root: PathBuf,

    /// Product authentication is mandatory. The legacy false value is rejected.
    #[arg(
        long,
        env = crate::config::compat::env_name("MATRIX_PRODUCT_AUTH_ENABLED", "COWBOY_PRODUCT_AUTH_ENABLED"),
        default_value_t = true,
        action = clap::ArgAction::Set
    )]
    pub product_auth_enabled: bool,

    /// Protected Cardea profile. Defaults to legacy. Only an explicit protocol
    /// of "v4" in this host file selects Principal X and disables legacy flows.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_CARDEA_OIDC_CONFIG", "COWBOY_CARDEA_OIDC_CONFIG"))]
    pub cardea_oidc_config: Option<PathBuf>,

    /// Protected authentication-method configuration. Every referenced
    /// Authentication Provider must be an exact signed Catalog release.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_AUTH_CONFIG", "COWBOY_AUTH_CONFIG"))]
    pub auth_config: Option<PathBuf>,

    /// Unix socket of Matrix's isolated Zed protocol adapter. When omitted,
    /// code review remains available but language intelligence is reported as
    /// unavailable.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_ZED_ADAPTER_SOCKET", "COWBOY_ZED_ADAPTER_SOCKET"))]
    pub zed_adapter_socket: Option<PathBuf>,

    /// Controller-local saved-file content cache quota. Set to zero to disable.
    #[arg(
        long,
        env = crate::config::compat::env_name("MATRIX_CODE_CACHE_BYTES", "COWBOY_CODE_CACHE_BYTES"),
        default_value_t = 2 * 1024 * 1024 * 1024_u64
    )]
    pub code_cache_bytes: u64,

    /// Controller-owned signed desired-component manifest sent to every
    /// authenticated Machine. The browser can request reconciliation but
    /// cannot supply artifact URLs, hashes, or signatures. Re-read in place:
    /// `automatic` records converge continuously, and an invalid manifest
    /// keeps the last accepted set.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_MACHINE_COMPONENTS_MANIFEST", "COWBOY_MACHINE_COMPONENTS_MANIFEST"))]
    pub machine_components_manifest: Option<PathBuf>,

    /// Optional directory of externally published `.cowboy-plugin` artifacts.
    /// Each release is accepted only with a trusted publisher key and signed
    /// release envelope. The six first-party UI/package contracts are embedded,
    /// but become installable only when a signed runtime release is published.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_PLUGIN_CATALOG_DIR", "COWBOY_PLUGIN_CATALOG_DIR"))]
    pub plugin_catalog_dir: Option<PathBuf>,

    /// Private Controller host activation policy: `bootstrap` or `catalog_only`,
    /// with exact signed host release selections. Publication is independent.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_PLUGIN_HOST_CONFIG", "COWBOY_PLUGIN_HOST_CONFIG"))]
    pub plugin_host_config: Option<PathBuf>,

    /// Private opt-in core local-auth storage policy. Requires durable storage;
    /// adopting a legacy namespace is a stopped-Controller ownership handoff.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_CORE_SECURITY_CONFIG", "COWBOY_CORE_SECURITY_CONFIG"))]
    pub core_security_config: Option<PathBuf>,

    /// Verify host selections against the signed Catalog, print a JSON report,
    /// and exit without starting services or writing state. Uses the same
    /// authentication and database flags as an actual start; never connects to
    /// the database or executes migrations, Plugins, or login requests.
    /// Validates explicit telemetry writer/background policies against the
    /// existing Service identity; this is not binding or export readiness.
    #[arg(long)]
    pub check_plugin_hosts: bool,

    /// Inspect supported signed Catalog releases without creating Service state,
    /// connecting to storage, running a Plugin, or starting a listener. Does not
    /// validate host policy or login configuration; use `--check-plugin-hosts`
    /// for activation preflight.
    #[arg(long, conflicts_with = "check_plugin_hosts")]
    pub check_plugin_catalog: bool,

    /// Check read-only whether this Controller's startup admission would
    /// accept the durable session state, beside a serving Controller: no
    /// instance lock, migration, write or listener. Prints one JSON report
    /// and exits non-zero when startup would be refused.
    #[arg(long, conflicts_with_all = ["check_plugin_hosts", "check_plugin_catalog"])]
    pub check_startup_admission: bool,

    /// `SQLite` URL for durable Matrix state. When absent, reuse
    /// the selected data directory's matrix.sqlite3 or cowboy.sqlite3 if
    /// exactly one exists; otherwise a fresh directory has no persistence.
    #[arg(long, env = database_url_name())]
    pub database_url: Option<String>,

    /// Recognize the old option so an obsolete deployment cannot silently open a different file.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_POSTGRES_URL", "COWBOY_POSTGRES_URL"), hide = true)]
    pub postgres_url: Option<String>,

    /// Private rotating JSONL directory (default: instance-specific /tmp child).
    #[arg(long, env = crate::config::compat::env_name("MATRIX_TELEMETRY_DIR", "COWBOY_TELEMETRY_DIR"))]
    pub telemetry_dir: Option<PathBuf>,

    /// Local diagnostic destination. SQLite shares the host `OTel` query store;
    /// JSONL retains the legacy format. Network export is configured separately.
    #[arg(
        long,
        env = crate::config::compat::env_name("MATRIX_TELEMETRY_LOCAL_BACKEND", "COWBOY_TELEMETRY_LOCAL_BACKEND"),
        value_enum,
        default_value = "sqlite"
    )]
    pub telemetry_local_backend: crate::logs::LocalBackend,

    /// Maximum legacy JSONL segment age. SQLite retention uses logs configure.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_TELEMETRY_RETAIN_SECONDS", "COWBOY_TELEMETRY_RETAIN_SECONDS"), default_value_t = 7 * 86400)]
    pub telemetry_retain_seconds: u64,

    /// Maximum bytes per diagnostic segment; incident/accounting ledgers stay in DB.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_TELEMETRY_SEGMENT_BYTES", "COWBOY_TELEMETRY_SEGMENT_BYTES"), default_value_t = crate::telemetry_file::DEFAULT_SEGMENT_BYTES)]
    pub telemetry_segment_bytes: u64,

    /// Total retained diagnostic segments, including the current file.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_TELEMETRY_RETAINED_FILES", "COWBOY_TELEMETRY_RETAINED_FILES"), default_value_t = crate::telemetry_file::DEFAULT_RETAINED_FILES)]
    pub telemetry_retained_files: usize,

    /// Optional exact Machine/Plugin/release selection. No remote export by default.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_TELEMETRY_PLUGIN_CONFIG", "COWBOY_TELEMETRY_PLUGIN_CONFIG"))]
    pub telemetry_plugin_config: Option<PathBuf>,

    /// Explicit private managed OTLP startup policy; never inferred from history.
    #[arg(
        long,
        env = crate::config::compat::env_name("MATRIX_TELEMETRY_MANAGED_EXPORT_POLICY", "COWBOY_TELEMETRY_MANAGED_EXPORT_POLICY"),
        conflicts_with = "telemetry_plugin_config"
    )]
    pub telemetry_managed_export_policy: Option<PathBuf>,

    /// Private per-target binding/recovery admission; does not authorize exports.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_TELEMETRY_WRITER_POLICY", "COWBOY_TELEMETRY_WRITER_POLICY"))]
    pub telemetry_writer_policy: Option<PathBuf>,

    /// Private candidate admission for owned navigation. Protocol support alone
    /// does not enable acquisition; query/cleanup remain original-owner only.
    #[arg(
        long,
        env = crate::config::compat::env_name("MATRIX_CODE_NAVIGATION_ADMISSION", "COWBOY_CODE_NAVIGATION_ADMISSION"),
        value_enum,
        default_value = "closed"
    )]
    pub code_navigation_admission: CodeNavigationAdmission,

    /// Bootstrap preferred Agent Machine, used only until Cowboy's native
    /// project-placement policy is saved. Machine policy controls admission.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_EXECUTION_RUNTIME_MACHINE", "COWBOY_EXECUTION_RUNTIME_MACHINE"))]
    pub execution_runtime_machine: Option<String>,

    /// Immutable host placement policy. Enabling it requires verified resident evidence.
    #[arg(long, visible_alias = "placement-floor", value_name = "PATH")]
    pub placement_policy: Option<PathBuf>,

    /// Receipt of the deployment that a rollback release reads project
    /// environments. Without it they cannot be written.
    #[arg(
        long,
        env = "MATRIX_PROJECT_ENVIRONMENT_READER_FLOOR",
        value_name = "PATH"
    )]
    pub project_environment_reader_floor: Option<PathBuf>,

    /// Receipt of the deployment that every release it may activate reads the
    /// Home ledger. Without it the ledger is never put in use.
    #[arg(long, env = "MATRIX_LEDGER_READER_FLOOR", value_name = "PATH")]
    pub ledger_reader_floor: Option<PathBuf>,

    /// Where alarms are handed to a program of this host that sends them on. The host
    /// makes the directories `owed` and `stored` in it. Without it, alarms are only
    /// logged and listed.
    #[arg(long, env = "MATRIX_ALARM_DIRECTORY", value_name = "PATH")]
    pub alarm_directory: Option<PathBuf>,

    /// Vela collector on a loopback address that gets the Evals facts. The
    /// Evals reads get their numbers from its `--vela-data-dir`.
    #[arg(long, env = "MATRIX_EVALS_VELA_URL", value_name = "URL")]
    pub evals_vela_url: Option<String>,

    /// Vela collector on a loopback address that keeps the diagnostic records
    /// of the browser UI. Without it Matrix does not keep them.
    #[arg(
        long,
        env = "MATRIX_UI_LOGS_VELA_URL",
        value_name = "URL",
        requires = "vela_data_dir"
    )]
    pub ui_logs_vela_url: Option<String>,

    /// The `data_dir` of that Vela collector, which `vela sql` reads.
    #[arg(long, env = "MATRIX_VELA_DATA_DIR", value_name = "PATH")]
    pub vela_data_dir: Option<PathBuf>,

    /// The `vela` program that reads the data directory.
    #[arg(
        long,
        env = "MATRIX_VELA_BIN",
        value_name = "PATH",
        default_value = "vela"
    )]
    pub vela_bin: PathBuf,

    /// Restrict a Provider's sessions, login executor and usage commands to an
    /// enrolled Machine. Repeat provider=machine to permit multiple Machines.
    /// Omitted Providers retain their ordinary placement policy.
    #[arg(long = "provider-runtime-machine", value_name = "PROVIDER=MACHINE")]
    pub provider_runtime_machines: Vec<String>,

    /// Prefer runtime Machines for a Provider's automatic placement, in the
    /// declared order. `@execution` (the project Machine) and `@parent` (the
    /// parent session's runtime) make the list alone define the order;
    /// Provider `*` applies to every Provider without entries of its own.
    /// Preferences never widen host or project admission.
    #[arg(
        long = "provider-preferred-runtime-machine",
        env = crate::config::compat::env_name("MATRIX_PROVIDER_PREFERRED_RUNTIME_MACHINES", "COWBOY_PROVIDER_PREFERRED_RUNTIME_MACHINES"),
        value_name = "PROVIDER=MACHINE",
        value_delimiter = ','
    )]
    pub provider_preferred_runtime_machines: Vec<String>,

    /// Machines this Controller may execute Code reads for on its OWN
    /// filesystem. A Machine declares its connection mode in its authenticated
    /// hello, and that declaration is not evidence of where it runs: an
    /// enrolled remote Machine could otherwise name Controller-host paths and
    /// have them read back. The declaration is now a request; this list is the
    /// permission. Empty means no Machine may be colocated, so a local Machine
    /// must be named here explicitly. Naming a Machine never makes it
    /// colocated on its own — it must still declare local mode.
    #[arg(
        long = "colocated-machine",
        env = crate::config::compat::env_name("MATRIX_COLOCATED_MACHINES", "COWBOY_COLOCATED_MACHINES"),
        value_delimiter = ','
    )]
    pub colocated_machines: Vec<String>,

    /// Optional Bearer token file enabling the product-neutral External Intake
    /// HTTP surface (`/api/v1/intake/dispatch`). Disabled when omitted.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_INTAKE_TOKEN_FILE", "COWBOY_INTAKE_TOKEN_FILE"))]
    pub intake_token_file: Option<PathBuf>,

    /// Optional host Unix socket where External Intake writes turn-end verdict
    /// JSON lines (`{"verdict": ...}`).
    #[arg(long, env = crate::config::compat::env_name("MATRIX_INTAKE_VERDICT_SOCKET", "COWBOY_INTAKE_VERDICT_SOCKET"))]
    pub intake_verdict_socket: Option<PathBuf>,

    /// Provider used for External Intake sessions (defaults to `codex`).
    #[arg(long, env = crate::config::compat::env_name("MATRIX_INTAKE_PROVIDER", "COWBOY_INTAKE_PROVIDER"))]
    pub intake_provider: Option<String>,

    /// Target machine ID for External Intake sessions (defaults to `local`).
    #[arg(long, env = crate::config::compat::env_name("MATRIX_INTAKE_MACHINE", "COWBOY_INTAKE_MACHINE"))]
    pub intake_machine: Option<String>,

    /// Workspace directory for External Intake sessions (defaults to workspace root).
    #[arg(long, env = crate::config::compat::env_name("MATRIX_INTAKE_WORKSPACE", "COWBOY_INTAKE_WORKSPACE"))]
    pub intake_workspace: Option<PathBuf>,

    /// Optional public base URL used to compose `session_url` links on intake verdicts.
    #[arg(long, env = crate::config::compat::env_name("MATRIX_INTAKE_PUBLIC_URL", "COWBOY_INTAKE_PUBLIC_URL"))]
    pub intake_public_url: Option<String>,

    /// Explicit host-level opt-in permitting `trusted_unattended` Automations when
    /// the execution or runtime Machine shares an OS trust boundary with this
    /// Controller (for example, single-user Hawk deployments). Never exposed via
    /// TOML, MCP, or UI; triggers a permanent UI disclosure when enabled.
    #[arg(
        long,
        env = crate::config::compat::env_name("MATRIX_ALLOW_COLOCATED_TRUSTED_UNATTENDED", "COWBOY_ALLOW_COLOCATED_TRUSTED_UNATTENDED"),
        default_value_t = false
    )]
    pub allow_colocated_trusted_unattended: bool,
}

/// Explicit private rollout policy, independent of Machine protocol support.
#[cfg(feature = "full")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum CodeNavigationAdmission {
    #[default]
    Closed,
    Candidate,
}

impl ServeArgs {
    /// The one reader of the store of Vela, if there is a store.
    #[must_use]
    pub fn vela_reader(&self) -> Option<crate::vela::sql::Reader> {
        let store = self.vela_data_dir.clone()?;
        Some(crate::vela::sql::Reader::new(self.vela_bin.clone(), store))
    }

    pub fn runtime_restrictions(
        &self,
    ) -> anyhow::Result<crate::project_placement::RuntimeRestrictions> {
        crate::project_placement::RuntimeRestrictions::from_host(
            &self.provider_runtime_machines,
            self.placement_policy.as_deref(),
        )
    }

    #[must_use]
    pub fn database_url(&self) -> Option<&str> {
        self.database_url
            .as_deref()
            .or(self.postgres_url.as_deref())
    }

    /// Resolve the inferred database once, before startup or admission checks
    /// use the URL. An explicit URL takes precedence over data directory discovery.
    pub fn resolve_existing_database(&mut self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.postgres_url.is_none(),
            "the legacy database option is unsupported, use --database-url with SQLite"
        );
        if self.database_url().is_none() {
            self.database_url = crate::config::compat::existing_sqlite_url(&self.data_dir)?;
        }
        Ok(())
    }

    /// Hermetic argument fixture without inherited deployment configuration.
    #[cfg(any(test, feature = "test-support"))]
    pub fn test_plugin_check(data_dir: &std::path::Path) -> Self {
        use clap::Parser as _;
        #[derive(clap::Parser)]
        struct ServeOnly {
            #[command(flatten)]
            args: ServeArgs,
        }
        let mut args = ServeOnly::try_parse_from(["cowboy", "--check-plugin-hosts"])
            .unwrap()
            .args;
        data_dir.clone_into(&mut args.data_dir);
        args.plugin_catalog_dir = None;
        args.plugin_host_config = None;
        args.core_security_config = None;
        args.home_admission_config = None;
        args.ledger_reader_floor = None;
        args.alarm_directory = None;
        args.evals_vela_url = None;
        args.ui_logs_vela_url = None;
        args.vela_data_dir = None;
        args.auth_config = None;
        args.cardea_oidc_config = None;
        args.database_url = None;
        args.postgres_url = None;
        args.telemetry_writer_policy = None;
        args.telemetry_managed_export_policy = None;
        args.telemetry_plugin_config = None;
        args.provider_preferred_runtime_machines.clear();
        args.product_auth_enabled = false;
        args.allow_colocated_trusted_unattended = false;
        args
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::{CommandFactory, Parser};

    #[derive(Parser)]
    struct ServeOnly {
        #[command(flatten)]
        args: ServeArgs,
    }

    #[derive(Parser)]
    struct ServeAcpOnly {
        #[command(flatten)]
        args: ServeAcpArgs,
    }

    #[test]
    fn matrix_and_cowboy_serve_env_child() {
        let Ok(mode) = std::env::var("COWBOY_TEST_DUAL_ENV") else {
            return;
        };
        let parsed = ServeOnly::try_parse_from(["cowboy"]);
        if mode == "invalid" {
            assert!(parsed.is_err());
            return;
        }
        let args = parsed.unwrap().args;
        let (address, root, database, oidc, auth) = match mode.as_str() {
            "legacy" => (
                "127.0.0.1:4444",
                "/legacy-data",
                Some("sqlite:///legacy.sqlite3"),
                Some("/legacy-oidc"),
                Some("/legacy-auth"),
            ),
            "matrix" | "both" => (
                "127.0.0.1:5555",
                "/matrix-data",
                Some("sqlite:///matrix.sqlite3"),
                Some("/matrix-oidc"),
                Some("/matrix-auth"),
            ),
            "memory-only" => ("127.0.0.1:3333", "", None, None, None),
            _ => panic!("unexpected mode"),
        };
        assert_eq!(args.bind.to_string(), address);
        assert_eq!(
            args.data_dir,
            if mode == "memory-only" {
                crate::config::compat::service_data_dir()
            } else {
                PathBuf::from(root)
            }
        );
        assert_eq!(args.database_url(), database);
        assert_eq!(args.cardea_oidc_config, oidc.map(PathBuf::from));
        assert_eq!(args.auth_config, auth.map(PathBuf::from));
        assert_eq!(
            args.home_admission_config,
            matches!(mode.as_str(), "matrix" | "both").then(|| PathBuf::from("/matrix-home"))
        );
        let explicit =
            ServeOnly::try_parse_from(["matrix", "--home-admission-config", "/home.json"])
                .unwrap()
                .args;
        assert_eq!(explicit.home_admission_config, Some("/home.json".into()));
        let acp = ServeAcpOnly::try_parse_from(["cowboy"]).unwrap().args;
        let (url, auth_state) = match mode.as_str() {
            "legacy" => ("https://cowboy.example", Some("/legacy-credentials")),
            "matrix" | "both" => ("https://matrix.example", Some("/matrix-credentials")),
            _ => ("http://127.0.0.1:3333", None),
        };
        assert_eq!(acp.daemon_url, url);
        assert_eq!(acp.auth_state_dir, auth_state.map(PathBuf::from));
        let explicit = ServeOnly::try_parse_from([
            "cowboy",
            "--data-dir",
            "/explicit",
            "--bind",
            "127.0.0.1:7777",
            "--database-url",
            "sqlite::memory:",
        ])
        .unwrap()
        .args;
        assert_eq!(explicit.data_dir, PathBuf::from("/explicit"));
        assert_eq!(explicit.bind.to_string(), "127.0.0.1:7777");
        assert_eq!(explicit.database_url(), Some("sqlite::memory:"));
        assert_eq!(std::env::var("ZION_CONFIG").as_deref(), Ok("zion-memory"));
    }

    #[test]
    fn matrix_control_env_precedes_cowboy_without_consuming_memory_env() {
        for mode in ["legacy", "matrix", "both", "invalid", "memory-only"] {
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    "serve_args::tests::matrix_and_cowboy_serve_env_child",
                    "--nocapture",
                ])
                .env_clear()
                .env("COWBOY_TEST_DUAL_ENV", mode)
                .env("ZION_CONFIG", "zion-memory");
            if matches!(mode, "legacy" | "both" | "invalid") {
                command.envs([
                    ("COWBOY_BIND", "127.0.0.1:4444"),
                    ("COWBOY_DATA_DIR", "/legacy-data"),
                    ("COWBOY_DATABASE_URL", "sqlite:///legacy.sqlite3"),
                    ("COWBOY_CARDEA_OIDC_CONFIG", "/legacy-oidc"),
                    ("COWBOY_AUTH_CONFIG", "/legacy-auth"),
                    ("COWBOY_DAEMON_URL", "https://cowboy.example"),
                    ("COWBOY_AUTH_STATE_DIR", "/legacy-credentials"),
                ]);
            }
            if matches!(mode, "matrix" | "both" | "invalid") {
                command.envs([
                    ("MATRIX_BIND", "127.0.0.1:5555"),
                    ("MATRIX_DATA_DIR", "/matrix-data"),
                    ("MATRIX_DATABASE_URL", "sqlite:///matrix.sqlite3"),
                    ("MATRIX_CARDEA_OIDC_CONFIG", "/matrix-oidc"),
                    ("MATRIX_AUTH_CONFIG", "/matrix-auth"),
                    ("MATRIX_HOME_ADMISSION_CONFIG", "/matrix-home"),
                    ("MATRIX_DAEMON_URL", "https://matrix.example"),
                    ("MATRIX_AUTH_STATE_DIR", "/matrix-credentials"),
                ]);
            }
            if mode == "invalid" {
                command.env("MATRIX_BIND", "");
            }
            let result = command.output().unwrap();
            assert!(
                result.status.success(),
                "{mode}: {} {}",
                String::from_utf8_lossy(&result.stdout),
                String::from_utf8_lossy(&result.stderr)
            );
        }
    }

    #[test]
    fn existing_sqlite_name_resolves_in_either_explicit_root_without_switching() {
        use std::str::FromStr as _;
        let root = tempfile::tempdir().unwrap();
        // SQLx interprets '?' in its URL as an option separator.
        let data = root.path().join("state?100%");
        std::fs::create_dir(&data).unwrap();
        let mut args = ServeArgs::test_plugin_check(&data);
        args.resolve_existing_database().unwrap();
        assert_eq!(args.database_url(), None);
        for name in ["matrix.sqlite3", "cowboy.sqlite3"] {
            let db = data.join(name);
            std::fs::write(&db, b"fixture").unwrap();
            for flag in ["--data-dir", "--state-dir"] {
                let mut parsed = ServeOnly::try_parse_from([
                    std::ffi::OsStr::new("cowboy"),
                    std::ffi::OsStr::new(flag),
                    data.as_os_str(),
                ])
                .unwrap()
                .args;
                parsed.database_url = None;
                parsed.postgres_url = None;
                parsed.resolve_existing_database().unwrap();
                let options =
                    sqlx::sqlite::SqliteConnectOptions::from_str(parsed.database_url().unwrap())
                        .unwrap();
                assert_eq!(options.get_filename(), db.as_path());
            }
            std::fs::remove_file(db).unwrap();
        }
        for name in ["matrix.sqlite3", "cowboy.sqlite3"] {
            std::fs::write(data.join(name), b"fixture").unwrap();
        }
        assert!(args.resolve_existing_database().is_err());
        args.database_url = Some("sqlite::memory:".into());
        args.resolve_existing_database().unwrap();
        assert_eq!(args.database_url(), Some("sqlite::memory:"));
        args.database_url = None;
        args.postgres_url = Some("postgresql:///explicit".into());
        assert!(args.resolve_existing_database().is_err());
    }

    #[test]
    fn placement_policy_is_host_only_and_missing_file_refuses_startup() {
        for flag in ["--placement-policy", "--placement-floor"] {
            let args = ServeOnly::try_parse_from(["cowboy", flag, "/missing/placement.toml"])
                .unwrap()
                .args;
            assert!(args.runtime_restrictions().is_err());
        }
        assert!(
            ServeOnly::try_parse_from(["cowboy"])
                .unwrap()
                .args
                .runtime_restrictions()
                .is_ok()
        );
        assert!(
            ServeOnly::command()
                .get_arguments()
                .find(|arg| arg.get_long() == Some("placement-policy"))
                .unwrap()
                .get_env()
                .is_none()
        );
    }

    #[test]
    fn provider_preferred_runtime_machine_flag_preserves_repeat_and_delimiter_order() {
        let args = ServeOnly::try_parse_from([
            "cowboy",
            "--provider-preferred-runtime-machine",
            "codex=ovh,antigravity=hawk",
            "--provider-preferred-runtime-machine",
            "codex=hawk",
        ])
        .unwrap()
        .args;
        assert_eq!(
            args.provider_preferred_runtime_machines,
            ["codex=ovh", "antigravity=hawk", "codex=hawk"]
        );
        let command = ServeOnly::command();
        let argument = command
            .get_arguments()
            .find(|argument| argument.get_long() == Some("provider-preferred-runtime-machine"))
            .unwrap();
        assert_eq!(
            argument.get_env(),
            Some(std::ffi::OsStr::new(crate::config::compat::env_name(
                "MATRIX_PROVIDER_PREFERRED_RUNTIME_MACHINES",
                "COWBOY_PROVIDER_PREFERRED_RUNTIME_MACHINES"
            )))
        );
        assert_eq!(argument.get_value_delimiter(), Some(','));
    }
}
