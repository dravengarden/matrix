use std::path::{Path, PathBuf};

use anyhow::Context as _;
use clap::Parser;
use cowboy::{native_mcp_launch, worker::WorkerArgs};

#[derive(Debug, Parser)]
#[command(name = "cowboy-acp-worker", version)]
struct Args {
    #[arg(long, hide = true)]
    launch_gate: bool,
    #[arg(long)]
    socket: PathBuf,
    #[arg(long)]
    session_id: String,
    #[arg(long)]
    provider: String,
    #[arg(long, value_parser=parse_backend_id)]
    backend_id: Option<String>,
    #[arg(long, default_value = "")]
    provider_version: String,
    #[arg(long, default_value = "")]
    provider_generation_digest: String,
    #[arg(long)]
    provider_auth_generation: Option<u64>,
    #[arg(long)]
    provider_credential_auth_generation: Option<u64>,
    #[arg(long, default_value = "default")]
    provider_account_id: cowboy::provider_account::ProviderAccountId,
    #[arg(long)]
    cwd: PathBuf,
    #[arg(long, conflicts_with = "fork_from")]
    resume: Option<String>,
    /// Native session to fork with ACP `session/fork` for the first thread.
    #[arg(long)]
    fork_from: Option<String>,
    /// Fork through this turn-final assistant message only.
    #[arg(long, requires = "fork_from")]
    fork_message_id: Option<String>,
    #[arg(long, default_value_t = false)]
    system: bool,
    #[arg(long)]
    generation: String,
    #[arg(long)]
    worker_epoch: Option<String>,
    #[arg(long, env = "COWBOY_FALLBACK_FOR")]
    fallback_for: Option<String>,
    #[arg(long)]
    execution_binding: Option<String>,
    #[arg(long)]
    mcp_plan: Option<String>,
    #[arg(long)]
    subagent_policy: Option<String>,
    #[arg(long)]
    swarm_policy: Option<String>,
    #[arg(long)]
    workflow_agent_policy: Option<String>,
    #[arg(long)]
    delegation_launch: Option<String>,
    /// Optional startup optimization, not a required launch policy.
    #[arg(long)]
    initial_config_preferences: Option<String>,
}

/// Ask this exact worker build whether it can read a Provider package. The
/// Machine runs it before activating a release, so a package only a newer
/// worker understands is refused at install instead of crashing sessions.
const CHECK_PROVIDER_PACKAGE: &str = "--check-provider-package";
const CHECK_CAPABILITY: &str = "--check-capability";
const MANAGED_RESUME_CAPABILITY: &str = "managed-resume-v1";

fn parse_backend_id(value: &str) -> Result<String, String> {
    cowboy_provider_sdk::backend::backend_parts(value)
        .map(|_| value.to_owned())
        .ok_or_else(|| "invalid Backend selector".to_owned())
}

fn check_provider_package(path: &Path) -> anyhow::Result<()> {
    let bytes = std::fs::read(path)
        .with_context(|| format!("reading Provider package {}", path.display()))?;
    cowboy_provider_sdk::ProviderPackage::from_historical_bytes(&bytes)?;
    Ok(())
}

fn check_capability(name: &std::ffi::OsStr) -> anyhow::Result<()> {
    anyhow::ensure!(
        name == std::ffi::OsStr::new(MANAGED_RESUME_CAPABILITY)
            || name == std::ffi::OsStr::new("backend-launch-v1")
            || name == std::ffi::OsStr::new(native_mcp_launch::WORKER_CAPABILITY),
        "unsupported worker capability"
    );
    Ok(())
}

