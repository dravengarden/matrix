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
        thread::sleep(TICK)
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
        thread::sleep(TICK);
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
    let mut last = rx.recv_timeout(Duration::from_secs(1))?;
    let mut child = Command::new(sandbox()?)
        .args([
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
            "--bind",
            ".",
            "/work",
            "--chdir",
            "/work",
            "--",
        ])
        .args(&check.argv)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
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
        match rx.recv_timeout(TICK) {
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
