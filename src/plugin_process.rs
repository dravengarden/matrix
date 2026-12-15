//! Bounded execution for signed Plugin host commands.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

#[cfg(unix)]
use std::os::unix::process::CommandExt as _;

use anyhow::{Context as _, ensure};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWriteExt as _};
use tokio::process::Command;

pub const MAX_PLUGIN_COMMAND_INPUT_BYTES: usize = 1024 * 1024;
const MAX_PLUGIN_COMMAND_STDOUT_BYTES: usize = 1024 * 1024;
const MAX_PLUGIN_COMMAND_STDERR_BYTES: usize = 64 * 1024;
pub const PLUGIN_COMMAND_TIMEOUT: Duration = Duration::from_secs(12);
static PLUGIN_COMMAND_SEQUENCE: AtomicU64 = AtomicU64::new(1);

/// Own a freshly spawned process group across success, failure and future
/// cancellation. The leader must be spawned with `process_group(0)`.
pub struct PluginProcessGroup {
    process_id: u32,
    cgroup: Option<PathBuf>,
}

impl PluginProcessGroup {
    pub fn new(process_id: u32) -> Self {
        let owner = format!(
            "plugin-{}-{}",
            std::process::id(),
            PLUGIN_COMMAND_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        );
        let cgroup = crate::cgroup::create(&owner);
        if let Some(directory) = &cgroup {
            crate::cgroup::add_pid(directory, process_id);
        }
        Self { process_id, cgroup }
    }
}

impl Drop for PluginProcessGroup {
    fn drop(&mut self) {
        if let Some(directory) = &self.cgroup {
            crate::cgroup::kill_and_remove(directory);
        }
        #[cfg(unix)]
        if let Some(group) = owned_group_id(self.process_id) {
            // Cleanup is a core mechanism, not an ambient executable lookup.
            // In particular an empty or attacker-controlled PATH must neither
            // strand descendants nor execute a replacement `kill` program.
            if let Err(error) =
                rustix::process::kill_process_group(group, rustix::process::Signal::KILL)
                && error != rustix::io::Errno::SRCH
            {
                tracing::warn!(%error, group = self.process_id, "Plugin process-group cleanup failed");
            }
        }
    }
}

#[cfg(unix)]
pub fn owned_group_id(raw: u32) -> Option<rustix::process::Pid> {
    // kill(-1, ...) means ALL permitted processes, not process group 1.
    // Zero would select our own group. Neither is ever an owned child group.
    (raw > 1)
        .then(|| i32::try_from(raw).ok())
        .flatten()
        .and_then(rustix::process::Pid::from_raw)
}

#[cfg(all(test, target_os = "linux"))]
mod process_group_tests;
#[cfg(feature = "machine-host")]
mod settled;
#[cfg(feature = "machine-host")]
pub use settled::{GroupPin, run_plugin_command_settled};

