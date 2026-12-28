// Only the authenticated resident line reaches this module. The lease
// stays in memory and is never a unit name, argument or environment value.
use anyhow::{Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::process::Stdio;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    sync::Mutex,
    time::{Duration, Instant, timeout},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Exchange {
    #[serde(rename = "type")]
    kind: String,
    lease: String,
    sequence: u64,
    input: String,
    end: bool,
    expires: u64,
}

struct Running {
    child: Child,
    lease: String,
    next: u64,
    last: Instant,
}

static ACTIVE: Mutex<Option<Running>> = Mutex::const_new(None);

fn start() -> Result<Child> {
    Ok(Command::new("/run/current-system/sw/bin/systemd-run")
        .args([
            "--user",
            "--quiet",
            "--wait",
            "--collect",
            "--pipe",
            "--slice=matrixterminal.slice",
            "--unit=matrix-terminal.service",
            "-p",
            "RuntimeMaxSec=300s",
            "-p",
            "KillMode=control-group",
            "-p",
            "TimeoutStopSec=1s",
            "-p",
            "TasksMax=64",
            "-p",
            "MemoryMax=512M",
            "-p",
            "MemorySwapMax=0",
            "-p",
            "CPUQuota=100%",
            "-p",
            "LimitCORE=0",
            "-p",
            "LimitNOFILE=256",
            "-p",
            "NoNewPrivileges=yes",
            "-p",
            "UMask=0077",
            "--",
            "@supervisor@",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?)
}

fn current(q: &Exchange) -> bool {
    let Ok(now) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) else {
        return false;
    };
    let ms = now.as_millis();
    (ms + 1..=ms + 10000).contains(&u128::from(q.expires))
}

pub(super) async fn handle(payload: Value) -> Result<Value> {
    ensure!(std::env::var_os("MATRIX_TERMINAL").as_deref() == Some(std::ffi::OsStr::new("1")));
    let q: Exchange = serde_json::from_value(payload)?;
    ensure!(q.kind == "terminal");
    ensure!(
        q.lease.len() == 32
            && q.lease.bytes().all(|b| b.is_ascii_hexdigit())
            && q.input.len() <= 4096
            && (q.sequence != 0 || (!q.end && q.input.is_empty()))
    );
    let mut slot = ACTIVE.try_lock()?;
    ensure!(current(&q));
    if slot
        .as_mut()
        .is_some_and(|r| r.child.try_wait().ok().flatten().is_some())
    {
        *slot = None;
    }
    if q.sequence == 0 {
        ensure!(slot.is_none());
        *slot = Some(Running {
            child: start()?,
            lease: q.lease.clone(),
            next: 0,
            last: Instant::now(),
        });
    }
    let Some(run) = slot.as_mut() else {
        anyhow::bail!("closed")
    };
    ensure!(run.lease == q.lease && run.next == q.sequence);
    run.next += 1;
    if q.end {
        run.child.stdin.take();
        let status = timeout(Duration::from_secs(4), run.child.wait()).await??;
        *slot = None;
        ensure!(status.success());
        return Ok(json!({"ended":true}));
    }
    ensure!(run.last.elapsed() < Duration::from_secs(10));
    let mut frame = (q.input.len() as u16).to_be_bytes().to_vec();
    frame.extend_from_slice(q.input.as_bytes());
    let Some(pipe) = run.child.stdin.as_mut() else {
        anyhow::bail!("closed")
    };
    timeout(Duration::from_millis(500), pipe.write_all(&frame)).await??;
    run.last = Instant::now();
    let mut buf = [0u8; 16384];
    let Some(pipe) = run.child.stdout.as_mut() else {
        anyhow::bail!("closed")
    };
    let len = match timeout(Duration::from_millis(75), pipe.read(&mut buf)).await {
        Err(_) => 0,
        Ok(result) => {
            let n = result?;
            ensure!(n > 0);
            n
        }
    };
    Ok(json!({"output":String::from_utf8_lossy(&buf[..len])}))
}
