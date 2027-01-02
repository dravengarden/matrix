//! The transient service owns every descendant. Only the trusted supervisor
//! reads the pipe. Losing the reader or the session closes that pipe.
use super::*;
use std::{
    io::{BufRead, Seek, Write},
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
};
const SYSTEM: &str = "/run/current-system/sw/bin/systemd-run";
const MAX: u64 = 8 * 1024 * 1024;
const TICK: Duration = Duration::from_millis(150);

fn sandbox() -> Result<PathBuf> {
    let path = std::env::current_exe()?.with_file_name("matrix-check-sandbox");
    let real = path.canonicalize()?;
    ensure!(
        real.starts_with("/nix/store") && real.is_file(),
        "sandbox unavailable"
    );
    Ok(real)
}
pub(super) fn available() -> bool {
    Path::new(SYSTEM).is_file()
        && sandbox().is_ok()
        && std::env::var_os("MATRIX_CHECK_BROKER").is_some()
}

// The worker name is the resident's socket namespace plus the session.
// Keep an open cgroup file, never attach to a successor with the same name.
// Reading this file cannot start a stopped worker.
fn lifetime(session: &str) -> Result<File> {
    let socket = std::env::var_os("MATRIX_CHECK_BROKER").context("missing broker")?;
    let namespace = format!("{:x}", Sha256::digest(socket.as_encoded_bytes()));
    let safe: String = session
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let unit = format!("cowboy-worker-{}-{safe}.service", &namespace[..12]);
    let info = Command::new("/run/current-system/sw/bin/systemctl")
        .args([
            "--user",
            "show",
            "--property=ControlGroup",
            "--value",
            &unit,
        ])
        .output()?;
    let path = std::str::from_utf8(&info.stdout)?.trim();
    ensure!(
        info.status.success() && path.ends_with(&format!("/{unit}")),
        "worker unavailable"
    );
    Ok(File::open(format!("/sys/fs/cgroup{path}/cgroup.events"))?)
}
pub(super) fn populated(file: &mut File) -> bool {
    let mut events = String::new();
    file.rewind().is_ok()
        && file.read_to_string(&mut events).is_ok()
        && events.lines().any(|line| line == "populated 1")
}

pub(super) fn run(
    root: &Path,
    command: &Check,
    epoch: &str,
    key: &Key,
    mut row: Value,
) -> Result<Value> {
    let mut worker = lifetime(&key.0)?;
    while !live(key).context("lease expired")? {
        clock::block(TICK)
    }
    let meta = root.metadata()?;
    ensure!(declarations(root)?.1 == epoch && available(), "changed");
    let id = nonce()?;
    let mut child = Command::new(SYSTEM)
        .args([
            "--user",
            "--quiet",
            "--collect",
            "--wait",
            "--pipe",
            "--slice=matrixchecks.slice",
        ])
        .arg(format!("--unit=matrixcheck-{id}.service"))
        .args([
            "-p",
            "KillMode=control-group",
            "-p",
            "TimeoutStopSec=1s",
            "-p",
            "TasksMax=128",
            "-p",
            "MemoryMax=1G",
            "-p",
            "MemorySwapMax=0",
            "-p",
            "CPUQuota=200%",
            "-p",
            "LimitCORE=0",
            "-p",
            "LimitNOFILE=1024",
            "-p",
            "LimitFSIZE=268435456",
            "-p",
            "NoNewPrivileges=yes",
            "-p",
            "UMask=0077",
        ])
        .arg(format!(
            "--property=RuntimeMaxSec={}",
            command.timeout().as_secs() + 6
        ))
        .arg("--")
        .arg(std::env::current_exe()?)
        .arg("--check-unit")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut pipe = child.stdin.take().unwrap();
    let result = child.stdout.take().unwrap();
    let output =
        thread::spawn(move || serde_json::from_reader::<_, Value>(result.take(2 * 1024 * 1024)));
    let until = Instant::now() + command.timeout() + Duration::from_secs(10);
    let payload = serde_json::to_vec(&(root, meta.dev(), meta.ino(), command))?;
    let ready = populated(&mut worker)
        && live(key) == Some(true)
        && pipe
            .write_all(&payload)
            .and_then(|_| pipe.write_all(b"\n"))
            .is_ok();
    let mut open = Some(pipe);
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "unit failed");
            break;
        }
        if Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("unit absent")
        }
        if !ready
            || !populated(&mut worker)
            || live(key) != Some(true)
            || open.as_mut().is_some_and(|p| p.write_all(b".").is_err())
        {
            open = None
        }
        clock::block(TICK);
    }
    let value = output
        .join()
        .map_err(|_| anyhow::anyhow!("reader failed"))??;
    row.as_object_mut()
        .unwrap()
        .extend(value.as_object().context("invalid result")?.clone());
    Ok(row)
}

