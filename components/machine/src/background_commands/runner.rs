//! Standalone per-job supervisor (`cowboy-machine __bg-runner --protocol 1 --spec <path>`).
//!
//! Runs as the main process inside `cowboy-background.slice/cowboy-bg-<id>.service`
//! (or a test harness), creates a delegated child `task/` sub-cgroup (using core
//! `cgroup.freeze` / `cgroup.kill` without writing `subtree_control` on the unit
//! root), spawns `__bg-init`, runs host-side `/proc/<pid>` verification before
//! sending `"G"`, streams bounded `256 KiB` head+tail output to `output/<id>.out`,
//! enforces the independent monotonic `deadline_ms` TTL, writes `results/<id>.json`
//! atomically, and cleans up the per-job disk scratch directory.

#[cfg(target_os = "linux")]
use crate::failure_signals::{observe_standalone, observed_standalone};
#[cfg(target_os = "linux")]
use signal_codes::SignalCode;
#[cfg(target_os = "linux")]
use std::collections::BTreeSet;
#[cfg(target_os = "linux")]
use std::fs::File;
#[cfg(target_os = "linux")]
use std::fs::{self, OpenOptions};
#[cfg(target_os = "linux")]
use std::io::Read as _;
use std::io::Write as _;
#[cfg(target_os = "linux")]
use std::os::fd::{AsRawFd as _, OwnedFd};
#[cfg(target_os = "linux")]
use std::path::{Path, PathBuf};
#[cfg(target_os = "linux")]
use std::process::{Command, Stdio};
#[cfg(target_os = "linux")]
use std::sync::Arc;
#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "linux")]
use std::time::Instant;
#[cfg(target_os = "linux")]
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[cfg(target_os = "linux")]
use anyhow::{Context as _, Result, ensure};

#[cfg(target_os = "linux")]
use super::init::StateMask;
#[cfg(target_os = "linux")]
use super::init::{BG_INIT_SUBCOMMAND, ChildExitStatus};
#[cfg(target_os = "linux")]
use super::storage::{
    BoundedOutput, RunnerResultV1, RunnerSpecV1, SCHEMA_VERSION, ensure_private_dir, sanitize_str,
    write_atomic_bytes, write_atomic_json,
};
#[cfg(target_os = "linux")]
use super::verify::{VerifyExpectations, verify_pre_exec};
#[cfg(target_os = "linux")]
use crate::machine_protocol::background_command::TerminalStatus;

/// Internal hidden subcommand launched inside `cowboy-bg-<id>.service`.
pub const BG_RUNNER_SUBCOMMAND: &str = "__bg-runner";
/// Supported `--protocol` version between `Manager` and `--bg-runner`.
pub const RUNNER_PROTOCOL_VERSION: u32 = 1;
/// Graceful SIGTERM window before freezing and SIGKILLing `task/`.
#[cfg(target_os = "linux")]
const STOP_GRACE: Duration = Duration::from_secs(5);
/// Maximum wait for host-side pre-exec readiness handshake.
#[cfg(target_os = "linux")]
const PRE_EXEC_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Interval for flushing live bounded output to `output/<id>.out`.
#[cfg(target_os = "linux")]
const OUTPUT_FLUSH_INTERVAL: Duration = Duration::from_millis(500);