#[derive(Debug)]
pub struct PluginCommandOutput {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

#[derive(Debug)]
pub struct PluginCommandFailure {
    pub started: bool,
    pub timed_out: bool,
    pub error: anyhow::Error,
}

#[cfg(feature = "full")]
pub async fn run_plugin_command(
    program: &str,
    args: &[String],
    input: &[u8],
) -> Result<PluginCommandOutput, PluginCommandFailure> {
    run_plugin_command_with_timeout(program, args, input, PLUGIN_COMMAND_TIMEOUT).await
}

/// Run a signed Plugin command with a closed, caller-supplied environment.
/// No ambient Machine or Controller variable is inherited.
#[cfg(feature = "machine-host")]
pub async fn run_plugin_command_with_environment(
    program: &str,
    args: &[String],
    input: &[u8],
    environment: &BTreeMap<String, String>,
) -> Result<PluginCommandOutput, PluginCommandFailure> {
    run_plugin_command_with_timeout_and_environment(
        program,
        args,
        input,
        PLUGIN_COMMAND_TIMEOUT,
        Some(environment),
    )
    .await
}

/// Opt-in pre-exec containment supplied by the Machine's durable account
/// admission owner. The owner must persist the identity and fence dispatch
/// before spawning; this runner never falls back to the legacy process group.
pub trait ContainedPluginSpawn: Sync {
    fn spawn_contained(
        &self,
        command: &mut Command,
    ) -> Result<tokio::process::Child, anyhow::Error>;
}

#[cfg(feature = "machine-host")]
pub async fn run_plugin_command_with_containment_on_started(
    program: &str,
    args: &[String],
    input: &[u8],
    environment: &BTreeMap<String, String>,
    containment: Option<&dyn ContainedPluginSpawn>,
    on_started: impl FnOnce(),
) -> Result<PluginCommandOutput, PluginCommandFailure> {
    run_plugin_command_with_containment_timeout_on_started(
        program,
        args,
        input,
        PLUGIN_COMMAND_TIMEOUT,
        environment,
        containment,
        |_| on_started(),
    )
    .await
}

/// As [`run_plugin_command_with_containment_on_started`] with an
/// operation-scoped command timeout (a translation turn's 90 s).
/// `on_started` receives the spawned leader's process ID, which is also its
/// process-group ID, so an owner can confirm the group is gone.
#[cfg(feature = "machine-host")]
pub async fn run_plugin_command_with_containment_timeout_on_started(
    program: &str,
    args: &[String],
    input: &[u8],
    timeout: Duration,
    environment: &BTreeMap<String, String>,
    containment: Option<&dyn ContainedPluginSpawn>,
    on_started: impl FnOnce(Option<u32>),
) -> Result<PluginCommandOutput, PluginCommandFailure> {
    run_plugin_command_admitted(
        program,
        args,
        input,
        timeout,
        Some(environment),
        SpawnPolicy {
            containment,
            expires_at_ms: None,
        },
        on_started,
    )
    .await
}

/// Release admission authority only after spawn succeeded. Nothing awaits
/// between command setup, spawn and this callback; failed spawns never admit.
#[cfg(feature = "machine-host")]
pub async fn run_plugin_command_with_environment_on_started(
    program: &str,
    args: &[String],
    input: &[u8],
    environment: &BTreeMap<String, String>,
    on_started: impl FnOnce(),
) -> Result<PluginCommandOutput, PluginCommandFailure> {
    run_plugin_command_admitted(
        program,
        args,
        input,
        PLUGIN_COMMAND_TIMEOUT,
        Some(environment),
        SpawnPolicy::default(),
        |_| on_started(),
    )
    .await
}

#[cfg(any(feature = "full", test))]
async fn run_plugin_command_with_timeout(
    program: &str,
    args: &[String],
    input: &[u8],
    timeout: Duration,
) -> Result<PluginCommandOutput, PluginCommandFailure> {
    run_plugin_command_with_timeout_and_environment(program, args, input, timeout, None).await
}

async fn run_plugin_command_with_timeout_and_environment(
    program: &str,
    args: &[String],
    input: &[u8],
    timeout: Duration,
    environment: Option<&BTreeMap<String, String>>,
) -> Result<PluginCommandOutput, PluginCommandFailure> {
    run_plugin_command_admitted(
        program,
        args,
        input,
        timeout,
        environment,
        SpawnPolicy::default(),
        |_| {},
    )
    .await
}

#[derive(Default)]
struct SpawnPolicy<'a> {
    containment: Option<&'a dyn ContainedPluginSpawn>,
    expires_at_ms: Option<i64>,
}

/// Only the resident helper can emit this pair. Never forward the reserved
/// exit status from a collector, even if its stdout imitates the refusal.
#[cfg(feature = "machine-host")]
pub mod floor_reply {
    use super::{PluginCommandFailure, PluginCommandOutput};
    use std::os::unix::process::ExitStatusExt as _;
    use std::process::ExitStatus;

    const REFUSED: i32 = 79;
    const EXPIRED: &[u8] = br#"{"started":false,"detail":"native_reset_expired"}"#;