fn parse_initial_config_preferences(
    raw: &str,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    use cowboy::runtime_wire::{
        MAX_INITIAL_CONFIG_PREFERENCES_BYTES, initial_config_preferences_json,
    };
    if raw.len() > MAX_INITIAL_CONFIG_PREFERENCES_BYTES {
        return None;
    }
    let preferences = serde_json::from_str(raw).ok()?;
    initial_config_preferences_json(&preferences)?;
    Some(preferences)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut arguments = std::env::args_os().skip(1);
    let first = arguments.next();
    if first.as_deref() == Some(std::ffi::OsStr::new(CHECK_PROVIDER_PACKAGE)) {
        let path = arguments
            .next()
            .context("a Provider package path is required")?;
        return check_provider_package(Path::new(&path));
    }
    if first.as_deref() == Some(std::ffi::OsStr::new(CHECK_CAPABILITY)) {
        let capability = arguments.next().context("a capability name is required")?;
        return check_capability(&capability);
    }
    let args = Args::parse();
    if args.launch_gate {
        anyhow::ensure!(
            !args.provider_account_id.is_default(),
            "launch gate requires a named account"
        );
        cowboy::worker::startup_gate::wait(
            &mut std::io::stdin().lock(),
            &std::env::var(cowboy::worker::startup_gate::LAUNCH_ENV)?,
        )?;
    }
    let launch_scope = if let Some(selector) = &args.backend_id {
        let trust = reservation_pipe()?;
        let scope = cowboy::worker::startup_gate::read_scope(std::io::stdin().lock(), trust)?;
        anyhow::ensure!(scope.backend_id == *selector, "worker selector mismatch");
        if args.launch_gate {
            anyhow::ensure!(
                scope.launch.to_string()
                    == std::env::var(cowboy::worker::startup_gate::LAUNCH_ENV)?,
                "worker launch token mismatch"
            );
        }
        Some(scope)
    } else {
        None
    };
    let mut context = cowboy::logs::Context::new("cowboy-worker");
    context.session = args.session_id.clone();
    context.generation = args.generation.clone();
    context.machine = std::env::var("COWBOY_LOGS_MACHINE_ID").unwrap_or_default();
    let root = args.socket.parent().unwrap_or(std::path::Path::new("."));
    let logs = cowboy::logs::init(cowboy::logs::directory(root), context)?.track_outcome();
    let subagent_policy = args
        .subagent_policy
        .map(
            |value| -> anyhow::Result<cowboy::runtime_wire::SubagentLaunchPolicy> {
                let policy: cowboy::runtime_wire::SubagentLaunchPolicy =
                    serde_json::from_str(&value)?;
                policy.validate().map_err(anyhow::Error::msg)?;
                Ok(policy)
            },
        )
        .transpose()?;
    let swarm_policy = args
        .swarm_policy
        .map(
            |value| -> anyhow::Result<cowboy::runtime_wire::SwarmLaunchPolicy> {
                let policy: cowboy::runtime_wire::SwarmLaunchPolicy = serde_json::from_str(&value)?;
                policy.validate().map_err(anyhow::Error::msg)?;
                Ok(policy)
            },
        )
        .transpose()?;
    let workflow_agent_policy = args
        .workflow_agent_policy
        .map(
            |value| -> anyhow::Result<cowboy::runtime_wire::WorkflowAgentLaunchPolicy> {
                let policy: cowboy::runtime_wire::WorkflowAgentLaunchPolicy =
                    serde_json::from_str(&value)?;
                policy.validate().map_err(anyhow::Error::msg)?;
                Ok(policy)
            },
        )
        .transpose()?;
    let active_policies = usize::from(subagent_policy.is_some())
        + usize::from(swarm_policy.is_some())
        + usize::from(workflow_agent_policy.is_some());
    anyhow::ensure!(
        active_policies <= 1,
        "worker cannot carry more than one of --subagent-policy, --swarm-policy, and --workflow-agent-policy"
    );
    logs.finish(
        cowboy::worker::run_until_terminated(WorkerArgs {
            launch_scope,
            mcp_plan: args
                .mcp_plan
                .map(|value| serde_json::from_str(&value))
                .transpose()?,
            subagent_policy,
            swarm_policy,
            workflow_agent_policy,
            delegation_launch: args
                .delegation_launch
                .map(|value| serde_json::from_str(&value))
                .transpose()?,
            initial_config_preferences: args
                .initial_config_preferences
                .as_deref()
                .and_then(parse_initial_config_preferences),
            socket: args.socket,
            session_id: args.session_id,
            provider: args.provider,
            provider_version: args.provider_version,
            provider_generation_digest: args.provider_generation_digest,
            provider_account_id: args.provider_account_id.clone(),
            provider_auth_generation: args.provider_auth_generation,
            provider_credential_auth_generation: args.provider_credential_auth_generation,
            cwd: args.cwd,
            resume: args.resume,
            native_fork: args
                .fork_from
                .map(|agent_session_id| cowboy::runtime_wire::NativeFork {
                    agent_session_id,
                    message_id: args.fork_message_id,
                }),
            system: args.system,
            generation: args.generation,
            worker_epoch: args.worker_epoch,
            fallback_for: args.fallback_for,
            execution_binding: args
                .execution_binding
                .map(|value| serde_json::from_str(&value))
                .transpose()?,
        })
        .await,
    )
}