fn capture(reader: impl Read) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    reader.take(MAX + 1).read_to_end(&mut out)?;
    Ok(out)
}

/// Runs only inside the unit. Project text is never a systemd argument.
pub(crate) fn unit() -> Result<()> {
    let cgroup = std::fs::read_to_string("/proc/self/cgroup")?;
    ensure!(
        cgroup
            .trim()
            .rsplit_once('/')
            .is_some_and(|(parent, name)| parent.ends_with("/matrixchecks.slice")
                && name.starts_with("matrixcheck-")
                && name.ends_with(".service")),
        "wrong slice"
    );
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    let (root, dev, ino, check): (PathBuf, u64, u64, Check) = serde_json::from_str(&line)?;
    std::env::set_current_dir(&root)?;
    let dir = std::fs::metadata(".")?;
    ensure!((dir.dev(), dir.ino()) == (dev, ino), "checkout replaced");
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for byte in std::io::stdin().lock().bytes() {
            if byte.ok() != Some(b'.') || tx.send(Instant::now()).is_err() {
                break;
            }
        }
    });
    let (mut command, mounts) = launch(&sandbox()?, Path::new("."), &check)?;
    // Preparing mounts can span several renewals. Only a heartbeat
    // received after preparation can authorize starting the command.
    let ready = Instant::now();
    let mut last = clock::recv_timeout(&rx, Duration::from_secs(1))?;
    while last < ready {
        last = clock::recv_timeout(&rx, Duration::from_secs(1))?;
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    drop(mounts);
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let out = thread::spawn(move || capture(stdout));
    let err = thread::spawn(move || capture(stderr));
    let until = Instant::now() + check.timeout();
    let mut timed = false;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= until {
            timed = true;
            let _ = child.kill();
            break child.wait()?;
        }
        match clock::recv_timeout(&rx, TICK) {
            Ok(at) => last = at,
            Err(mpsc::RecvTimeoutError::Timeout) if last.elapsed() < Duration::from_secs(1) => {}
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                anyhow::bail!("lease ended")
            }
        }
    };
    let out = out.join().unwrap()?;
    let err = err.join().unwrap()?;
    let limited = out.len() as u64 > MAX || err.len() as u64 > MAX;
    let mut parsed = format::parse(
        check.format,
        &String::from_utf8_lossy(&out),
        &String::from_utf8_lossy(&err),
        "/work",
    );
    let mut left = 128 * 1024;
    parsed.diagnostics.retain(|d| {
        let size = serde_json::to_vec(d).unwrap().len();
        if size > left {
            parsed.truncated = true;
            return false;
        }
        left -= size;
        true
    });
    let mut value = serde_json::to_value(parsed)?;
    value["outputTruncated"] = json!(limited);
    value["state"] = json!(if timed {
        "timed_out"
    } else if status.success() {
        "passed"
    } else {
        "failed"
    });
    if let Some(code) = status.code() {
        value["exitCode"] = json!(code)
    }
    println!("{value}");
    Ok(())
}

fn launch(program: &Path, root: &Path, check: &Check) -> Result<(Command, Vec<File>)> {
    let mut command = Command::new(program);
    command.current_dir(root).args([
        "--die-with-parent",
        "--new-session",
        "--unshare-all",
        "--clearenv",
        "--cap-drop",
        "ALL",
        "--ro-bind",
        "/nix/store",
        "/nix/store",
        "--ro-bind",
        "/run/current-system/sw",
        "/run/current-system/sw",
        "--dev",
        "/dev",
        "--proc",
        "/proc",
        "--tmpfs",
        "/tmp",
        "--dir",
        "/tmp/home",
        "--symlink",
        "/run/current-system/sw/bin/sh",
        "/bin/sh",
        "--symlink",
        "/run/current-system/sw/bin/env",
        "/usr/bin/env",
        "--setenv",
        "PATH",
        "/run/current-system/sw/bin",
        "--setenv",
        "HOME",
        "/tmp/home",
        "--setenv",
        "LANG",
        "C.UTF-8",
        // No writable host bind, even if a check creates a repository,
        // renames a module or writes through a hard link.
        "--overlay-src",
        ".",
        "--tmp-overlay",
        "/work",
    ]);
    #[cfg(not(test))]
    {
        let git = std::env::current_exe()?
            .with_file_name("matrix-checkout-git")
            .canonicalize()?;
        ensure!(
            git.starts_with("/nix/store") && git.is_file(),
            "checkout Git unavailable"
        );
        command.arg("--symlink").arg(git).arg("/tools/git").args([
            "--setenv",
            "PATH",
            "/tools:/run/current-system/sw/bin",
        ]);
    }
    let mut mounts = Vec::new();
    if !check.git_write {
        protect_git(root, &mut command, &mut mounts)?;
    }
    command.args(["--chdir", "/work", "--"]).args(&check.argv);
    Ok((command, mounts))
}