    pub fn encode(
        result: Result<PluginCommandOutput, PluginCommandFailure>,
    ) -> anyhow::Result<PluginCommandOutput> {
        match result {
            Err(failure)
                if !failure.started && failure.error.to_string() == "native_reset_expired" =>
            {
                Ok(PluginCommandOutput {
                    status: ExitStatus::from_raw(REFUSED << 8),
                    stdout: EXPIRED.to_vec(),
                    stderr: Vec::new(),
                })
            }
            Err(failure) => Err(failure.error),
            Ok(mut output) => {
                if output.status.code() == Some(REFUSED) {
                    output.status = ExitStatus::from_raw(1 << 8);
                }
                Ok(output)
            }
        }
    }

    pub fn decode(
        output: PluginCommandOutput,
    ) -> Result<PluginCommandOutput, PluginCommandFailure> {
        if output.status.code() == Some(REFUSED) && output.stdout == EXPIRED {
            return Err(PluginCommandFailure {
                started: false,
                timed_out: false,
                error: anyhow::anyhow!("native_reset_expired"),
            });
        }
        Ok(output)
    }
}

/// Recheck the Controller's absolute deadline inside the restricted unit,
/// after systemd startup, stdin transfer and command setup.
#[cfg(feature = "machine-host")]
pub async fn run_floor_collector(
    program: &str,
    args: &[String],
    input: &[u8],
    environment: &BTreeMap<String, String>,
    expires_at_ms: Option<i64>,
) -> Result<PluginCommandOutput, PluginCommandFailure> {
    run_plugin_command_admitted(
        program,
        args,
        input,
        PLUGIN_COMMAND_TIMEOUT,
        Some(environment),
        SpawnPolicy {
            containment: None,
            expires_at_ms,
        },
        |_| {},
    )
    .await
}

async fn run_plugin_command_admitted(
    program: &str,
    args: &[String],
    input: &[u8],
    timeout: Duration,
    environment: Option<&BTreeMap<String, String>>,
    spawn: SpawnPolicy<'_>,
    on_started: impl FnOnce(Option<u32>),
) -> Result<PluginCommandOutput, PluginCommandFailure> {
    if input.len() > MAX_PLUGIN_COMMAND_INPUT_BYTES {
        return Err(PluginCommandFailure {
            started: false,
            timed_out: false,
            error: anyhow::anyhow!("plugin command request is too large"),
        });
    }
    let mut command = plugin_command(program);
    if let Err(error) = configure_plugin_command(&mut command, program, args, environment) {
        return Err(PluginCommandFailure {
            started: false,
            timed_out: false,
            error,
        });
    }
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.as_std_mut().process_group(0);
    let SpawnPolicy {
        containment,
        expires_at_ms,
    } = spawn;
    if expires_at_ms.is_some_and(|deadline| chrono::Utc::now().timestamp_millis() >= deadline) {
        return Err(PluginCommandFailure {
            started: false,
            timed_out: false,
            error: anyhow::anyhow!("native_reset_expired"),
        });
    }
    let mut child = match containment {
        Some(owner) => owner.spawn_contained(&mut command),
        None => command.spawn().context("spawn plugin command"),
    }
    .map_err(|error| PluginCommandFailure {
        started: false,
        timed_out: false,
        error,
    })?;
    let process_id = child.id();
    let _process_group = if containment.is_none() {
        process_id.map(PluginProcessGroup::new)
    } else {
        None
    };
    on_started(process_id);
    let run = async move {
        let mut stdin = child.stdin.take().context("plugin command stdin")?;
        let stdout = child.stdout.take().context("plugin command stdout")?;
        let stderr = child.stderr.take().context("plugin command stderr")?;
        let write_input = async move {
            stdin
                .write_all(input)
                .await
                .context("write plugin command request")?;
            stdin.shutdown().await.context("close plugin command stdin")
        };
        let wait = async move { child.wait().await.context("wait for plugin command") };
        let ((), stdout, stderr, status) = tokio::try_join!(
            write_input,
            read_bounded(
                stdout,
                MAX_PLUGIN_COMMAND_STDOUT_BYTES,
                "plugin command stdout",
            ),
            read_bounded(
                stderr,
                MAX_PLUGIN_COMMAND_STDERR_BYTES,
                "plugin command stderr",
            ),
            wait,
        )?;
        Ok(PluginCommandOutput {
            status,
            stdout,
            stderr,
        })
    };
    match tokio::time::timeout(timeout, run).await {
        Ok(result) => result.map_err(|error| PluginCommandFailure {
            started: true,
            timed_out: false,
            error,
        }),
        Err(error) => Err(PluginCommandFailure {
            started: true,
            timed_out: true,
            error: anyhow::Error::new(error).context("plugin command timed out"),
        }),
    }
}

