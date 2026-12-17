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
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, bail, ensure};
use parking_lot::Mutex;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tokio::io::AsyncReadExt as _;

use super::process_tree::ENTER_CGROUP;

/// A cold shell may have to build or download its tools.
const EVALUATION_LIMIT: Duration = Duration::from_secs(45 * 60);
const HOOK_LIMIT: Duration = Duration::from_secs(5 * 60);
/// How long the first agent command waits, in 200 ms steps (20 s).
const FIRST_COMMAND_STEPS: u32 = 100;
const MAX_ACTIVATION_BYTES: usize = 512 * 1024;
const MAX_REASON_CHARS: usize = 240;
const MAX_DROPPED_NAMES: usize = 16;

/// Set by a build or owned by the host, never by a project.
const INTERNAL: &[&str] = &[
    "HOST_PATH",
    // The build platform's linker, refused below with the loader's names.
    "LD_FOR_BUILD",
    "NIX_BUILD_TOP",
    "NIX_ENFORCE_PURITY",
    "NIX_LOG_FD",
    "NIX_STORE",
    "OLDPWD",
    "PWD",
    "SHLVL",
    "TEMP",
    "TEMPDIR",
    "TERM",
    "TMP",
    "TZ",
    "_",
];

#[derive(Clone, Debug, PartialEq, Eq)]
enum State {
    Pending,
    Active { dropped: Vec<String> },
    Failed { reason: String },
}

pub(super) struct Toolchain {
    /// Private directory of the activation script and its markers.
    directory: PathBuf,
    worktree: PathBuf,
    /// The flake files the shell is evaluated from.
    source: [u8; 32],
    state: Mutex<State>,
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
    /// The evaluator, `nix` in production.
    pub nix: PathBuf,
}

impl Toolchain {
    /// Publish the activation script and start evaluating the shell.
    pub(super) fn start(state_dir: &Path, worktree: &Path, launch: Launch) -> Result<Arc<Self>> {
        let directory = state_dir.join("project-environment");
        std::fs::create_dir(&directory)?;
        let request = directory.join("request");
        rustix::fs::mknodat(
            rustix::fs::CWD,
            &request,
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
            0,
        )?;
        // Open for writing too: the pipe then never reports end of file.
        let first_command = tokio::net::unix::pipe::OpenOptions::new()
            .read_write(true)
            .open_receiver(&request)?;
        let path = directory.to_str().context("state path is not UTF-8")?;
        std::fs::write(directory.join("activate.sh"), activation_script(path))?;
        let toolchain = Arc::new(Self {
            directory,
            worktree: worktree.to_owned(),
            source: source_digest(worktree),
            state: Mutex::new(State::Pending),
        });
        let resolving = Arc::clone(&toolchain);
        tokio::spawn(async move {
            let state = match resolving.resolve(&launch, first_command).await {
                Ok(dropped) => State::Active { dropped },
                Err(error) => State::Failed {
                    reason: bounded(&format!("{error:#}")),
                },
            };
            *resolving.state.lock() = state;
            let _ = std::fs::write(resolving.directory.join("done"), "");
        });
        Ok(toolchain)
    }

    pub(super) fn activation(&self) -> PathBuf {
        self.directory.join("activate.sh")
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
    ) -> Result<Vec<String>> {
        // A failed evaluation is final at once: no command should wait for it.
        self.evaluate(launch).await?;
        let mut wanted = [0_u8; 1];
        first_command.read_exact(&mut wanted).await?;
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
    async fn evaluate(&self, launch: &Launch) -> Result<()> {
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
        run(command, EVALUATION_LIMIT, "evaluating the project shell").await
    }

    /// Enter the shell once, running its hook, and read what it exports.
    async fn run_hook(&self, launch: &Launch) -> Result<BTreeMap<String, String>> {
        let scratch = self.directory.join("tmp");
        std::fs::create_dir(&scratch)?;
        let captured = self.directory.join("captured");
        let mut command = self.command(launch, Path::new("bash"));
        command
            .args([
                "--noprofile",
                "--norc",
                "-c",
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
        let result = run(command, HOOK_LIMIT, "running the project shell hook").await;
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
        let mut command = match &launch.cgroup {
            Some((helper, procs)) => {
                let mut command = tokio::process::Command::new(helper);
                command
                    .arg(ENTER_CGROUP)
                    .arg(procs)
                    .arg(program)
                    .arg(program);
                command
            }
            None => tokio::process::Command::new(program),
        };
        command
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

/// Run to completion within `limit`, reporting the last error line.
async fn run(mut command: tokio::process::Command, limit: Duration, what: &str) -> Result<()> {
    let mut child = command.spawn().with_context(|| what.to_owned())?;
    let group = child.id();
    let mut errors = child.stderr.take().context("diagnostics unavailable")?;
    let mut tail = Vec::new();
    let finished = tokio::time::timeout(limit, async {
        // A hook may leave a daemon holding stderr: the shell's exit decides.
        let mut buffer = [0_u8; 4096];
        loop {
            tokio::select! {
                biased;
                read = errors.read(&mut buffer) => match read {
                    Ok(0) | Err(_) => return child.wait().await,
                    Ok(count) => {
                        tail.extend_from_slice(&buffer[..count]);
                        let excess = tail.len().saturating_sub(8192);
                        tail.drain(..excess);
                    }
                },
                status = child.wait() => return status,
            }
        }
    })
    .await;
    let Ok(status) = finished else {
        if let Some(group) = group
            .and_then(|pid| i32::try_from(pid).ok())
            .and_then(rustix::process::Pid::from_raw)
        {
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        }
        bail!("{what} took longer than {} s", limit.as_secs());
    };
    if status?.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&tail);
    let line = text
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| line.starts_with("error:"))
        .or_else(|| text.lines().rev().map(str::trim).find(|l| !l.is_empty()))
        .unwrap_or("no diagnostics");
    bail!("{what} failed: {line}")
}

fn bounded(reason: &str) -> String {
    reason
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_REASON_CHARS)
        .collect()
}

/// Identity of the files a flake shell is evaluated from.
fn source_digest(worktree: &Path) -> [u8; 32] {
    let mut digest = Sha256::new();
    for name in ["flake.nix", "flake.lock"] {
        let content = std::fs::read(worktree.join(name)).unwrap_or_default();
        digest.update(content.len().to_le_bytes());
        digest.update(content);
    }
    digest.finalize().into()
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
    name.len() <= 128
        && name.starts_with("NIX_")
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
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
            || INTERNAL.contains(&name.as_str())
            || baseline.get(name) == Some(value)
        {
            continue;
        }
        let wrapper = wrapper_name(name);
        // Attributes of the shell's derivation are lower-case build inputs.
        if !wrapper && !name.bytes().next().is_some_and(|b| b.is_ascii_uppercase()) {
            continue;
        }
        let allowed = (wrapper && !crate::execution_target_environment::secret_shaped(name))
            || crate::execution_target_environment::operator_name_allowed(name);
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
        script.push_str(&format!(
            "[ -n \"${{{name}+x}}\" ] || export {name}={}\n",
            quote(value)
        ));
    }
    let host: Vec<&str> = baseline
        .get("PATH")
        .map_or_else(Vec::new, |path| path.split(':').collect());
    let mut path: Vec<&str> = Vec::new();
    for entry in variables
        .get("PATH")
        .map_or("", String::as_str)
        .split(':')
        .filter(|entry| entry.starts_with('/') && !host.contains(entry))
    {
        if !path.contains(&entry) && !entry.contains(scratch) {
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
