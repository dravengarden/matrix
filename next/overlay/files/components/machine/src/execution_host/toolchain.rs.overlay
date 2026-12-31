//! The project's own development shell, for commands the agent asked for.
//!
//! The keeper never puts project tools into a process it starts. It publishes
//! one activation script; a Provider's tool layer sources it inside an agent
//! command, after its own shell setup. Provider startup, discovery, hooks and
//! MCP servers never source it, so a project cannot change what a Provider
//! reads before its first message.
//!
//! Evaluating the shell starts with the keeper and writes nothing to the
//! worktree. Its `shellHook` is project code, so it waits for the first agent
//! command, which waits a bounded time for the result. Nothing here can fail
//! a session: without a result, commands run with the host's tools.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::Read as _;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use parking_lot::Mutex;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tokio::io::AsyncReadExt as _;

use super::process_tree::ENTER_CGROUP;
use super::view::JOIN_VIEW;

/// A cold shell may have to build or download its tools.
const EVALUATION_LIMIT: Duration = Duration::from_secs(45 * 60);
const HOOK_LIMIT: Duration = Duration::from_secs(5 * 60);
/// How long the first agent command waits, in 200 ms steps (20 s).
const FIRST_COMMAND_STEPS: u32 = 100;
const MAX_ACTIVATION_BYTES: usize = 512 * 1024;
const MAX_SOURCE_BYTES: u64 = 4 * 1024 * 1024;
/// The private directory's name, beside the launch contract.
pub(super) const DIRECTORY: &str = "project-environment";
const MAX_DROPPED_NAMES: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq)]
enum State {
    Pending,
    /// Evaluated; no agent command has asked for it yet.
    Ready,
    Active {
        dropped: Vec<String>,
    },
    Failed {
        reason: &'static str,
    },
}

pub(super) struct Toolchain {
    /// Private directory of the activation script and its markers.
    directory: PathBuf,
    worktree: PathBuf,
    /// The flake files the shell is evaluated from.
    source: [u8; 32],
    state: Mutex<State>,
    task: Mutex<Option<tokio::task::AbortHandle>>,
}

/// How a project shell is evaluated and where its processes run.
pub(super) struct Launch {
    /// The target environment of the keeper's contract.
    pub environment: BTreeMap<String, String>,
    /// Directory of the admitted Matrix CLI, first in PATH.
    pub agent_cli: Option<String>,
    /// The keeper's executable and the `cgroup.procs` that limits the project's
    /// processes; none runs them beside the keeper.
    pub cgroup: Option<(PathBuf, PathBuf)>,
    /// The keeper's executable and the first process of the session's view, in
    /// which the project's code runs; none runs it as the keeper sees the host.
    pub view: Option<(PathBuf, u32)>,
    /// The evaluator, `nix` in production.
    pub nix: PathBuf,
    /// The project's own variables; they win over the shell's.
    pub variables: BTreeMap<String, String>,
}

impl Toolchain {
    /// Publish the activation script and start evaluating the shell.
    pub(super) fn start(state_dir: &Path, worktree: &Path, launch: Launch) -> Result<Arc<Self>> {
        let directory = state_dir.join(DIRECTORY);
        // An isolated session's view already needed the directory.
        std::fs::create_dir_all(&directory)?;
        let request = directory.join("request");
        super::placement::fifo(&request)?;
        // Hold a separate writer on Darwin, where Tokio has no read_write mode.
        #[cfg(not(target_os = "linux"))]
        let (guard, first_command) = {
            let options = tokio::net::unix::pipe::OpenOptions::new();
            let reader = options.open_receiver(&request)?;
            (options.open_sender(&request)?, reader)
        };
        #[cfg(target_os = "linux")]
        let first_command = tokio::net::unix::pipe::OpenOptions::new()
            .read_write(true)
            .open_receiver(&request)?;
        let path = directory.to_str().context("state path is not UTF-8")?;
        let script = variables(&launch.variables) + &activation_script(path);
        std::fs::write(directory.join("activate.sh"), script)?;
        let toolchain = Arc::new(Self {
            directory,
            worktree: worktree.to_owned(),
            source: source_digest(worktree),
            state: Mutex::new(State::Pending),
            task: Mutex::new(None),
        });
        let resolving = Arc::clone(&toolchain);
        let task = tokio::spawn(async move {
            #[cfg(not(target_os = "linux"))]
            let _writer = guard;
            let state = match resolving.resolve(&launch, first_command).await {
                Ok(dropped) => State::Active { dropped },
                Err(Failure { reason, detail }) => {
                    // Output of project code may hold a secret: it stays in
                    // this private directory and never enters a Card.
                    let _ = std::fs::write(resolving.directory.join("failure.log"), detail);
                    State::Failed { reason }
                }
            };
            *resolving.state.lock() = state;
            let _ = std::fs::write(resolving.directory.join("done"), "");
        });
        *toolchain.task.lock() = Some(task.abort_handle());
        Ok(toolchain)
    }