#[cfg(target_os = "linux")]
fn unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// Entry point invoked from `cowboy-machine.rs` before starting Tokio.
#[cfg(target_os = "linux")]
pub fn run_from_args(args: &[std::ffi::OsString]) -> i32 {
    match run_inner(args) {
        Ok(()) => 0,
        Err(err) => {
            let _ = writeln!(std::io::stderr(), "cowboy __bg-runner failed: {err:#}");
            1
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub fn run_from_args(_args: &[std::ffi::OsString]) -> i32 {
    let _ = writeln!(
        std::io::stderr(),
        "cowboy __bg-runner is only supported on Linux"
    );
    1
}

#[cfg(target_os = "linux")]
fn run_inner(args: &[std::ffi::OsString]) -> Result<()> {
    let mut spec_path: Option<PathBuf> = None;
    let mut protocol: Option<u32> = None;
    let mut idx = 0;
    while idx < args.len() {
        let key = args[idx].to_str().unwrap_or("");
        let mut next = || -> Result<&std::ffi::OsString> {
            idx += 1;
            args.get(idx)
                .ok_or_else(|| anyhow::anyhow!("missing value for {key}"))
        };
        match key {
            "--spec" => spec_path = Some(PathBuf::from(next()?)),
            "--protocol" => protocol = Some(next()?.to_string_lossy().parse()?),
            other => anyhow::bail!("unknown __bg-runner flag {other}"),
        }
        idx += 1;
    }
    let protocol = protocol.context("missing --protocol")?;
    ensure!(
        protocol == RUNNER_PROTOCOL_VERSION,
        "unsupported __bg-runner protocol {protocol}"
    );
    let spec_path = spec_path.context("missing --spec")?;
    let spec_bytes = fs::read(&spec_path).context("reading RunnerSpecV1")?;
    let spec: RunnerSpecV1 = serde_json::from_slice(&spec_bytes).context("parsing RunnerSpecV1")?;
    ensure!(
        spec.schema == SCHEMA_VERSION,
        "unsupported RunnerSpec schema {}",
        spec.schema
    );

    let log_directory = crate::logs::directory(&spec.state_dir);
    let result = execute_spec(&spec, &spec_path);
    match result {
        Ok(res) => {
            observed_standalone(
                write_atomic_json(&spec.result_path, &res),
                SignalCode::CowboyBackgroundCommandPersistenceFailed,
                "runner_result",
                &log_directory,
            )
            .context("writing RunnerResultV1")?;
            Ok(())
        }
        Err(err) => {
            let failed = RunnerResultV1 {
                schema: SCHEMA_VERSION,
                command_id: spec.command_id.clone(),
                session_id: spec.session_id.clone(),
                status: TerminalStatus::Failed,
                exit_code: None,
                reason: Some(sanitize_str(&format!("{err:#}"))),
                cleanup_confirmed: true,
                output_tail: String::new(),
                output_total_bytes: 0,
                output_truncated: false,
                finished_at_ms: unix_ms(),
            };
            observe_standalone(
                write_atomic_json(&spec.result_path, &failed),
                SignalCode::CowboyBackgroundCommandPersistenceFailed,
                "runner_result",
                &log_directory,
            );
            Err(err)
        }
    }
}

/// Delegated child `task/` sub-cgroup inside the unit's own cgroup root.
/// Uses ONLY core cgroup v2 files (`cgroup.procs`, `cgroup.freeze`, `cgroup.kill`)
/// and NEVER writes `subtree_control` on the unit root (avoiding EBUSY).
#[cfg(target_os = "linux")]
struct TaskCgroup {
    dir: PathBuf,
    suffix: String,
    inode: u64,
}

#[cfg(target_os = "linux")]
impl TaskCgroup {
    fn create(spec: &RunnerSpecV1) -> Result<Option<Self>> {
        use std::os::unix::fs::MetadataExt as _;

        let root = if let Some(explicit) = &spec.test_cgroup_root {
            explicit.clone()
        } else {
            let Some(own) = current_cgroup_dir()? else {
                return Ok(None);
            };
            own
        };
        let in_bg_unit = root.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
            (n.starts_with("cowboy-bg-") || n.starts_with("cowboy-wf-")) && n.ends_with(".service")
        });
        let sub_name = if in_bg_unit {
            "task".to_owned()
        } else {
            format!("task-{}", spec.command_id)
        };
        let task_dir = root.join(sub_name);
        if let Err(err) = fs::create_dir(&task_dir)
            && err.kind() != std::io::ErrorKind::AlreadyExists
        {
            // Production `cowboy-bg-*.service` units have `Delegate=yes` and
            // MUST fail closed if `task/` cannot be created; only non-delegated
            // cargo test environments without `test_cgroup_root` may skip it.
            if in_bg_unit || spec.test_cgroup_root.is_some() {
                return Err(err).context("creating delegated task/ sub-cgroup");
            }
            return Ok(None);
        }
        let meta = fs::symlink_metadata(&task_dir).context("stat task/ sub-cgroup")?;
        let suffix = task_dir
            .strip_prefix("/sys/fs/cgroup")
            .map(|rel| format!("/{}", rel.to_string_lossy().trim_start_matches('/')))
            .unwrap_or_else(|_| "/task".to_owned());
        Ok(Some(Self {
            dir: task_dir,
            suffix,
            inode: meta.ino(),
        }))
    }

    fn verify_inode(&self) -> Result<()> {
        use std::os::unix::fs::MetadataExt as _;
        let meta = fs::symlink_metadata(&self.dir)?;
        ensure!(meta.ino() == self.inode, "task/ cgroup inode changed");
        Ok(())
    }

    fn procs_path(&self) -> PathBuf {
        self.dir.join("cgroup.procs")
    }

    /// Freeze ONLY `task/`, send `SIGTERM` to PID 1, wait grace, then re-freeze
    /// + `cgroup.kill` (or `SIGKILL` all PIDs), drain `cgroup.procs`, and `rmdir`.
    fn stop_and_remove(&self, pid1_host: i32, grace: Duration) -> bool {
        if self.verify_inode().is_err() {
            return !self.dir.exists();
        }
        if grace > Duration::ZERO && pid1_host > 0 {
            let _ = self.set_freeze(true);
            let _ = self.wait_frozen(Duration::from_millis(500));
            // SAFETY: sending SIGTERM to verified child PID-1 init.
            #[allow(unsafe_code)]
            let _ = unsafe { libc::kill(pid1_host, libc::SIGTERM) };
            let _ = self.set_freeze(false);
            let deadline = Instant::now() + grace;
            while Instant::now() < deadline {
                if self.is_empty() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        let _ = self.set_freeze(true);
        let _ = self.wait_frozen(Duration::from_millis(500));
        // Prefer atomic `cgroup.kill` (Linux 5.14+); fallback to SIGKILLing each PID.
        if fs::write(self.dir.join("cgroup.kill"), "1\n").is_err()
            && let Ok(procs) = fs::read_to_string(self.procs_path())
        {
            for line in procs.lines() {
                if let Ok(pid) = line.trim().parse::<i32>()
                    && pid > 0
                {
                    #[allow(unsafe_code)]
                    let _ = unsafe { libc::kill(pid, libc::SIGKILL) };
                }
            }
        }
        let _ = self.set_freeze(false);
        let drain_deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < drain_deadline {
            if self.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        if self.verify_inode().is_err() {
            return !self.dir.exists();
        }
        match fs::remove_dir(&self.dir) {
            Ok(()) => true,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => true,
            Err(_) => false,
        }
    }

    fn set_freeze(&self, freeze: bool) -> std::io::Result<()> {
        fs::write(
            self.dir.join("cgroup.freeze"),
            if freeze { "1\n" } else { "0\n" },
        )
    }

    fn wait_frozen(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if let Ok(events) = fs::read_to_string(self.dir.join("cgroup.events"))
                && events.lines().any(|l| l.trim() == "frozen 1")
            {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    fn is_empty(&self) -> bool {
        fs::read_to_string(self.procs_path())
            .map(|text| text.trim().is_empty())
            .unwrap_or(true)
    }
}

#[cfg(target_os = "linux")]
fn current_cgroup_dir() -> Result<Option<PathBuf>> {
    let text = fs::read_to_string("/proc/self/cgroup").context("reading /proc/self/cgroup")?;
    for line in text.lines() {
        if let Some(rel) = line.strip_prefix("0::") {
            let trimmed = rel.trim().trim_start_matches('/');
            let full = Path::new("/sys/fs/cgroup").join(trimmed);
            if full.is_dir() {
                return Ok(Some(full));
            }
        }
    }
    Ok(None)
}

#[cfg(target_os = "linux")]
fn ensure_gate_slots_dir(path: &Path) -> Result<()> {
    use std::os::unix::fs::MetadataExt as _;
    let uid = rustix::process::getuid().as_raw();
    if path.exists() {
        let meta = fs::symlink_metadata(path)
            .with_context(|| format!("stat gate_slots_dir {}", path.display()))?;
        ensure!(
            meta.file_type().is_dir() && !meta.file_type().is_symlink(),
            "gate_slots_dir {} must be a real directory",
            path.display()
        );
        ensure!(
            meta.uid() == uid,
            "gate_slots_dir {} owned by uid {} != {uid}",
            path.display(),
            meta.uid()
        );
        return Ok(());
    }
    ensure_private_dir(path)
}

/// Core execution engine callable both from `--bg-runner` CLI and directly from
/// Linux integration tests.
#[cfg(target_os = "linux")]
pub fn execute_spec(spec: &RunnerSpecV1, spec_path: &Path) -> Result<RunnerResultV1> {
    use super::raw;

    let log_directory = crate::logs::directory(&spec.state_dir);
    let state_mask = StateMask::for_spec(spec)?;
    ensure_gate_slots_dir(&spec.gate_slots_dir)?;
    let scratch_tmp = spec
        .machine_tmpdir
        .join("cowboy-bg-tmp")
        .join(&spec.command_id);
    ensure_private_dir(&scratch_tmp)?;
    let _scratch_guard = ScratchDirGuard(scratch_tmp.clone());

    let task_cgroup = TaskCgroup::create(spec)?;

    let (pid_r, pid_w) = raw::pipe_cloexec()?;
    let (ready_r, ready_w) = raw::pipe_cloexec()?;
    let (go_r, go_w) = raw::pipe_cloexec()?;
    let (status_r, status_w) = raw::pipe_cloexec()?;
    let (out_r, out_w) = raw::pipe_cloexec()?;
    let evidence = super::evidence::Pipe::open(&log_directory);

    raw::clear_cloexec(pid_w.as_raw_fd())?;
    raw::clear_cloexec(ready_w.as_raw_fd())?;
    raw::clear_cloexec(go_r.as_raw_fd())?;
    raw::clear_cloexec(status_w.as_raw_fd())?;

    let self_exe = std::env::current_exe().context("resolving current_exe for __bg-init")?;
    let mut cmd = Command::new(&self_exe);
    cmd.arg(BG_INIT_SUBCOMMAND)
        .arg("--spec")
        .arg(spec_path)
        .arg("--scratch-tmp")
        .arg(&scratch_tmp)
        .arg("--pid-fd")
        .arg(pid_w.as_raw_fd().to_string())
        .arg("--ready-fd")
        .arg(ready_w.as_raw_fd().to_string())
        .arg("--go-fd")
        .arg(go_r.as_raw_fd().to_string())
        .arg("--status-fd")
        .arg(status_w.as_raw_fd().to_string());
    if let Some(cg) = &task_cgroup {
        cmd.arg("--cgroup-procs").arg(cg.procs_path());
    }
    if let Some(pipe) = &evidence {
        cmd.arg("--evidence-fd")
            .arg(pipe.write.as_raw_fd().to_string());
    }

    let out_w_dup = out_w.try_clone().context("cloning merged output pipe")?;
    // Release binaries compile in jemalloc `background_thread:true`, which
    // spawns an allocator thread before `main()`. Linux rejects
    // `unshare(CLONE_NEWUSER)` with EINVAL when `/proc/self/status` has >1
    // thread, so force single-threaded startup for `__bg-init`. PID-2 execve
    // uses an explicit `envp` from `spec.environment`, so this never leaks.
    cmd.env("_RJEM_MALLOC_CONF", "background_thread:false")
        .env("MALLOC_CONF", "background_thread:false")
        .stdin(Stdio::null())
        .stdout(Stdio::from(out_w))
        .stderr(Stdio::from(out_w_dup));

    let mut helper = cmd.spawn().context("spawning __bg-init")?;
    // Drop `cmd` immediately so the parent closes its copies of the stdout/stderr
    // write-end FDs (`out_w` / `out_w_dup`); otherwise `drain_output` never sees EOF!
    drop(cmd);
    drop(pid_w);
    drop(ready_w);
    drop(go_r);
    drop(status_w);
    let evidence = evidence.map(super::evidence::Pipe::close_writer);

    // Read PID 1's host PID and wait for `"R"` readiness signal.
    let pid1_host = match read_pid_and_ready(pid_r, ready_r) {
        Ok(pid) => pid,
        Err(err) => {
            drop(go_w);
            let _ = cleanup_child(task_cgroup.as_ref(), 0, &mut helper, Duration::ZERO);
            let detail = drain_handshake_stderr(out_r);
            if detail.is_empty() {
                return Err(err);
            }
            return Err(err.context(format!("__bg-init stderr: {detail}")));
        }
    };

    let verify_res = verify_pre_exec_with_pipes(
        pid1_host,
        task_cgroup.as_ref().map(|c| c.suffix.as_str()),
        spec,
        state_mask.as_ref(),
        evidence.as_ref().map(super::evidence::Reader::expected),
    );

    let verified_path = spec.result_path.with_extension("verified");
    if let Err(err) = verify_res {
        // Deny execve by closing go_w without sending `"G"`, and publish
        // verification failure so `Manager::handle_start` refuses synchronously.
        observe_standalone(
            write_atomic_bytes(&verified_path, format!("err:{err:#}").as_bytes()),
            SignalCode::CowboyBackgroundCommandPersistenceFailed,
            "runner_file",
            &log_directory,
        );
        drop(go_w);
        let cleaned = cleanup_child(task_cgroup.as_ref(), pid1_host, &mut helper, Duration::ZERO);
        let _ = cleaned;
        return Err(err.context("containment_verification_failed"));
    }

    // Publish verified pre-exec gate marker before releasing PID 1.
    observe_standalone(
        write_atomic_bytes(&verified_path, b"ok"),
        SignalCode::CowboyBackgroundCommandPersistenceFailed,
        "runner_file",
        &log_directory,
    );

    // Release PID 1 to spawn PID-2 shell.
    release_go(go_w, task_cgroup.as_ref(), &mut helper)?;

    Ok(supervise_until_terminal(
        spec,
        task_cgroup.as_ref(),
        pid1_host,
        &mut helper,
        out_r,
        status_r,
    ))
}

#[cfg(target_os = "linux")]
fn release_go(
    go_w: OwnedFd,
    task_cgroup: Option<&TaskCgroup>,
    helper: &mut std::process::Child,
) -> Result<()> {
    let mut go_file = File::from(go_w);
    if let Err(error) = go_file.write_all(b"G") {
        // No token was sent. Closing this unique write end denies execution
        // and wakes a waiting init. Drain the owned task cgroup/reap the
        // helper, without signalling a PID which may already be recycled.
        drop(go_file);
        let _ = cleanup_child(task_cgroup, 0, helper, Duration::ZERO);
        return Err(error).context("sending go token");
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn supervise_until_terminal(
    spec: &RunnerSpecV1,
    task_cgroup: Option<&TaskCgroup>,
    pid1_host: i32,
    helper: &mut std::process::Child,
    out_r: OwnedFd,
    status_r: OwnedFd,
) -> RunnerResultV1 {
    // Track runner SIGTERM (e.g., `systemctl --user stop cowboy-bg-<id>.service`).
    let stop_requested = Arc::new(AtomicBool::new(false));
    install_runner_sigterm_flag(&stop_requested);

    // Drain merged stdout+stderr on a dedicated reader thread into BoundedOutput + output file.
    let output_path = spec.output_path.clone();
    let reader_handle = std::thread::spawn(move || drain_output(out_r, &output_path));

    // Wait for status pipe (exact PID-2 exit) OR deadline OR stop_requested.
    let status_file = File::from(status_r);
    let (exit_rx, status_thread) = spawn_status_reader(status_file);

    let now = unix_ms();
    let ttl_ms = spec.deadline_ms.saturating_sub(now).max(0) as u64;
    let deadline = Instant::now() + Duration::from_millis(ttl_ms);

    let terminal_status: TerminalStatus;
    let mut exit_code: Option<i32> = None;
    let mut reason: Option<String> = None;
    let cleanup_confirmed: bool;

    let mut lease_check_ticks: u32 = 0;
    loop {
        if let Ok(maybe_exit) = exit_rx.try_recv() {
            match maybe_exit {
                Some(child_exit) => {
                    exit_code = child_exit.exit_code;
                    terminal_status = if child_exit.exit_code == Some(0) {
                        TerminalStatus::Completed
                    } else {
                        TerminalStatus::Failed
                    };
                    if let Some(sig) = child_exit.signal {
                        reason = Some(format!("killed by signal {sig}"));
                    }
                }
                None => {
                    terminal_status = TerminalStatus::Interrupted;
                    reason = Some("child exited without status report".to_owned());
                }
            }
            // PID 1 has already exited/been reaped; never SIGTERM a potentially
            // recycled host PID. `cgroup.kill` on `task/` still drains descendants.
            cleanup_confirmed = cleanup_child(task_cgroup, 0, helper, Duration::ZERO);
            break;
        }
        if stop_requested.load(Ordering::Acquire) {
            terminal_status = TerminalStatus::Stopped;
            reason = Some("stopped".to_owned());
            cleanup_confirmed = cleanup_child(task_cgroup, pid1_host, helper, STOP_GRACE);
            break;
        }
        if Instant::now() >= deadline {
            terminal_status = TerminalStatus::Expired;
            reason = Some("timeout_expired".to_owned());
            cleanup_confirmed = cleanup_child(task_cgroup, pid1_host, helper, STOP_GRACE);
            break;
        }
        if let Some(lease_path) = &spec.lease_file {
            lease_check_ticks = lease_check_ticks.wrapping_add(1);
            if lease_check_ticks.is_multiple_of(20) && !lease_is_valid(lease_path) {
                terminal_status = TerminalStatus::Expired;
                reason = Some("lease_expired".to_owned());
                cleanup_confirmed = cleanup_child(task_cgroup, pid1_host, helper, STOP_GRACE);
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let _ = status_thread.join();
    let bounded = reader_handle.join().unwrap_or_default();

    // Final atomic flush of bounded output file.
    let rendered = bounded.render();
    observe_standalone(
        write_atomic_bytes(&spec.output_path, rendered.as_bytes()),
        SignalCode::CowboyBackgroundCommandPersistenceFailed,
        "runner_file",
        &crate::logs::directory(&spec.state_dir),
    );

    RunnerResultV1 {
        schema: SCHEMA_VERSION,
        command_id: spec.command_id.clone(),
        session_id: spec.session_id.clone(),
        status: terminal_status,
        exit_code,
        reason,
        cleanup_confirmed,
        output_tail: bounded.tail_preview(),
        output_total_bytes: bounded.total_bytes(),
        output_truncated: bounded.truncated(),
        finished_at_ms: unix_ms(),
    }
}

#[cfg(target_os = "linux")]
fn verify_pre_exec_with_pipes(
    pid1_host: i32,
    expected_cgroup_suffix: Option<&str>,
    spec: &RunnerSpecV1,
    state_mask: Option<&StateMask>,
    evidence: Option<(std::os::fd::RawFd, &Path)>,
) -> Result<()> {
    ensure!(
        StateMask::for_spec(spec)?.as_ref() == state_mask,
        "state_dir mask plan changed before containment verification"
    );
    let uid = rustix::process::getuid().as_raw();
    // Inspect `/proc/<pid1_host>/fd` allowing stdio (0,1,2) plus the 2-3 pipe FDs
    // (go_fd, status_fd, and optionally ready_fd if still closing). Every FD > 2
    // MUST be a pipe (`pipe:[...]`), NEVER a regular file, directory, or socket!
    // The one extra evidence pipe must be the exact runner-created inode.
    let fd_dir = PathBuf::from(format!("/proc/{pid1_host}/fd"));
    let mut allowed_fds = BTreeSet::from([0, 1, 2]);
    let mut pipe_count = 0usize;
    for entry in fs::read_dir(&fd_dir).context("reading child /proc/<pid>/fd")? {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Ok(fd) = name.parse::<i32>() else {
            continue;
        };
        if fd <= 2 {
            continue;
        }
        let target = fs::read_link(entry.path()).unwrap_or_default();
        let target_str = target.to_string_lossy();
        ensure!(
            target_str.starts_with("pipe:["),
            "leaked non-pipe fd {fd} -> {target_str} in contained child"
        );
        if let Some((expected_fd, expected_pipe)) = evidence
            && fd == expected_fd
        {
            ensure!(
                target == expected_pipe,
                "init evidence pipe identity changed"
            );
            allowed_fds.insert(fd);
            continue;
        }
        pipe_count += 1;
        ensure!(
            pipe_count <= 3,
            "unexpected extra pipe fd {fd} in contained child"
        );
        allowed_fds.insert(fd);
    }

    let extra_ro_targets: Vec<PathBuf> = spec
        .extra_ro_mounts
        .iter()
        .map(|m| m.target_dir.clone())
        .collect();
    verify_pre_exec(&VerifyExpectations {
        pid: pid1_host,
        expected_cgroup_suffix,
        expected_cwd: &spec.cwd,
        state_dir: state_mask.map(|mask| mask.state_dir.as_path()),
        passthrough_paths: state_mask.map_or(&[], |mask| mask.passthroughs.as_slice()),
        gate_slots_target: Path::new("/tmp/cowboy-gate-slots"),
        extra_ro_mounts: &extra_ro_targets,
        external_sockets: &spec.external_sockets,
        allowed_fds,
        uid,
    })
}

#[cfg(target_os = "linux")]
fn read_pid_and_ready(pid_r: OwnedFd, ready_r: OwnedFd) -> Result<i32> {
    let mut pid_file = File::from(pid_r);
    let mut ready_file = File::from(ready_r);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let res = (|| -> Result<i32> {
            let mut pid_buf = [0u8; 4];
            pid_file
                .read_exact(&mut pid_buf)
                .context("reading PID-1 host pid")?;
            let pid = i32::from_le_bytes(pid_buf);
            let mut ready = [0u8; 1];
            ready_file
                .read_exact(&mut ready)
                .context("reading ready byte from PID-1 init")?;
            ensure!(ready[0] == b'R', "unexpected ready byte {:?}", ready[0]);
            Ok(pid)
        })();
        let _ = tx.send(res);
    });
    rx.recv_timeout(PRE_EXEC_HANDSHAKE_TIMEOUT)
        .map_err(|_| anyhow::anyhow!("timed out waiting for __bg-init pre-exec handshake"))?
}

#[cfg(target_os = "linux")]
fn drain_handshake_stderr(out_r: OwnedFd) -> String {
    let mut reader = File::from(out_r).take(4096);
    let mut buf = Vec::new();
    let _ = reader.read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).trim().to_owned()
}

#[cfg(target_os = "linux")]
fn spawn_status_reader(
    mut status_file: File,
) -> (
    std::sync::mpsc::Receiver<Option<ChildExitStatus>>,
    std::thread::JoinHandle<()>,
) {
    let (tx, rx) = std::sync::mpsc::channel();
    let handle = std::thread::spawn(move || {
        let mut buf = String::new();
        let _ = status_file.read_to_string(&mut buf);
        let parsed = buf
            .lines()
            .find(|l| !l.trim().is_empty())
            .and_then(|l| serde_json::from_str::<ChildExitStatus>(l).ok());
        let _ = tx.send(parsed);
    });
    (rx, handle)
}

#[cfg(target_os = "linux")]
fn drain_output(out_r: OwnedFd, output_path: &Path) -> BoundedOutput {
    let mut reader = File::from(out_r);
    let mut bounded = BoundedOutput::default();
    let mut buf = [0u8; 8192];
    let mut last_flush = Instant::now();
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                bounded.push(&buf[..n]);
                if last_flush.elapsed() >= OUTPUT_FLUSH_INTERVAL {
                    let rendered = bounded.render();
                    let _ = write_live_output(output_path, rendered.as_bytes());
                    last_flush = Instant::now();
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    bounded
}

#[cfg(target_os = "linux")]
fn write_live_output(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut opts = OpenOptions::new();
    opts.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    f.write_all(bytes)?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn cleanup_child(
    task_cgroup: Option<&TaskCgroup>,
    pid1_host: i32,
    helper: &mut std::process::Child,
    grace: Duration,
) -> bool {
    let cgroup_ok = if let Some(cg) = task_cgroup {
        cg.stop_and_remove(pid1_host, grace)
    } else {
        if pid1_host > 0 {
            if grace > Duration::ZERO {
                #[allow(unsafe_code)]
                let _ = unsafe { libc::kill(pid1_host, libc::SIGTERM) };
                let end = Instant::now() + grace;
                while Instant::now() < end {
                    if let Ok(Some(_)) = helper.try_wait() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
            }
            #[allow(unsafe_code)]
            let _ = unsafe { libc::kill(pid1_host, libc::SIGKILL) };
        }
        let _ = helper.kill();
        true
    };
    let _ = helper.wait();
    cgroup_ok
}

#[cfg(target_os = "linux")]
struct ScratchDirGuard(PathBuf);

#[cfg(target_os = "linux")]
impl Drop for ScratchDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Fail-closed check: returns `true` ONLY when `lease_path` is readable, valid,
/// matches the current kernel boot ID, and has not expired on `CLOCK_MONOTONIC`.
#[cfg(target_os = "linux")]
pub(crate) fn lease_is_valid(lease_path: &Path) -> bool {
    let Ok(raw) = fs::read_to_string(lease_path) else {
        return false;
    };
    let Some((boot, deadline_str)) = raw.trim().split_once(':') else {
        return false;
    };
    let Ok(deadline_mono_ms) = deadline_str.parse::<u64>() else {
        return false;
    };
    if boot.is_empty() || boot != current_boot_id() {
        return false;
    }
    monotonic_now_ms() < deadline_mono_ms
}

#[cfg(target_os = "linux")]
fn current_boot_id() -> String {
    fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown-boot".to_owned())
}

#[allow(unsafe_code)]
#[cfg(target_os = "linux")]
fn monotonic_now_ms() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is a valid out-pointer to `libc::timespec`.
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    if rc != 0 || ts.tv_sec < 0 || ts.tv_nsec < 0 {
        return u64::MAX;
    }
    (ts.tv_sec as u64)
        .saturating_mul(1_000)
        .saturating_add((ts.tv_nsec as u64) / 1_000_000)
}

#[cfg(target_os = "linux")]
static STOP_FLAG_PTR: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn install_runner_sigterm_flag(flag: &Arc<AtomicBool>) {
    // Store leaked clone pointer for process-lifetime signal flag in standalone `__bg-runner`.
    let leaked = Box::into_raw(Box::new(Arc::clone(flag)));
    STOP_FLAG_PTR.store(leaked as usize, Ordering::Release);
    extern "C" fn on_sigterm(_sig: libc::c_int) {
        let ptr = STOP_FLAG_PTR.load(Ordering::Acquire) as *const Arc<AtomicBool>;
        if !ptr.is_null() {
            // SAFETY: `leaked` lives for the entire lifetime of `__bg-runner`.
            unsafe { (*ptr).store(true, Ordering::Release) };
        }
    }
    // SAFETY: installing a minimal async-signal-safe AtomicBool handler for SIGTERM/SIGINT.
    unsafe {
        libc::signal(libc::SIGTERM, on_sigterm as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, on_sigterm as *const () as libc::sighandler_t);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn go_token_write_failure_reaps_owned_helper() {
        let (read, write) = super::super::raw::pipe_cloexec().unwrap();
        drop(read);
        let mut helper = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let failed = release_go(write, None, &mut helper).is_err();
        let reaped = helper.try_wait().unwrap().is_some();
        if !reaped {
            helper.kill().unwrap();
            helper.wait().unwrap();
        }
        assert!(failed && reaped);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn monotonic_lease_fails_closed_on_missing_malformed_or_wrong_boot() {
    // Old serialized runner specifications can still supply a lease.
    let format_monotonic_lease_deadline = |ttl: u64| {
        format!(
            "{}:{}",
            current_boot_id(),
            monotonic_now_ms().saturating_add(ttl)
        )
    };

    let tmp = tempfile::tempdir().unwrap();
    let missing = tmp.path().join("missing");
    assert!(!lease_is_valid(&missing), "missing lease must fail closed");

    let malformed = tmp.path().join("malformed");
    fs::write(&malformed, "not-a-valid-lease\n").unwrap();
    assert!(
        !lease_is_valid(&malformed),
        "malformed lease must fail closed"
    );

    let wrong_boot = tmp.path().join("wrong_boot");
    fs::write(
        &wrong_boot,
        "00000000-0000-0000-0000-000000000000:999999999999\n",
    )
    .unwrap();
    assert!(
        !lease_is_valid(&wrong_boot),
        "wrong boot_id must fail closed"
    );

    let expired = tmp.path().join("expired");
    fs::write(&expired, format_monotonic_lease_deadline(0)).unwrap();
    assert!(
        !lease_is_valid(&expired),
        "expired monotonic lease must fail closed"
    );

    let valid = tmp.path().join("valid");
    fs::write(&valid, format_monotonic_lease_deadline(60_000)).unwrap();
    assert!(
        lease_is_valid(&valid),
        "fresh monotonic lease must be valid"
    );
}
