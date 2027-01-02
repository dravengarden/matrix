//! Client for the independent run supervisor.
// Derived from the first-party Blitz supervisor; Apache-2.0 (see LICENSE-APACHE).
use crate::b64;
use crate::supervisor::{MAX_HORIZON, ToolClosure, monotonic_ns};
use clock::Instant;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::Duration;

/// Supervisor replies carry base64 of at most max_output; bound records.
const MAX_SUPERVISOR_REPLY: u64 = 24 << 20;
/// Time the supervisor may need beyond a run's deadline (cleanup windows).
const SUPERVISOR_SLACK: Duration = Duration::from_secs(6);

struct SupervisorLink {
    /// `None` once handed to a detached reaper.
    child: Option<Child>,
    /// `None` once the control channel has been closed for shutdown.
    requests: Option<SyncSender<String>>,
    replies: Receiver<Option<Vec<u8>>>,
    next_id: u64,
    broken: bool,
}

impl SupervisorLink {
    fn start(
        path: &Path,
        bwrap: &Path,
        run_root: &Path,
        pinned_tools: &[&Path],
    ) -> Result<Self, String> {
        let mut cmd = Command::new("systemd-run");
        if std::env::var_os("XDG_RUNTIME_DIR").is_none_or(|v| v.is_empty()) {
            let uid = rustix::process::geteuid().as_raw();
            let candidate = PathBuf::from(format!("/run/user/{uid}"));
            if candidate.join("bus").exists() {
                cmd.env("XDG_RUNTIME_DIR", candidate);
            }
        }
        cmd.args([
            "--user",
            "--scope",
            "--quiet",
            "-p",
            "Delegate=yes",
            "--slice=blitz.slice",
            "--",
        ])
        .arg(path)
        .arg("--bwrap")
        .arg(bwrap)
        .arg("--run-root")
        .arg(run_root);
        for tool in pinned_tools {
            cmd.arg("--tool").arg(tool);
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("supervisor_spawn: {e}"))?;
        let mut input = child.stdin.take().ok_or("supervisor_stdin")?;
        let output = child.stdout.take().ok_or("supervisor_stdout")?;
        let (requests, rx) = mpsc::sync_channel::<String>(4);
        std::thread::spawn(move || {
            for r in rx {
                if writeln!(input, "{r}").and_then(|_| input.flush()).is_err() {
                    break;
                }
            }
        });
        // At most one reply is ever queued; the reader blocks otherwise.
        let (tx, replies) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let mut reader = BufReader::new(output);
            loop {
                let mut line = Vec::new();
                match (&mut reader)
                    .take(MAX_SUPERVISOR_REPLY)
                    .read_until(b'\n', &mut line)
                {
                    Ok(n) if n > 0 && line.last() == Some(&b'\n') => {
                        if tx.send(Some(line)).is_err() {
                            break;
                        }
                    }
                    _ => {
                        let _ = tx.send(None);
                        break;
                    }
                }
            }
        });
        Ok(Self {
            child: Some(child),
            requests: Some(requests),
            replies,
            next_id: 0,
            broken: false,
        })
    }

    /// Close the control channel and reap the supervisor on a detached
    /// thread. It is never killed: it owns the launchers and run groups it
    /// retained, and on EOF it finishes their cleanup and exits by itself.
    fn detach(&mut self) {
        self.requests = None;
        if let Some(mut child) = self.child.take() {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
    }

    fn lose(&mut self) -> Value {
        self.broken = true;
        self.detach();
        json!({"verdict": "supervisor_lost"})
    }

    /// Receive one reply; `id` must match when given. Anything malformed,
    /// late or uncorrelated permanently closes the link.
    fn recv(&mut self, timeout: Duration, id: Option<u64>) -> Value {
        self.recv_cancellable(timeout, id, None)
    }

    /// Receive one reply while forwarding cooperative cancellation to the
    /// supervisor so it terminates and reaps the active run group early.
    fn recv_cancellable(
        &mut self,
        timeout: Duration,
        id: Option<u64>,
        cancel: Option<&AtomicBool>,
    ) -> Value {
        let Some(flag) = cancel else {
            return match clock::recv_timeout(&self.replies, timeout) {
                Ok(Some(line)) => match serde_json::from_slice::<Value>(&line) {
                    Ok(v) if id.is_none_or(|i| v["id"].as_u64() == Some(i)) => v,
                    _ => self.lose(),
                },
                _ => self.lose(),
            };
        };
        let until = Instant::now() + timeout;
        let mut sent_cancel = false;
        loop {
            if !sent_cancel && flag.load(Ordering::SeqCst) {
                sent_cancel = true;
                if let (Some(req_id), Some(requests)) = (id, &self.requests) {
                    let _ = requests.try_send(json!({"cancel": req_id}).to_string());
                }
            }
            let remaining = until.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return self.lose();
            }
            let step = remaining.min(Duration::from_millis(10));
            match clock::recv_timeout(&self.replies, step) {
                Ok(Some(line)) => {
                    return match serde_json::from_slice::<Value>(&line) {
                        Ok(v) if id.is_none_or(|i| v["id"].as_u64() == Some(i)) => v,
                        _ => self.lose(),
                    };
                }
                Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => return self.lose(),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

/// Decode base64 bytes from a supervisor verdict payload.
pub fn decode_base64(input: &str) -> Vec<u8> {
    b64::decode(input)
}

/// Parse `Seccomp:` and `Seccomp_filters:` from `/proc/self/status`; returns
/// `Some(count)` only when seccomp filter mode (2) is active.
pub fn seccomp_filter_count(status: &str) -> Option<u32> {
    crate::seccomp::filter_count(status)
}

/// Public low-level client to a dedicated `cowboy-sandbox-supervisor` instance running
/// inside its own delegated systemd cgroup scope. Intended for embedders
/// (such as Cowboy's CodeAct runtime) that compose `cowboy-sandbox-supervisor`'s
/// cgroup, seccomp, pinned-bwrap, and deadline-watchdog containment with a
/// custom host broker.
pub struct SupervisorClient {
    link: SupervisorLink,
}

impl SupervisorClient {
    /// Start a dedicated `cowboy-sandbox-supervisor` inside `blitz.slice` and wait for
    /// its `ready: true` self-check (delegated cgroup + `cgroup.kill` proof).
    pub fn start(
        supervisor: &Path,
        bwrap: &Path,
        run_root: &Path,
        pinned_tools: &[&Path],
    ) -> Result<Self, String> {
        let mut link = SupervisorLink::start(supervisor, bwrap, run_root, pinned_tools)?;
        let ready = link.recv(Duration::from_secs(15), None);
        if ready["ready"] != true {
            link.detach();
            return Err(format!("runtime_unavailable: {}", ready["error"]));
        }
        Ok(Self { link })
    }

    pub fn healthy(&self) -> bool {
        !self.link.broken && self.link.requests.is_some()
    }

    /// Execute one contained stage under the supervisor's delegated cgroup,
    /// seccomp-BPF filter, pinned bubblewrap, and absolute monotonic deadline.
    #[allow(clippy::too_many_arguments)]
    pub fn run_stage(
        &mut self,
        closure: &ToolClosure,
        binds: &[(PathBuf, &str)],
        cmd: &[String],
        stdin: &[u8],
        memory_bytes: u64,
        deadline_ns: u64,
        diagnostics: bool,
        cancel: Option<&AtomicBool>,
    ) -> Value {
        if self.link.broken {
            return json!({"verdict": "supervisor_lost"});
        }
        let now = monotonic_ns();
        let remaining = Duration::from_nanos(deadline_ns.saturating_sub(now));
        if remaining.is_zero() || remaining > MAX_HORIZON {
            return json!({"verdict": "deadline"});
        }
        let unique: BTreeSet<&PathBuf> = closure.ro.iter().collect();
        let mut all_binds: Vec<Value> = closure
            .binds
            .iter()
            .map(|(src, dst)| json!([src.display().to_string(), dst.display().to_string()]))
            .collect();
        all_binds.extend(
            binds
                .iter()
                .map(|(src, dst)| json!([src.display().to_string(), dst])),
        );
        let stage = json!({
            "ro": unique.iter().map(|m| m.display().to_string()).collect::<Vec<_>>(),
            "binds": all_binds,
            "command": cmd,
        });
        self.link.next_id += 1;
        let id = self.link.next_id;
        let req = json!({
            "id": id,
            "stage": stage,
            "stdin_b64": b64::encode(stdin),
            "limits": {
                "memory_bytes": memory_bytes,
                "pids": 64,
                "cpu_quota_us": 100_000,
                "cpu_period_us": 100_000,
                "deadline_ns": deadline_ns,
                "max_output": crate::supervisor::MAX_OUTPUT,
                "diagnostics": diagnostics,
            }
        });
        let Some(requests) = &self.link.requests else {
            return self.link.lose();
        };
        if requests.send(req.to_string()).is_err() {
            return self.link.lose();
        }
        self.link
            .recv_cancellable(remaining + SUPERVISOR_SLACK, Some(id), cancel)
    }
}

impl Drop for SupervisorClient {
    fn drop(&mut self) {
        self.link.detach();
    }
}
