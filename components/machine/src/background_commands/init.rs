//! Single-threaded `__bg-init` helper: unshares `user|mnt|cgroup|pid`, forks
//! minimal PID-1 init inside the new PID namespace, applies private `/tmp` +
//! shared `/tmp/cowboy-gate-slots` + sensitive-path masks, runs the host-side
//! pre-exec verification handshake, supervises `[shell, "-c", command]` as
//! PID 2, forwards `SIGTERM`/`SIGINT`/`SIGHUP`, reaps zombies, and reports
//! exact exit status over a status pipe.

#[cfg(target_os = "linux")]
use super::evidence::{InitPhase, observe_init};
use std::io::Write as _;
use std::path::Path;
#[cfg(target_os = "linux")]
use std::ffi::CString;
#[cfg(target_os = "linux")]
use std::fs::{self, File};
#[cfg(target_os = "linux")]
use std::io::Read as _;
#[cfg(target_os = "linux")]
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd, RawFd};
#[cfg(target_os = "linux")]
use std::path::PathBuf;

#[cfg(target_os = "linux")]
use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};

#[cfg(target_os = "linux")]
use super::storage::{RunnerSpecV1, SCHEMA_VERSION};

/// Runtime directories of the Machine, masked in every background command.
pub const RUNTIME_DIRECTORIES: [&str; 2] = ["/run/matrix", "/run/cowboy"];

/// Internal hidden subcommand executed by `--bg-runner`.
pub const BG_INIT_SUBCOMMAND: &str = "__bg-init";

/// Exact exit report sent by PID 1 to `--bg-runner` over `status_fd`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildExitStatus {
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
}

/// Mask plan in host coordinates, shared by PID 1 and the host verifier.
/// Linux mountinfo uses resolved paths, not the CLI's spelling of state_dir.
#[cfg(target_os = "linux")]
#[derive(Debug, PartialEq, Eq)]
pub(super) struct StateMask {
    pub state_dir: PathBuf,
    pub passthroughs: Vec<PathBuf>,
}

#[cfg(target_os = "linux")]
impl StateMask {
    pub(super) fn resolve(
        state_dir: &Path,
        workspace_root: &Path,
        source_path: Option<&Path>,
    ) -> Result<Option<Self>> {
        // Normalize separators so a trailing slash cannot hide a dangling
        // final symlink from symlink_metadata.
        let state_dir = state_dir.components().collect::<PathBuf>();
        match state_dir.symlink_metadata() {
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                // Standalone runner harnesses may have no state directory.
                // Only permit a genuinely absent leaf, not a dangling link
                // or an unresolvable ancestor.
                state_dir
                    .parent()
                    .context("state_dir has no parent")?
                    .canonicalize()
                    .context("resolving state_dir parent")?;
                return Ok(None);
            }
            Err(err) => return Err(err).context("inspecting state_dir"),
        }
        let state_dir = state_dir.canonicalize().context("resolving state_dir")?;
        ensure!(state_dir.is_dir(), "state_dir is not a directory");
        if is_under(&state_dir, Path::new("/tmp")) {
            // A private /tmp already hides the entire host tree here. Test
            // this against the resolved path, never against a symlink alias.
            return Ok(None);
        }
        let worktrees_dir = state_dir.join("worktrees");
        let mut passthroughs = Vec::new();
        // Workspace and source paths were canonicalized during admission.
        for candidate in std::iter::once(workspace_root).chain(source_path) {
            if is_strict_descendant(candidate, &worktrees_dir)
                && !passthroughs.iter().any(|path| path == candidate)
            {
                ensure!(
                    candidate.canonicalize()? == candidate,
                    "state_dir worktree passthrough changed after admission"
                );
                passthroughs.push(candidate.to_path_buf());
            }
        }
        Ok(Some(Self {
            state_dir,
            passthroughs,
        }))
    }

    pub(super) fn for_spec(spec: &RunnerSpecV1) -> Result<Option<Self>> {
        Self::resolve(
            &spec.state_dir,
            &spec.workspace_root,
            spec.source_path.as_deref(),
        )
    }
}

