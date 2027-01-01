//! Put every start of an isolated session into its process tree before it runs.
//!
//! The view has no writable cgroup, so a start cannot join its tree itself. It
//! runs `<keeper> __enter-view <token> ...` first, which writes its token to a
//! pipe and waits. The keeper, outside, finds the waiting process among those
//! not yet placed, moves it and answers. Only then does the command run. Pipes
//! work where an executor's own sandbox forbids sockets.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{Read as _, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, Result};
use parking_lot::Mutex;
use serde_json::{Value, json};
use tokio::io::AsyncReadExt as _;

use super::process_tree::STOPPED_BEFORE_START;

/// The hidden keeper subcommand an isolated start runs first.
pub const ENTER_VIEW: &str = "__enter-view";
const REFUSE: &str = "refuse";
const REQUESTS: &str = "starts";
const TOKEN_BYTES: usize = 32;
/// Argument bytes a placed start may carry; far below the native frame limit.
const MAX_ARGV_BYTES: usize = 1 << 20;
const WAIT: std::time::Duration = std::time::Duration::from_secs(30);

const PLACED: u8 = b'p';
const STOPPED: u8 = b's';
const FAILED: u8 = b'f';

/// Starts waiting for the keeper, by their token.
pub(super) struct Starts {
    directory: PathBuf,
    waiting: Mutex<HashMap<String, PathBuf>>,
    task: Mutex<Option<tokio::task::AbortHandle>>,
}

impl Drop for Starts {
    fn drop(&mut self) {
        if let Some(task) = self.task.lock().take() {
            task.abort();
        }
    }
}

#[cfg(target_os = "macos")]
pub(super) fn fifo(path: &Path) -> std::io::Result<()> {
    if !path.is_absolute() {
        return Err(std::io::Error::other("expected an absolute FIFO path"));
    }
    let status = std::process::Command::new("/usr/bin/mkfifo")
        .env_clear()
        .args(["-m", "600"])
        .arg(path)
        .status()?;
    if !status.success() {
        return Err(std::io::Error::other("could not create private FIFO"));
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub(super) fn fifo(path: &Path) -> std::io::Result<()> {
    Ok(rustix::fs::mknodat(
        rustix::fs::CWD,
        path,
        rustix::fs::FileType::Fifo,
        rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
        0,
    )?)
}

impl Starts {
    pub(super) fn serve(directory: &Path) -> Result<Arc<Self>> {
        let requests = directory.join(REQUESTS);
        fifo(&requests)?;
        // Hold a separate writer on Darwin, where Tokio has no read_write mode.
        #[cfg(not(target_os = "linux"))]
        let (guard, mut requests) = {
            let options = tokio::net::unix::pipe::OpenOptions::new();
            let reader = options.open_receiver(&requests)?;
            (options.open_sender(&requests)?, reader)
        };
        #[cfg(target_os = "linux")]
        let mut requests = tokio::net::unix::pipe::OpenOptions::new()
            .read_write(true)
            .open_receiver(&requests)?;
        let starts = Arc::new(Self {
            directory: directory.to_owned(),
            waiting: Mutex::default(),
            task: Mutex::new(None),
        });
        let serving = Arc::downgrade(&starts);
        let task = tokio::spawn(async move {
            #[cfg(not(target_os = "linux"))]
            let _writer = guard;
            // One write below PIPE_BUF is never interleaved with another.
            let mut token = [0_u8; TOKEN_BYTES];
            while requests.read_exact(&mut token).await.is_ok() {
                let Some(starts) = serving.upgrade() else {
                    return;
                };
                if let Ok(token) = std::str::from_utf8(&token) {
                    starts.place(token);
                }
            }
        });
        *starts.task.lock() = Some(task.abort_handle());
        Ok(starts)
    }

    fn place(&self, token: &str) {
        let Some(procs) = self.waiting.lock().remove(token) else {
            return;
        };
        let reply = self.directory.join(token);
        let answer = match waiting_process(token) {
            Some(pid) => match std::fs::write(&procs, pid.to_string()) {
                Ok(()) => PLACED,
                Err(error)
                    if error.kind() == std::io::ErrorKind::NotFound
                        || error.raw_os_error()
                            == Some(rustix::io::Errno::NODEV.raw_os_error()) =>
                {
                    STOPPED
                }
                Err(_) => FAILED,
            },
            None => FAILED,
        };
        // The start reads already, so this neither waits nor gets lost.
        let _ = std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&reply)
            .and_then(|mut reply| reply.write_all(&[answer]));
        let _ = std::fs::remove_file(&reply);
    }

    /// Forget starts whose process tree is gone before they asked for it.
    fn forget_stopped(&self) {
        self.waiting.lock().retain(|token, procs| {
            let live = procs.exists();
            if !live {
                let _ = std::fs::remove_file(self.directory.join(token));
            }
            live
        });
    }

    /// Native `process/start` params whose command first waits to be placed
    /// in `procs`. A start that cannot be placed becomes one that fails.
    pub(super) fn start(&self, params: &Value, helper: &Path, procs: Option<&Path>) -> Value {
        let Some(procs) = procs else {
            return refused(params, helper, "too many commands are tracked");
        };
        let Some((launch, mut params)) = Launch::read(params) else {
            return refused(
                params,
                helper,
                "its arguments are not text or larger than 1 MiB",
            );
        };
        self.forget_stopped();
        let mut entropy = [0_u8; TOKEN_BYTES / 2];
        rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut entropy);
        let token: String = entropy.iter().map(|byte| format!("{byte:02x}")).collect();
        if fifo(&self.directory.join(&token)).is_err() {
            return refused(&params, helper, "the keeper cannot track it");
        }
        self.waiting.lock().insert(token.clone(), procs.to_owned());
        let mut argv = vec![
            helper.to_string_lossy().into_owned(),
            ENTER_VIEW.to_owned(),
            token,
            launch.arg0,
            launch.loader.len().to_string(),
        ];
        argv.extend(launch.loader);
        argv.extend(launch.argv);
        params["argv"] = json!(argv);
        params["arg0"] = Value::Null;
        params
    }
}