fn plugin_command(program: &str) -> Command {
    if program != "@plugin-js" {
        return Command::new(program);
    }
    let installed = std::env::current_exe()
        .ok()
        .and_then(|executable| {
            executable
                .parent()
                .map(|parent| parent.join("cowboy-plugin-js"))
        })
        .filter(|candidate| candidate.is_file());
    Command::new(installed.unwrap_or_else(|| PathBuf::from("bun")))
}

fn configure_plugin_command(
    command: &mut Command,
    program: &str,
    args: &[String],
    environment: Option<&BTreeMap<String, String>>,
) -> anyhow::Result<()> {
    if program != "@plugin-js" {
        command.args(args);
        if let Some(environment) = environment {
            command.env_clear().envs(environment);
        }
        return Ok(());
    }
    let normalized = if let Some(environment) = environment {
        plugin_js_arguments_with_env(args, |name| environment.get(name).cloned())?
    } else {
        plugin_js_arguments(args)?
    };
    command.args(plugin_js_runtime_arguments(&normalized)?);
    command.env_clear();
    for name in plugin_environment_names(args)? {
        if let Some(value) = environment
            .and_then(|environment| environment.get(&name).cloned())
            .or_else(|| {
                environment
                    .is_none()
                    .then(|| std::env::var(&name).ok())
                    .flatten()
            })
        {
            command.env(name, value);
        }
    }
    if let Some(parent) = args
        .iter()
        .find(|argument| {
            Path::new(argument)
                .extension()
                .is_some_and(|value| value == "js")
        })
        .and_then(|entry| Path::new(entry).parent())
    {
        command.current_dir(parent);
    }
    Ok(())
}

/// Lower a validated `@plugin-js` command to the bundled Bun runtime.
///
/// Read, run and network grants remain part of the signed manifest and are
/// still validated and expanded by `plugin_js_arguments_with_env`, but Bun has
/// no permission model to receive them. The host confines a collector through
/// the environment it passes and the process group it owns, not through the
/// runtime.
fn plugin_js_runtime_arguments(normalized: &[String]) -> anyhow::Result<Vec<String>> {
    let entry = normalized
        .iter()
        .skip(1)
        .position(|argument| !argument.starts_with("--"))
        .context("Plugin JavaScript command has no entry")?
        + 1;
    let mut arguments = [
        "run",
        // Nothing outside the signed package and this host may load: no
        // registry installs, dotenv files, build-time macros or native addons.
        "--no-install",
        "--no-env-file",
        "--no-macros",
        "--no-addons",
    ]
    .map(str::to_owned)
    .to_vec();
    arguments.extend_from_slice(&normalized[entry..]);
    Ok(arguments)
}

fn plugin_js_arguments(args: &[String]) -> anyhow::Result<Vec<String>> {
    plugin_js_arguments_with_env(args, |name| std::env::var(name).ok())
}