    pub(super) fn activation(&self) -> PathBuf {
        self.directory.join("activate.sh")
    }

    /// Dropping the evaluation ends its process group.
    pub(super) fn stop(&self) {
        if let Some(task) = self.task.lock().take() {
            task.abort();
        }
    }

    pub(super) fn describe(&self) -> Value {
        let stale = source_digest(&self.worktree) != self.source;
        match &*self.state.lock() {
            State::Failed { reason } => {
                json!({"kind": "nix", "state": "failed", "reason": reason})
            }
            _ if stale => json!({
                "kind": "nix",
                "state": "stale",
                "reason": "flake.nix or flake.lock changed; a new session or `nix develop` uses it",
            }),
            State::Pending => json!({"kind": "nix", "state": "pending"}),
            State::Ready => json!({
                "kind": "nix",
                "state": "ready",
                "reason": "no command has asked for it yet; a tool layer without support uses host tools",
            }),
            State::Active { dropped } if dropped.is_empty() => {
                json!({"kind": "nix", "state": "active"})
            }
            State::Active { dropped } => {
                json!({"kind": "nix", "state": "active", "dropped": dropped})
            }
        }
    }

    async fn resolve(
        &self,
        launch: &Launch,
        mut first_command: tokio::net::unix::pipe::Receiver,
    ) -> Result<Vec<String>, Failure> {
        // A failed evaluation is final at once: no command should wait for it.
        self.evaluate(launch).await?;
        *self.state.lock() = State::Ready;
        let mut wanted = [0_u8; 1];
        first_command.read_exact(&mut wanted).await?;
        *self.state.lock() = State::Pending;
        let variables = self.run_hook(launch).await?;
        let baseline = &launch.environment;
        let mut dropped = Vec::new();
        let scratch = self.directory.join("tmp");
        let script = exports(
            &variables,
            baseline,
            launch.agent_cli.as_deref(),
            &scratch,
            &mut dropped,
        )?;
        let pending = self.directory.join("env.sh.new");
        std::fs::write(&pending, script)?;
        std::fs::rename(&pending, self.directory.join("env.sh"))?;
        Ok(dropped)
    }

    /// Evaluate and realise the default shell into `shell.rc`, held by a
    /// garbage collection root in this directory.
    async fn evaluate(&self, launch: &Launch) -> Result<(), Failure> {
        let output = std::fs::File::create(self.directory.join("shell.rc"))?;
        let mut command = self.command(launch, &launch.nix);
        command
            .args([
                "--extra-experimental-features",
                "nix-command flakes",
                "print-dev-env",
                "--no-write-lock-file",
                "--option",
                "accept-flake-config",
                "false",
                "--profile",
            ])
            .arg(self.directory.join("profile"))
            .arg(&self.worktree)
            // Also ignore flake settings the user once trusted interactively.
            .env("XDG_DATA_HOME", self.directory.join("nix-data"))
            .stdout(output);
        run(
            command,
            EVALUATION_LIMIT,
            [
                "the flake's default shell does not evaluate; run `nix develop` to see why",
                "evaluating the flake's default shell took too long",
            ],
        )
        .await
    }

    /// Enter the shell once, running its hook, and read what it exports.
    async fn run_hook(&self, launch: &Launch) -> Result<BTreeMap<String, String>, Failure> {
        let scratch = self.directory.join("tmp");
        std::fs::create_dir(&scratch)?;
        let captured = self.directory.join("captured");
        let mut command = self.command(launch, Path::new("bash"));
        command
            .args([
                "--noprofile",
                "--norc",
                "-c",
                // As in `nix develop`, the hook's own status means nothing: one
                // ending in a false test is common.
                // A hook may replace the exit trap or end the shell: capture on
                // both paths.
                r#"__matrix_capture() { env -0 >|"$MATRIX_CAPTURE"; }
trap __matrix_capture EXIT
. "$1" >/dev/null
__matrix_capture"#,
                "bash",
            ])
            .arg(self.directory.join("shell.rc"))
            .env("MATRIX_CAPTURE", &captured)
            .env("TMPDIR", &scratch)
            .stdout(Stdio::null());
        let result = run(
            command,
            HOOK_LIMIT,
            [
                "the shell hook ended the shell; run `nix develop` to see why",
                "the shell hook took too long",
            ],
        )
        .await;
        let _ = std::fs::remove_dir_all(&scratch);
        result?;
        let bytes = std::fs::read(&captured).context("the shell hook exported nothing")?;
        let _ = std::fs::remove_file(&captured);
        Ok(bytes
            .split(|byte| *byte == 0)
            .filter_map(|entry| std::str::from_utf8(entry).ok()?.split_once('='))
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect())
    }