/// The trusted launcher reserves fd 3 exclusively for a read-only pipe.
/// Tokio event descriptors and files must never be adopted as reservation data.
#[allow(
    unsafe_code,
    reason = "the launcher transfers its single-use reservation pipe to this process"
)]
fn reservation_pipe() -> anyhow::Result<std::fs::File> {
    use std::os::unix::{fs::FileTypeExt as _, io::FromRawFd as _};
    anyhow::ensure!(
        std::fs::metadata("/proc/self/fd/3")?.file_type().is_fifo(),
        "missing reservation pipe"
    );
    // SAFETY: the launcher transfers the pipe on fd 3 to the explicit worker.
    // This runs once before any Provider can access the inherited descriptor.
    let file = unsafe { std::fs::File::from_raw_fd(3) };
    let mode = rustix::fs::fcntl_getfl(&file)?;
    anyhow::ensure!(
        (mode & rustix::fs::OFlags::ACCMODE) == rustix::fs::OFlags::RDONLY,
        "reservation is not read-only"
    );
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_config_preferences_cli_is_optional_and_bounded() {
        let base = [
            "cowboy-acp-worker",
            "--socket",
            "/tmp/broker",
            "--session-id",
            "test",
            "--provider",
            "codex",
            "--cwd",
            "/tmp",
            "--generation",
            "fixture",
        ];
        let ordinary = Args::try_parse_from(base).unwrap();
        assert!(ordinary.initial_config_preferences.is_none());
        assert!(ordinary.backend_id.is_none());
        for invalid in ["", "codex", "codex../other", "Codex.openai"] {
            assert!(
                Args::try_parse_from(base.into_iter().chain(["--backend-id", invalid])).is_err()
            );
        }
        let explicit =
            Args::try_parse_from(base.into_iter().chain(["--backend-id", "codex.openai"])).unwrap();
        assert_eq!(explicit.backend_id.as_deref(), Some("codex.openai"));
        let raw = r#"{"model":"fixture","enabled":true}"#;
        let parsed = Args::try_parse_from(
            base.into_iter()
                .chain(["--initial-config-preferences", raw]),
        )
        .unwrap();
        let preferences =
            parse_initial_config_preferences(parsed.initial_config_preferences.as_deref().unwrap())
                .unwrap();
        assert_eq!(
            serde_json::to_value(preferences).unwrap(),
            serde_json::from_str::<serde_json::Value>(raw).unwrap()
        );
        for malformed in ["{}", "[]", "{", r#"{"mode":42}"#, r#"{"":true}"#] {
            assert!(
                parse_initial_config_preferences(malformed).is_none(),
                "{malformed}"
            );
        }
        let oversized = serde_json::json!({
            "model":"x".repeat(cowboy::runtime_wire::MAX_INITIAL_CONFIG_PREFERENCES_BYTES)
        });
        assert!(parse_initial_config_preferences(&oversized.to_string()).is_none());
        let too_many: serde_json::Map<String, serde_json::Value> = (0
            ..=cowboy::runtime_wire::MAX_INITIAL_CONFIG_PREFERENCES)
            .map(|i| (format!("option-{i}"), serde_json::json!(true)))
            .collect();
        assert!(
            parse_initial_config_preferences(&serde_json::to_string(&too_many).unwrap()).is_none()
        );
    }

    #[test]
    fn delegation_launch_cli_argument_is_typed_and_optional() {
        let base = [
            "cowboy-acp-worker",
            "--socket",
            "/tmp/broker",
            "--session-id",
            "test",
            "--provider",
            "codex",
            "--cwd",
            "/tmp",
            "--generation",
            "fixture",
        ];
        let ordinary = Args::try_parse_from(base).unwrap();
        assert!(ordinary.delegation_launch.is_none());
        let raw =
            r#"{"profile":"executor_v1","codex":{"memory_recall":true,"web_search":"cached"}}"#;
        let delegated =
            Args::try_parse_from(base.into_iter().chain(["--delegation-launch", raw])).unwrap();
        let launch: cowboy::runtime_wire::DelegationLaunchSpec =
            serde_json::from_str(delegated.delegation_launch.as_deref().unwrap()).unwrap();
        assert_eq!(
            serde_json::to_value(launch).unwrap(),
            serde_json::from_str::<serde_json::Value>(raw).unwrap()
        );
    }
}