fn plugin_js_arguments_with_env(
    args: &[String],
    get_env: impl Fn(&str) -> Option<String>,
) -> anyhow::Result<Vec<String>> {
    ensure!(
        args.first().is_some_and(|argument| argument == "run"),
        "Plugin JavaScript command must use run"
    );
    const HOST_FIXED_OPTIONS: &[&str] = &[
        "--quiet",
        "--no-prompt",
        "--no-config",
        "--no-remote",
        "--no-npm",
    ];
    let mut normalized = vec!["run".to_owned()];
    normalized.extend(HOST_FIXED_OPTIONS.iter().map(|value| (*value).to_owned()));
    for argument in &args[1..] {
        if HOST_FIXED_OPTIONS.contains(&argument.as_str()) {
            continue;
        }
        let permission = [
            (
                "--allow-read=",
                crate::plugin_host::PluginProcessGrantKind::Read,
            ),
            (
                "--allow-run=",
                crate::plugin_host::PluginProcessGrantKind::Run,
            ),
            (
                "--allow-net=",
                crate::plugin_host::PluginProcessGrantKind::Net,
            ),
        ]
        .into_iter()
        .find_map(|(prefix, kind)| {
            argument
                .strip_prefix(prefix)
                .map(|values| (prefix, kind, values))
        });
        if let Some((prefix, kind, values)) = permission {
            let values = expand_plugin_permission_values(kind, values, &get_env)?;
            if !values.is_empty() {
                normalized.push(format!("{prefix}{}", values.join(",")));
            }
        } else {
            normalized.push(argument.clone());
        }
    }
    Ok(normalized)
}

fn expand_plugin_permission_values(
    kind: crate::plugin_host::PluginProcessGrantKind,
    values: &str,
    get_env: &impl Fn(&str) -> Option<String>,
) -> anyhow::Result<Vec<String>> {
    use crate::plugin_host::PluginProcessGrant;

    let mut expanded = BTreeSet::new();
    for value in values.split(',') {
        match crate::plugin_host::parse_plugin_process_grant(value, kind)? {
            PluginProcessGrant::Literal(value) => {
                expanded.insert(value.to_owned());
            }
            PluginProcessGrant::Environment { name, suffix } => {
                let Some(value) = get_env(name) else {
                    continue;
                };
                let value = format!("{value}{suffix}");
                validate_dynamic_permission_value(kind, &value, name)?;
                expanded.insert(value);
            }
            PluginProcessGrant::EnvironmentUrlHosts { name } => {
                let Some(value) = get_env(name) else {
                    continue;
                };
                for configured in value
                    .split(',')
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                {
                    let url = url::Url::parse(configured)
                        .with_context(|| format!("Plugin network URL in {name} is invalid"))?;
                    ensure!(
                        matches!(url.scheme(), "http" | "https")
                            && url.username().is_empty()
                            && url.password().is_none(),
                        "Plugin network URL in {name} is not an HTTP origin"
                    );
                    let host = url
                        .host_str()
                        .with_context(|| format!("Plugin network URL in {name} has no host"))?;
                    let host = if host.contains(':') {
                        format!("[{host}]")
                    } else {
                        host.to_owned()
                    };
                    let port = url.port_or_known_default().with_context(|| {
                        format!("Plugin network URL in {name} has no known port")
                    })?;
                    expanded.insert(format!("{host}:{port}"));
                }
            }
        }
    }
    Ok(expanded.into_iter().collect())
}

fn validate_dynamic_permission_value(
    kind: crate::plugin_host::PluginProcessGrantKind,
    value: &str,
    environment_name: &str,
) -> anyhow::Result<()> {
    ensure!(
        (1..=4096).contains(&value.len()) && !value.contains(['\0', ',']),
        "Plugin permission value from {environment_name} is invalid"
    );
    match kind {
        crate::plugin_host::PluginProcessGrantKind::Read => ensure!(
            Path::new(value).is_absolute()
                && value != "/"
                && !Path::new(value)
                    .components()
                    .any(|component| component == std::path::Component::ParentDir),
            "Plugin read path from {environment_name} is not bounded"
        ),
        crate::plugin_host::PluginProcessGrantKind::Run => ensure!(
            !value.bytes().any(|byte| byte.is_ascii_whitespace())
                && (Path::new(value).is_absolute()
                    || value.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')
                    })),
            "Plugin executable from {environment_name} is invalid"
        ),
        crate::plugin_host::PluginProcessGrantKind::Net => {
            anyhow::bail!("raw environment values cannot grant Plugin network access")
        }
    }
    Ok(())
}