fn refused(params: &Value, helper: &Path, reason: &str) -> Value {
    let mut params = params.clone();
    if params.is_object() {
        params["argv"] = json!([helper.to_string_lossy(), ENTER_VIEW, REFUSE, reason]);
        params["arg0"] = Value::Null;
    }
    params
}

struct Launch {
    argv: Vec<String>,
    arg0: String,
    /// Dynamic-loader settings, which only the requested program may get.
    loader: Vec<String>,
}

impl Launch {
    fn read(params: &Value) -> Option<(Self, Value)> {
        let argv: Vec<String> = params
            .get("argv")?
            .as_array()?
            .iter()
            .map(|arg| arg.as_str().map(str::to_owned))
            .collect::<Option<_>>()?;
        let program = argv.first()?.clone();
        let arg0 = match params.get("arg0") {
            None | Some(Value::Null) => program,
            Some(Value::String(arg0)) => arg0.clone(),
            Some(_) => return None,
        };
        let mut params = params.clone();
        let mut loader = std::collections::BTreeMap::new();
        // The command's own variables win over its policy's.
        for place in ["/envPolicy/set", "/env"] {
            let Some(Value::Object(variables)) = params.pointer_mut(place) else {
                continue;
            };
            let names: Vec<String> = variables
                .keys()
                .filter(|name| name.starts_with("LD_"))
                .cloned()
                .collect();
            for name in names {
                let value = variables.remove(&name)?;
                loader.insert(name, value.as_str()?.to_owned());
            }
        }
        let loader: Vec<String> = loader
            .into_iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        let bytes: usize = argv.iter().chain(&loader).map(String::len).sum();
        (bytes + arg0.len() <= MAX_ARGV_BYTES).then_some((Self { argv, arg0, loader }, params))
    }
}