/// Parse arguments and run `__bg-init` synchronously on a single thread.
#[cfg(target_os = "linux")]
pub fn run_from_args(args: &[std::ffi::OsString]) -> i32 {
    match run_inner(args) {
        Ok(code) => code,
        Err(err) => {
            let _ = writeln!(std::io::stderr(), "cowboy __bg-init failed: {err:#}");
            126
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub fn run_from_args(_args: &[std::ffi::OsString]) -> i32 {
    let _ = writeln!(
        std::io::stderr(),
        "cowboy __bg-init is only supported on Linux"
    );
    126
}

#[cfg(target_os = "linux")]
fn run_inner(args: &[std::ffi::OsString]) -> Result<i32> {
    use super::raw;

    let mut spec_path: Option<PathBuf> = None;
    let mut scratch_tmp: Option<PathBuf> = None;
    let mut cgroup_procs: Option<PathBuf> = None;
    let mut pid_fd: Option<RawFd> = None;
    let mut ready_fd: Option<RawFd> = None;
    let mut go_fd: Option<RawFd> = None;
    let mut status_fd: Option<RawFd> = None;
    let mut evidence_fd: Option<RawFd> = None;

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
            "--scratch-tmp" => scratch_tmp = Some(PathBuf::from(next()?)),
            "--cgroup-procs" => cgroup_procs = Some(PathBuf::from(next()?)),
            "--pid-fd" => pid_fd = Some(next()?.to_string_lossy().parse()?),
            "--ready-fd" => ready_fd = Some(next()?.to_string_lossy().parse()?),
            "--go-fd" => go_fd = Some(next()?.to_string_lossy().parse()?),
            "--status-fd" => status_fd = Some(next()?.to_string_lossy().parse()?),
            "--evidence-fd" => evidence_fd = Some(next()?.to_string_lossy().parse()?),
            other => anyhow::bail!("unknown __bg-init flag {other}"),
        }
        idx += 1;
    }

    let spec_path = spec_path.context("missing --spec")?;
    let scratch_tmp = scratch_tmp.context("missing --scratch-tmp")?;
    let pid_fd = pid_fd.context("missing --pid-fd")?;
    let ready_fd = ready_fd.context("missing --ready-fd")?;
    let go_fd = go_fd.context("missing --go-fd")?;
    let status_fd = status_fd.context("missing --status-fd")?;
    let mut evidence = if let Some(fd) = evidence_fd {
        ensure!(
            fd > 2 && ![pid_fd, ready_fd, go_fd, status_fd].contains(&fd),
            "invalid init evidence descriptor"
        );
        let file = own_fd(fd);
        rustix::io::fcntl_setfd(&file, rustix::io::FdFlags::CLOEXEC)?;
        Some(file)
    } else {
        None
    };

    let spec_bytes = fs::read(&spec_path).context("reading RunnerSpecV1")?;
    let spec: RunnerSpecV1 = serde_json::from_slice(&spec_bytes).context("parsing RunnerSpecV1")?;
    ensure!(
        spec.schema == SCHEMA_VERSION,
        "unsupported RunnerSpec schema {}",
        spec.schema
    );

    // Join delegated `task/` sub-cgroup BEFORE unsharing cgroup namespace.
    if let Some(procs) = cgroup_procs {
        fs::write(&procs, format!("{}\n", std::process::id()))
            .with_context(|| format!("joining cgroup {}", procs.display()))?;
    }

    let uid = rustix::process::getuid().as_raw();
    let gid = rustix::process::getgid().as_raw();

    raw::prctl_set_child_subreaper().context("PR_SET_CHILD_SUBREAPER")?;
    raw::unshare_bg_namespaces().context("unshare(USER|NS|CGROUP|PID)")?;

    fs::write("/proc/self/setgroups", "deny\n").context("writing /proc/self/setgroups")?;
    fs::write("/proc/self/uid_map", format!("{uid} {uid} 1\n"))
        .context("writing /proc/self/uid_map")?;
    fs::write("/proc/self/gid_map", format!("{gid} {gid} 1\n"))
        .context("writing /proc/self/gid_map")?;

    match raw::fork().context("forking PID-1 init")? {
        raw::Fork::Parent(pid1) => {
            // Report PID 1's host PID to `--bg-runner`, then close inherited
            // child pipe ends so EOF reflects PID 1's lifetime.
            let mut pid_file = own_fd(pid_fd);
            observe_init(
                pid_file.write_all(&pid1.to_le_bytes()),
                InitPhase::Pid,
                &mut evidence,
            );
            drop(evidence);
            drop(pid_file);
            drop(own_fd(ready_fd));
            drop(own_fd(go_fd));
            drop(own_fd(status_fd));
            let _ = raw::waitpid_blocking(pid1);
            Ok(0)
        }
        raw::Fork::Child => {
            // We are PID 1 inside the new PID namespace.
            drop(own_fd(pid_fd));
            if let Err(err) = run_pid1(
                &spec,
                &scratch_tmp,
                uid,
                ready_fd,
                go_fd,
                status_fd,
                evidence,
            ) {
                let _ = writeln!(std::io::stderr(), "cowboy __bg-init pid1 failed: {err:#}");
                raw::exit_immediate(126);
            }
            raw::exit_immediate(0);
        }
    }
}

#[cfg(target_os = "linux")]
fn open_extra_ro_fds(mounts: &[super::storage::ExtraRoMount]) -> Result<Vec<(PathBuf, OwnedFd)>> {
    use super::raw;
    let mut out = Vec::with_capacity(mounts.len());
    for mount in mounts {
        ensure!(
            is_strict_descendant(&mount.target_dir, Path::new("/tmp")),
            "extra_ro_mount target {} must live under /tmp",
            mount.target_dir.display()
        );
        let fd = raw::open_opath_dir(&mount.host_dir)
            .with_context(|| format!("opening extra ro mount {}", mount.host_dir.display()))?;
        out.push((mount.target_dir.clone(), fd));
    }
    Ok(out)
}

#[cfg(target_os = "linux")]
fn mount_extra_ro_dirs(extra_ro_fds: Vec<(PathBuf, OwnedFd)>) -> Result<()> {
    use super::raw;
    for (target, fd) in &extra_ro_fds {
        fs::create_dir_all(target)
            .with_context(|| format!("creating extra ro mountpoint {}", target.display()))?;
        let fd_path = PathBuf::from(format!("/proc/self/fd/{}", fd.as_raw_fd()));
        raw::mount_bind(&fd_path, target, false)
            .with_context(|| format!("bind-mounting extra ro dir {}", target.display()))?;
        raw::remount_ro(target, true)
            .with_context(|| format!("remounting extra ro dir {} ro", target.display()))?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn mask_external_sockets(spec: &RunnerSpecV1, run_user: &Path) -> Result<()> {
    use super::raw;
    for sock in &spec.external_sockets {
        if !sock.exists() || sock.is_dir() {
            continue;
        }
        if is_under(sock, &spec.state_dir)
            || is_under(sock, run_user)
            || RUNTIME_DIRECTORIES
                .iter()
                .any(|runtime| is_under(sock, Path::new(runtime)))
            || is_under(sock, Path::new("/tmp"))
        {
            continue;
        }
        raw::mount_bind(Path::new("/dev/null"), sock, false)
            .with_context(|| format!("masking socket {}", sock.display()))?;
        raw::remount_ro(sock, true)
            .with_context(|| format!("remounting socket {} ro", sock.display()))?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn run_pid1(
    spec: &RunnerSpecV1,
    scratch_tmp: &Path,
    uid: u32,
    ready_fd: RawFd,
    go_fd: RawFd,
    status_fd: RawFd,
    mut evidence: Option<File>,
) -> Result<()> {
    use super::raw;

    // Resolve before private /tmp or any runtime mask can hide the alias.
    let state_mask = StateMask::for_spec(spec)?;
    raw::mount_private_root().context("MS_REC|MS_PRIVATE on /")?;
    raw::mount_proc().context("mounting fresh /proc")?;

    // Open O_PATH fds for gate slots and any extra read-only mounts BEFORE
    // overmounting `/tmp`, `/run/user/<uid>`, and `state_dir`.
    let gate_fd = raw::open_opath_dir(&spec.gate_slots_dir)
        .with_context(|| format!("opening gate slots {}", spec.gate_slots_dir.display()))?;
    let extra_ro_fds = open_extra_ro_fds(&spec.extra_ro_mounts)?;
    raw::mount_bind(scratch_tmp, Path::new("/tmp"), true).context("bind-mounting private /tmp")?;
    let private_gate = Path::new("/tmp/cowboy-gate-slots");
    fs::create_dir_all(private_gate).context("creating /tmp/cowboy-gate-slots in private /tmp")?;
    let gate_fd_path = PathBuf::from(format!("/proc/self/fd/{}", gate_fd.as_raw_fd()));
    raw::mount_bind(&gate_fd_path, private_gate, false)
        .context("bind-mounting host /tmp/cowboy-gate-slots")?;
    drop(gate_fd);

    // Mask both runtime namespaces throughout the transition.
    raw::mount_ro_tmpfs(Path::new("/sys/fs/cgroup")).context("masking /sys/fs/cgroup")?;
    let run_user = PathBuf::from(format!("/run/user/{uid}"));
    if run_user.exists() {
        raw::mount_ro_tmpfs(&run_user).context("masking /run/user/<uid>")?;
    }
    for runtime in RUNTIME_DIRECTORIES.map(Path::new) {
        if runtime.exists() {
            raw::mount_ro_tmpfs(runtime)
                .with_context(|| format!("masking {}", runtime.display()))?;
        }
    }

    // Mask `state_dir` (with single-leaf `state_dir/worktrees/<session>` passthrough if needed).
    if let Some(mask) = state_mask {
        mask_state_dir(&mask)?;
    }

    // Bind-mount any extra read-only dirs strictly read-only and drop FDs.
    mount_extra_ro_dirs(extra_ro_fds)?;

    // Mask configured external Machine sockets outside masked dirs.
    mask_external_sockets(spec, &run_user)?;

    // Strictly post-mask: close extra FDs, chdir into verified cwd, set NoNewPrivs.
    let mut keep = vec![0, 1, 2, ready_fd, go_fd, status_fd];
    if let Some(file) = &evidence {
        keep.push(file.as_raw_fd());
    }
    raw::close_fds_except(&keep).context("closing extra fds")?;
    std::env::set_current_dir(&spec.cwd)
        .with_context(|| format!("chdir {}", spec.cwd.display()))?;
    raw::prctl_set_no_new_privs().context("PR_SET_NO_NEW_PRIVS")?;

    // Signal ready and wait for host-side verification `"G"` token.
    let mut ready_file = own_fd(ready_fd);
    ready_file
        .write_all(b"R")
        .context("signaling ready to __bg-runner")?;
    drop(ready_file);

    let mut go_file = own_fd(go_fd);
    let mut token = [0u8; 1];
    let n = go_file.read(&mut token).context("reading go token")?;
    drop(go_file);
    ensure!(
        n == 1 && token[0] == b'G',
        "host verification denied execve"
    );

    // Block signals and supervise PID 2 via signalfd.
    let tracked = [libc::SIGTERM, libc::SIGINT, libc::SIGHUP, libc::SIGCHLD];
    raw::block_signals(&tracked).context("blocking PID-1 signals")?;
    let sigfd = raw::signalfd_create(&tracked).context("creating PID-1 signalfd")?;

    let (shell_c, argv, envp) = command_arguments(spec)?;

    let pid2 = match raw::fork().context("forking PID-2 shell")? {
        raw::Fork::Child => {
            let _ = raw::unblock_all_signals();
            let _ = raw::setpgid_self();
            drop(sigfd);
            drop(own_fd(status_fd));
            drop(evidence); // No diagnostic channel in the task process.
            let err = raw::execve(&shell_c, &argv, &envp);
            let _ = writeln!(
                std::io::stderr(),
                "execve {} failed: {err}",
                spec.shell.display()
            );
            raw::exit_immediate(if err.kind() == std::io::ErrorKind::NotFound {
                127
            } else {
                126
            });
        }
        raw::Fork::Parent(pid) => pid,
    };

    // PID-1 event loop: forward signals to PID-2's process group, reap all
    // zombies, and report exact PID-2 exit status over `status_fd`.
    let mut status_file = own_fd(status_fd);
    loop {
        let sig = raw::read_signalfd(&sigfd).context("reading signalfd")?;
        match sig as i32 {
            libc::SIGTERM | libc::SIGINT | libc::SIGHUP => {
                raw::kill_process_group(pid2, sig as i32);
            }
            libc::SIGCHLD => {
                while let Some((reaped, raw_status)) = raw::waitpid_any_nonblocking()? {
                    if reaped == pid2 {
                        let report = decode_wait_status(raw_status);
                        let mut line = serde_json::to_vec(&report)?;
                        line.push(b'\n');
                        observe_init(
                            status_file.write_all(&line),
                            InitPhase::Status,
                            &mut evidence,
                        );
                        drop(evidence);
                        drop(status_file);
                        return Ok(());
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(target_os = "linux")]
fn command_arguments(spec: &RunnerSpecV1) -> Result<(CString, Vec<CString>, Vec<CString>)> {
    use super::raw;
    // Prepare execve arguments before fork so child does zero allocations.
    let shell_c = raw::path_cstring(&spec.shell)?;
    let argv: Vec<CString> = if let Some(override_argv) = &spec.argv_override {
        ensure!(!override_argv.is_empty(), "argv_override cannot be empty");
        override_argv
            .iter()
            .map(|arg| CString::new(arg.as_str()).map_err(anyhow::Error::from))
            .collect::<Result<Vec<_>>>()?
    } else {
        vec![
            shell_c.clone(),
            CString::new("-c")?,
            CString::new(spec.command.as_str())?,
        ]
    };
    let mut envp = Vec::with_capacity(spec.environment.len());
    for (k, v) in &spec.environment {
        if !k.contains('\0') && !v.contains('\0') {
            envp.push(CString::new(format!("{k}={v}"))?);
        }
    }

    Ok((shell_c, argv, envp))
}

#[cfg(target_os = "linux")]
fn mask_state_dir(mask: &StateMask) -> Result<()> {
    use super::raw;

    if mask.passthroughs.is_empty() {
        raw::mount_ro_tmpfs(&mask.state_dir).context("masking state_dir")?;
        return Ok(());
    }

    // Open O_PATH fds to authorized leaf path(s) BEFORE mounting tmpfs over `state_dir`.
    let mut opened: Vec<(PathBuf, OwnedFd)> = Vec::with_capacity(mask.passthroughs.len());
    for path in &mask.passthroughs {
        let fd = raw::open_opath_dir(path)
            .with_context(|| format!("opening passthrough {}", path.display()))?;
        opened.push((path.clone(), fd));
    }

    raw::mount_rw_tmpfs_small(&mask.state_dir).context("mounting staging tmpfs on state_dir")?;
    for (target, fd) in &opened {
        fs::create_dir_all(target)
            .with_context(|| format!("creating passthrough mountpoint {}", target.display()))?;
        let fd_path = PathBuf::from(format!("/proc/self/fd/{}", fd.as_raw_fd()));
        raw::mount_bind(&fd_path, target, true)
            .with_context(|| format!("bind-mounting passthrough {}", target.display()))?;
    }
    drop(opened);
    raw::remount_ro(&mask.state_dir, false).context("remounting state_dir read-only")?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn decode_wait_status(raw_status: i32) -> ChildExitStatus {
    if libc::WIFEXITED(raw_status) {
        ChildExitStatus {
            exit_code: Some(libc::WEXITSTATUS(raw_status)),
            signal: None,
        }
    } else if libc::WIFSIGNALED(raw_status) {
        let sig = libc::WTERMSIG(raw_status);
        ChildExitStatus {
            exit_code: Some(128 + sig),
            signal: Some(sig),
        }
    } else {
        ChildExitStatus {
            exit_code: None,
            signal: None,
        }
    }
}

#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn own_fd(fd: RawFd) -> File {
    // SAFETY: each fd passed via `--*-fd` is uniquely owned by `__bg-init`.
    unsafe { File::from_raw_fd(fd) }
}

pub fn is_under(path: &Path, ancestor: &Path) -> bool {
    path == ancestor || path.starts_with(ancestor)
}

pub fn is_strict_descendant(path: &Path, ancestor: &Path) -> bool {
    path != ancestor && path.starts_with(ancestor)
}