// Pin each object beneath the checkout. Never follow a .git pointer or
// symlink into another working tree or the user's home. Keep the descriptors
// until bubblewrap has inherited them in this single-check supervisor.
fn protect_git(root: &Path, cmd: &mut Command, mounts: &mut Vec<File>) -> Result<()> {
    use std::os::fd::AsRawFd;
    let dir = File::open(root)?;
    let walk = ignore::WalkBuilder::new(root)
        .standard_filters(false)
        .filter_entry(|entry| {
            entry.file_name() != ".git" || !entry.file_type().is_some_and(|t| t.is_dir())
        })
        .build();
    for entry in walk {
        let entry = entry?;
        if !entry.file_type().is_some_and(|t| t.is_dir()) {
            continue;
        }
        let path = entry.path().strip_prefix(root)?.join(".git");
        let fd = match openat2(
            &dir,
            &path,
            OFlags::PATH | OFlags::CLOEXEC,
            Mode::empty(),
            ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV,
        ) {
            Ok(fd) => File::from(fd),
            Err(rustix::io::Errno::NOENT) => continue,
            Err(e) => return Err(e.into()),
        };
        let kind = fd.metadata()?.file_type();
        ensure!(kind.is_file() || kind.is_dir(), "invalid Git metadata");
        ensure!(mounts.len() < 512, "too many repositories");
        rustix::io::fcntl_setfd(&fd, rustix::io::FdFlags::empty())?;
        cmd.arg("--ro-bind-fd")
            .arg(fd.as_raw_fd().to_string())
            .arg(Path::new("/work").join(path));
        mounts.push(fd);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    #[ignore = "requires bubblewrap and user namespaces"]
    fn checkout_is_disposable_and_git_metadata_is_read_only() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let command = |git_write: bool, script: &str| -> Result<()> {
            let check: Check = serde_json::from_value(
                json!({"id":"test","gitWrite":git_write,"format":"lines","argv":["sh","-ec",script]}),
            )?;
            let (mut cmd, _mounts) =
                launch(Path::new("/run/current-system/sw/bin/bwrap"), root, &check)?;
            let status = cmd.status()?;
            ensure!(status.success(), "sandbox check failed");
            Ok(())
        };
        fs::create_dir(root.join("module"))?;
        fs::write(root.join("module/.git"), "gitdir: ../.git/modules/module")?;
        fs::create_dir_all(root.join(".git/modules/module"))?;
        fs::write(root.join(".git/config"), "fixture")?;
        command(
            false,
            "echo built > build; test -f build; test ! -w .git/config; test ! -w module/.git; ! rm module/.git; ! mv .git replaced",
        )?;
        assert!(!root.join("build").exists());
        command(true, "echo temporary > .git/config; test -w .git/config")?;
        assert_eq!(fs::read_to_string(root.join(".git/config"))?, "fixture");
        fs::rename(root.join(".git"), root.join("other"))?;
        fs::write(root.join(".git"), "gitdir: /unmounted/worktree")?;
        command(false, "test ! -w .git; ! rm .git; ! mv .git replaced")?;
        assert_eq!(
            fs::read_to_string(root.join(".git"))?,
            "gitdir: /unmounted/worktree"
        );
        fs::remove_file(root.join(".git"))?;
        command(
            false,
            "mkdir -p nested/.git; echo test > nested/.git/marker; echo test > .git || true",
        )?;
        assert!(!root.join(".git").exists() && !root.join("nested").exists());
        Ok(())
    }
}