    fn command(&self, launch: &Launch, program: &Path) -> tokio::process::Command {
        let mut line: Vec<OsString> = Vec::new();
        if let Some((helper, procs)) = &launch.cgroup {
            let next = launch.view.as_ref().map_or(program, |(helper, _)| helper);
            line.extend([
                helper.into(),
                ENTER_CGROUP.into(),
                procs.into(),
                next.into(),
            ]);
        }
        if let Some((helper, first)) = &launch.view {
            line.extend([helper.into(), JOIN_VIEW.into(), first.to_string().into()]);
        }
        line.push(program.into());
        let mut command = tokio::process::Command::new(&line[0]);
        command
            .args(&line[1..])
            .current_dir(&self.worktree)
            .env_clear()
            .envs(&launch.environment)
            .stdin(Stdio::null())
            .stderr(Stdio::piped())
            .process_group(0)
            .kill_on_drop(true);
        command
    }
}

/// Why there is no project shell: a fixed reason and private detail.
struct Failure {
    reason: &'static str,
    detail: Vec<u8>,
}

impl From<anyhow::Error> for Failure {
    fn from(error: anyhow::Error) -> Self {
        Self {
            reason: "the project shell could not be prepared",
            detail: format!("{error:#}").into_bytes(),
        }
    }
}

impl From<std::io::Error> for Failure {
    fn from(error: std::io::Error) -> Self {
        anyhow::Error::from(error).into()
    }
}

/// Ends a whole process group, also when its evaluation is abandoned.
struct Group(Option<rustix::process::Pid>);

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(group) = self.0.take() {
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        }
    }
}

