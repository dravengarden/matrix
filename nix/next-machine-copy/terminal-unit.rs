// Only the transient unit's supervisor holds the lease pipe. Even a
// blocked PTY cannot block the supervisor's deadline.
use std::{
    io::{self, Read, Write},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

fn main() -> io::Result<()> {
    let mut cmd = Command::new("@bwrap@");
    cmd.args([
        "--unshare-all",
        "--die-with-parent",
        "--new-session",
        "--clearenv",
        "--cap-drop",
        "ALL",
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "--tmpfs",
        "/tmp",
        "--tmpfs",
        "/work",
        "--chdir",
        "/work",
        "--setenv",
        "HOME",
        "/work",
        "--setenv",
        "HISTFILE",
        "/dev/null",
        "--setenv",
        "TERM",
        "dumb",
        "--setenv",
        "SHELL",
        "@bash@/bin/bash",
        "--setenv",
        "PATH",
        "@bash@/bin:@tools@/bin",
    ]);
    for path in include_str!("@closure@").lines() {
        cmd.args(["--ro-bind", path, path]);
    }
    // script creates the controlling PTY inside the namespaces.
    let mut child = cmd
        .args([
            "--",
            "@script@",
            "-qefc",
            "exec @bash@/bin/bash --noprofile --norc -i",
            "/dev/null",
        ])
        .env_clear()
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut input = child.stdin.take().unwrap();
    let (tx, rx) = mpsc::sync_channel(1);
    thread::spawn(move || -> io::Result<()> {
        let mut pipe = io::stdin().lock();
        loop {
            let mut size = [0; 2];
            pipe.read_exact(&mut size)?;
            let n = usize::from(u16::from_be_bytes(size));
            if n > 4096 {
                return Ok(());
            }
            let mut bytes = [0; 4096];
            pipe.read_exact(&mut bytes[..n])?;
            input.write_all(&bytes[..n])?;
            if tx.try_send(()).is_err() {
                return Ok(());
            }
        }
    });
    loop {
        if let Some(status) = child.try_wait()? {
            std::process::exit(status.code().unwrap_or(1));
        }
        if rx.recv_timeout(Duration::from_secs(10)).is_err() {
            child.kill()?;
            child.wait()?;
            return Ok(());
        }
    }
}