fn plugin_environment_names(args: &[String]) -> anyhow::Result<BTreeSet<String>> {
    const BASELINE: &[&str] = &[
        "HOME",
        "LANG",
        "LC_ALL",
        "LC_CTYPE",
        "LOGNAME",
        "NIX_SSL_CERT_FILE",
        "PATH",
        "SHELL",
        "SSL_CERT_DIR",
        "SSL_CERT_FILE",
        "TMPDIR",
        "USER",
        "XDG_CACHE_HOME",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
    ];
    let mut names = BASELINE
        .iter()
        .map(|name| (*name).to_owned())
        .collect::<BTreeSet<_>>();
    for argument in args {
        if argument == "--allow-env" {
            anyhow::bail!("Plugin JavaScript environment permission must be scoped");
        }
        let Some(grants) = argument.strip_prefix("--allow-env=") else {
            continue;
        };
        for name in grants.split(',') {
            ensure!(
                !name.is_empty(),
                "Plugin JavaScript environment grant is empty"
            );
            names.insert(name.to_owned());
        }
    }
    Ok(names)
}

async fn read_bounded(
    reader: impl AsyncRead + Unpin,
    limit: usize,
    label: &'static str,
) -> anyhow::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(u64::try_from(limit + 1).unwrap_or(u64::MAX))
        .read_to_end(&mut bytes)
        .await
        .with_context(|| format!("read {label}"))?;
    ensure!(bytes.len() <= limit, "{label} is too large");
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "machine-host")]
    #[tokio::test]
    async fn floor_collector_expired_during_outer_start_never_spawns() {
        let failure = run_floor_collector("true", &[], b"", &BTreeMap::new(), Some(1))
            .await
            .unwrap_err();
        assert!(!failure.started);
        assert_eq!(failure.error.to_string(), "native_reset_expired");
    }

    #[tokio::test]
    async fn admission_callback_requires_a_successful_spawn_and_survives_timeout() {
        let admitted = std::cell::Cell::new(false);
        let failure = run_plugin_command_admitted(
            "/nonexistent-cowboy-admission-fixture",
            &[],
            b"",
            Duration::from_secs(1),
            None,
            SpawnPolicy::default(),
            |_| admitted.set(true),
        )
        .await
        .unwrap_err();
        assert!(!failure.started);
        assert!(!admitted.get());
        let failure = run_plugin_command_admitted(
            "sleep",
            &["10".to_owned()],
            b"",
            Duration::from_millis(20),
            None,
            SpawnPolicy::default(),
            |_| admitted.set(true),
        )
        .await
        .unwrap_err();
        assert!(failure.started && failure.timed_out);
        assert!(admitted.get());
    }

    #[tokio::test]
    async fn command_output_is_bounded_before_the_child_exits() {
        let args = [
            "-c".to_owned(),
            (MAX_PLUGIN_COMMAND_STDOUT_BYTES + 1).to_string(),
            "/dev/zero".to_owned(),
        ];
        let failure = run_plugin_command_with_timeout("head", &args, b"", Duration::from_secs(2))
            .await
            .expect_err("oversized output must fail closed");
        assert!(failure.started);
        assert!(failure.error.to_string().contains("stdout is too large"));
    }

    #[tokio::test]
    async fn command_timeout_reports_that_execution_started() {
        let args = ["10".to_owned()];
        let failure =
            run_plugin_command_with_timeout("sleep", &args, b"", Duration::from_millis(20))
                .await
                .expect_err("hung command must time out");
        assert!(failure.started);
        assert!(failure.timed_out);
        assert!(failure.error.to_string().contains("timed out"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn command_completion_reaps_process_group_descendants() {
        let args = [
            "-c".to_owned(),
            "trap '' HUP; sleep 60 </dev/null >/dev/null 2>&1 & printf '%s\\n' \"$!\"".to_owned(),
        ];
        let output = run_plugin_command_with_timeout("sh", &args, b"", Duration::from_secs(2))
            .await
            .expect("plugin command fixture");
        assert!(output.status.success());
        let descendant = String::from_utf8(output.stdout).unwrap();
        let descendant = descendant.trim();
        for _ in 0..50 {
            let status = Command::new("kill")
                .arg("-0")
                .arg(descendant)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await
                .unwrap();
            if !status.success() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("plugin command descendant {descendant} survived cleanup");
    }

    #[test]
    fn plugin_javascript_runtime_is_hermetic_by_default() {
        let args = vec![
            "run".to_owned(),
            "--quiet".to_owned(),
            "--allow-env=PLUGIN_TOKEN".to_owned(),
            "/srv/plugin/collector/index.js".to_owned(),
        ];
        let normalized = plugin_js_arguments(&args).unwrap();
        for option in ["--no-config", "--no-remote", "--no-npm", "--no-prompt"] {
            assert!(normalized.iter().any(|argument| argument == option));
        }
        assert_eq!(
            normalized
                .iter()
                .filter(|argument| argument.as_str() == "--quiet")
                .count(),
            1
        );
        let environment = plugin_environment_names(&args).unwrap();
        assert!(environment.contains("PLUGIN_TOKEN"));
        assert!(environment.contains("PATH"));
        assert!(!environment.contains("DATABASE_URL"));
        assert!(plugin_environment_names(&["--allow-env".to_owned()]).is_err());
    }

    #[test]
    fn plugin_javascript_command_lowers_to_the_bundled_runtime() {
        let normalized = plugin_js_arguments(&[
            "run".to_owned(),
            "--allow-env=PLUGIN_TOKEN".to_owned(),
            "--allow-net=api.example.test".to_owned(),
            "/srv/plugin/collector/index.js".to_owned(),
            "account".to_owned(),
        ])
        .unwrap();
        let arguments = plugin_js_runtime_arguments(&normalized).unwrap();
        assert_eq!(
            arguments,
            [
                "run",
                "--no-install",
                "--no-env-file",
                "--no-macros",
                "--no-addons",
                "/srv/plugin/collector/index.js",
                "account",
            ]
        );
        assert!(plugin_js_runtime_arguments(&["run".to_owned()]).is_err());
    }

    #[test]
    fn plugin_javascript_permissions_expand_only_typed_environment_bindings() {
        let args = vec![
            "run".to_owned(),
            "--allow-env=PLUGIN_HOME,PLUGIN_COMMAND,PLUGIN_URLS".to_owned(),
            "--allow-read=${ENV:PLUGIN_HOME}/auth.json".to_owned(),
            "--allow-run=grok,${ENV:PLUGIN_COMMAND}".to_owned(),
            "--allow-net=${ENV_URL_HOSTS:PLUGIN_URLS}".to_owned(),
            "/srv/plugin/collector/index.js".to_owned(),
        ];
        let normalized = plugin_js_arguments_with_env(&args, |name| match name {
            "PLUGIN_HOME" => Some("/srv/account".to_owned()),
            "PLUGIN_COMMAND" => Some("/opt/grok".to_owned()),
            "PLUGIN_URLS" => {
                Some("https://api.example.test/v1,http://127.0.0.1:9000/account".to_owned())
            }
            _ => None,
        })
        .unwrap();
        assert!(
            normalized
                .iter()
                .any(|value| value == "--allow-read=/srv/account/auth.json")
        );
        assert!(
            normalized
                .iter()
                .any(|value| value == "--allow-run=/opt/grok,grok")
        );
        assert!(
            normalized
                .iter()
                .any(|value| { value == "--allow-net=127.0.0.1:9000,api.example.test:443" })
        );
        assert!(normalized.iter().all(|value| !value.contains("${ENV")));
    }
}