/// Run to completion within `limit`; a failure keeps the end of its output.
async fn run(
    mut command: tokio::process::Command,
    limit: Duration,
    [failed, slow]: [&'static str; 2],
) -> Result<(), Failure> {
    let mut child = command.spawn()?;
    let mut group = Group(
        child
            .id()
            .and_then(|pid| i32::try_from(pid).ok())
            .and_then(rustix::process::Pid::from_raw),
    );
    let mut errors = child.stderr.take().context("diagnostics unavailable")?;
    let mut detail = Vec::new();
    let finished = tokio::time::timeout(limit, async {
        // A hook may leave a daemon holding stderr: the shell's exit decides.
        let mut buffer = [0_u8; 4096];
        loop {
            tokio::select! {
                biased;
                read = errors.read(&mut buffer) => match read {
                    Ok(0) | Err(_) => return child.wait().await,
                    Ok(count) => {
                        detail.extend_from_slice(&buffer[..count]);
                        let excess = detail.len().saturating_sub(8192);
                        detail.drain(..excess);
                    }
                },
                status = child.wait() => return status,
            }
        }
    })
    .await;
    let Ok(status) = finished else {
        return Err(Failure {
            reason: slow,
            detail,
        });
    };
    if status?.success() {
        // What a hook deliberately left running belongs to the session.
        group.0 = None;
        return Ok(());
    }
    Err(Failure {
        reason: failed,
        detail,
    })
}

/// Identity of the files a flake shell is evaluated from. A project may put
/// anything there: never wait on it or read without bound.
fn source_digest(worktree: &Path) -> [u8; 32] {
    let mut digest = Sha256::new();
    for name in ["flake.nix", "flake.lock"] {
        let path = worktree.join(name);
        let mut content = Vec::new();
        if let Ok(metadata) = std::fs::metadata(&path)
            && metadata.is_file()
        {
            if metadata.len() > MAX_SOURCE_BYTES {
                // Its tail is not read: any write counts as a change.
                for part in [
                    metadata.mtime(),
                    metadata.mtime_nsec(),
                    metadata.size().cast_signed(),
                ] {
                    digest.update(part.to_le_bytes());
                }
            }
            let _ = std::fs::File::open(&path)
                .and_then(|file| file.take(MAX_SOURCE_BYTES).read_to_end(&mut content));
        }
        digest.update(content.len().to_le_bytes());
        digest.update(content);
    }
    digest.finalize().into()
}

/// Publish a script that only sets the project's variables.
pub(super) fn publish_variables(
    state_dir: &Path,
    values: &BTreeMap<String, String>,
) -> Result<PathBuf> {
    let directory = state_dir.join(DIRECTORY);
    std::fs::create_dir_all(&directory)?;
    let path = directory.join("activate.sh");
    std::fs::write(&path, variables(values))?;
    Ok(path)
}

fn variables(values: &BTreeMap<String, String>) -> String {
    values
        .iter()
        .map(|(name, value)| export(name, value))
        .collect()
}

/// Set one variable, unless the command already has it.
fn export(name: &str, value: &str) -> String {
    format!(
        "[ -n \"${{{name}+x}}\" ] || export {name}={}\n",
        quote(value)
    )
}

/// Sourced by an agent command in any POSIX-like shell. The first command asks
/// for the project shell and waits for it; once one has waited in vain, later
/// commands do not, and pick the tools up when they are ready.
fn activation_script(directory: &str) -> String {
    let directory = quote(directory);
    format!(
        r#"if [ ! -e {directory}/done ] && [ ! -e {directory}/waited ]; then
  printf x 1<>{directory}/request 2>/dev/null || :
  __matrix_step=0
  while [ ! -e {directory}/done ] && [ "$__matrix_step" -lt {FIRST_COMMAND_STEPS} ]; do
    sleep 0.2 || break
    __matrix_step=$((__matrix_step + 1))
  done
  [ -e {directory}/done ] || : >|{directory}/waited
  unset __matrix_step
fi
if [ -r {directory}/env.sh ]; then . {directory}/env.sh; fi
"#
    )
}

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

/// Compiler wrappers read per-platform names such as
/// `NIX_CC_WRAPPER_TARGET_HOST_x86_64_unknown_linux_gnu`.
fn wrapper_name(name: &str) -> bool {
    let platform = ["CC", "BINTOOLS", "PKG_CONFIG"].iter().find_map(|tool| {
        let rest = name.strip_prefix("NIX_")?.strip_prefix(tool)?;
        let rest = rest.strip_prefix("_WRAPPER_TARGET_")?;
        ["BUILD_", "HOST_", "TARGET_"]
            .iter()
            .find_map(|role| rest.strip_prefix(role))
    });
    name.len() <= 128
        && !crate::execution_target_environment::secret_shaped(&name.to_ascii_uppercase())
        && platform.is_some_and(|platform| {
            platform
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        })
}

/// Shell code exporting what the project shell adds to `baseline`. A variable
/// the command already has wins; PATH is extended in front.
fn exports(
    variables: &BTreeMap<String, String>,
    baseline: &BTreeMap<String, String>,
    agent_cli: Option<&str>,
    scratch: &Path,
    dropped: &mut Vec<String>,
) -> Result<String> {
    let mut script = String::new();
    let scratch = std::str::from_utf8(scratch.as_os_str().as_bytes())?;
    for (name, value) in variables {
        if name == "PATH"
            || name == "MATRIX_CAPTURE"
            || crate::execution_target_environment::PROJECT_INTERNAL.contains(&name.as_str())
            || baseline.get(name) == Some(value)
        {
            continue;
        }
        let wrapper = wrapper_name(name);
        // Attributes of the shell's derivation are lower-case build inputs.
        if !wrapper && !name.bytes().next().is_some_and(|b| b.is_ascii_uppercase()) {
            continue;
        }
        let allowed = wrapper || crate::execution_target_environment::operator_name_allowed(name);
        if !allowed || name.starts_with("GIT_") || value.contains(scratch) {
            // Names the host owns are not the hook's to set, nor news.
            if !crate::execution_target_environment::BASE.contains(&name.as_str())
                && dropped.len() < MAX_DROPPED_NAMES
                && name.len() <= 64
            {
                dropped.push(name.clone());
            }
            continue;
        }
        script.push_str(&export(name, value));
    }
    // Drop the host's own list, which the shell keeps as a whole, and not its
    // single entries: a command's PATH may lack one the keeper has.
    let host: Vec<&str> = baseline
        .get("PATH")
        .map_or_else(Vec::new, |path| path.split(':').collect());
    let mut entries: Vec<&str> = variables
        .get("PATH")
        .map_or_else(Vec::new, |path| path.split(':').collect());
    if !host.is_empty()
        && let Some(start) = entries.windows(host.len()).rposition(|part| part == host)
    {
        entries.drain(start..start + host.len());
    }
    let mut path: Vec<&str> = Vec::new();
    for entry in entries {
        if entry.starts_with('/') && !path.contains(&entry) && !entry.contains(scratch) {
            path.push(entry);
        }
    }
    if !path.is_empty() {
        let path: Vec<&str> = agent_cli.into_iter().chain(path).collect();
        let path = quote(&path.join(":"));
        script.push_str(&format!(
            "case \":$PATH:\" in *:{path}:*) ;; *) export PATH={path}\"${{PATH:+:$PATH}}\" ;; esac\n"
        ));
    }
    ensure!(
        script.len() <= MAX_ACTIVATION_BYTES,
        "the project shell exports too much"
    );
    Ok(script)
}

#[cfg(test)]
#[path = "toolchain/tests.rs"]
mod tests;