/// The process waiting with `token`. Until it is placed it stays in the cgroup
/// of the executor that started it, which is the keeper's own.
fn waiting_process(token: &str) -> Option<u32> {
    #[cfg(target_os = "linux")]
    {
        let members =
            std::fs::read_to_string(super::limits::own_cgroup()?.join("cgroup.procs")).ok()?;
        members.lines().find_map(|pid| {
            let command = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
            let mut arguments = command.split(|byte| *byte == 0).skip(1);
            (arguments.next()? == ENTER_VIEW.as_bytes() && arguments.next()? == token.as_bytes())
                .then(|| pid.parse().ok())?
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = token;
        None
    }
}

/// Ask the keeper for this process's place and wait for the answer.
fn placed(directory: &Path, token: &str) -> Result<u8> {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let open = |name: &str, write: bool| {
        std::fs::OpenOptions::new()
            .read(!write)
            .write(write)
            .custom_flags(libc::O_NONBLOCK)
            .open(directory.join(name))
    };
    // Read before asking, so that the answer always has a reader.
    let mut reply = open(token, false).context("the keeper does not expect this command")?;
    open(REQUESTS, true)?.write_all(token.as_bytes())?;
    let limit = Timespec::try_from(WAIT)?;
    let mut answer = [0_u8; 1];
    let ready = poll(&mut [PollFd::new(&reply, PollFlags::IN)], Some(&limit))?;
    anyhow::ensure!(ready == 1, "the keeper did not answer");
    reply.read_exact(&mut answer)?;
    Ok(answer[0])
}

/// `__enter-view <token> <arg0> <count> [NAME=VALUE...] <program> [args...]`:
/// wait until the keeper has placed this process, then become the command.
/// Returns the exit code and the one line that explains it.
pub fn enter_and_exec(args: &[OsString]) -> (i32, String) {
    use std::os::unix::process::CommandExt as _;
    let failed = |reason: &str| (126, format!("the command was not started: {reason}"));
    if let [refuse, reason] = args
        && refuse == REFUSE
    {
        return failed(&reason.to_string_lossy());
    }
    let [token, arg0, count, rest @ ..] = args else {
        return failed("invalid launch");
    };
    let Some((loader, [program, arguments @ ..])) = count
        .to_str()
        .and_then(|count| count.parse().ok())
        .and_then(|count| rest.split_at_checked(count))
    else {
        return failed("invalid launch");
    };
    match placed(Path::new(super::view::SHARED), &token.to_string_lossy()) {
        Ok(PLACED) => {}
        Ok(STOPPED) => {
            return (
                STOPPED_BEFORE_START,
                "the command was stopped before it started".into(),
            );
        }
        Ok(_) => return failed("the keeper could not track its processes"),
        Err(error) => return failed(&format!("{error:#}")),
    }
    let loader = loader.iter().filter_map(|setting| {
        let (name, value) = setting.to_str()?.split_once('=')?;
        Some((name.to_owned(), value.to_owned()))
    });
    let error = std::process::Command::new(program)
        .arg0(arg0)
        .args(arguments)
        .envs(loader)
        .exec();
    let code = if error.kind() == std::io::ErrorKind::NotFound {
        127
    } else {
        126
    };
    (code, format!("cannot run the command: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loader_settings_reach_only_the_command() {
        let params = json!({
            "processId": "p", "argv": ["sh", "-c", "x"], "arg0": "custom",
            "env": {"LD_PRELOAD": "/own.so", "A": "1"},
            "envPolicy": {"inherit": "all", "set": {"LD_PRELOAD": "/policy.so", "LD_DEBUG": "x"}},
        });
        let (launch, rest) = Launch::read(&params).unwrap();
        assert_eq!(launch.arg0, "custom");
        assert_eq!(launch.loader, ["LD_DEBUG=x", "LD_PRELOAD=/own.so"]);
        assert_eq!(rest["env"], json!({"A": "1"}));
        assert_eq!(rest["envPolicy"]["set"], json!({}));
    }

    #[test]
    fn a_start_that_cannot_be_placed_fails_instead_of_running() {
        let helper = Path::new("/keeper");
        for params in [
            json!({"argv": ["true", 1]}),
            json!({"argv": ["x".repeat(MAX_ARGV_BYTES + 1)]}),
            json!({"argv": []}),
        ] {
            assert!(Launch::read(&params).is_none());
            let refused = refused(&params, helper, "why");
            assert_eq!(
                refused["argv"],
                json!(["/keeper", ENTER_VIEW, REFUSE, "why"])
            );
        }
        let (code, line) = enter_and_exec(&["refuse".into(), "why".into()]);
        assert_eq!(
            (code, line.as_str()),
            (126, "the command was not started: why")
        );
        assert_eq!(enter_and_exec(&["a".into()]).0, 126);
        // Nobody serves this token.
        assert_eq!(
            enter_and_exec(&["t".into(), "a".into(), "0".into(), "true".into()]).0,
            126
        );
    }
}
