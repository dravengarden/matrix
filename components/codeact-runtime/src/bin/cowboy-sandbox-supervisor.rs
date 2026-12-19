// Derived from the first-party Blitz supervisor; Apache-2.0 (see LICENSE-APACHE).
//! cowboy-sandbox-supervisor: long-lived run supervisor (and, with `--launch`, the
//! trusted per-run launcher it spawns).
//!
//! Started by the runtime inside its own fresh delegated systemd scope, so it
//! lives outside the caller's cgroup and keeps enforcing deadlines if the
//! caller dies. Protocol: one bounded JSON request per stdin line, one JSON
//! verdict per stdout line, correlated by `id`.

use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use matrix_codeact_runtime::supervisor::{
    Delegated, Limits, MAX_HORIZON, MAX_OUTPUT, Stage, Verdict, launch_main, monotonic_ns,
    watchdog_main,
};
use serde_json::{Value, json};

/// Program source is capped at 32 KiB by the profile; leave room for base64
/// and framing.
const MAX_REQUEST: u64 = 256 * 1024;
/// Cleanup retry period while retained processes or groups remain.
const CLEANUP_TICK: Duration = Duration::from_millis(200);

enum Control {
    Line(Vec<u8>),
    /// Oversized or unterminated frame.
    Invalid,
    Closed,
}

/// Read bounded control lines on their own thread, so cleanup is driven by
/// a timer and out-of-band `{"cancel": id}` signals interrupt an active run
/// without waiting for the main loop to finish.
fn control_reader(cancelled: Arc<AtomicU64>) -> mpsc::Receiver<Control> {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        let mut input = stdin.lock();
        loop {
            let mut line = Vec::new();
            let msg = match (&mut input)
                .take(MAX_REQUEST + 1)
                .read_until(b'\n', &mut line)
            {
                Ok(0) | Err(_) => Control::Closed,
                Ok(_) if line.len() as u64 > MAX_REQUEST || line.last() != Some(&b'\n') => {
                    Control::Invalid
                }
                Ok(_) => {
                    if let Ok(v) = serde_json::from_slice::<Value>(&line)
                        && v.as_object().is_some_and(|o| o.len() == 1)
                        && let Some(id) = v.get("cancel").and_then(Value::as_u64)
                    {
                        cancelled.fetch_max(id, Ordering::SeqCst);
                        continue;
                    }
                    Control::Line(line)
                }
            };
            let last = !matches!(msg, Control::Line(_));
            if tx.send(msg).is_err() || last {
                break;
            }
        }
    });
    rx
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--launch") => launch_main(&args[1..]),
        Some("--watchdog") => watchdog_main(&args[1..]),
        _ => {}
    }
    let mut out = std::io::stdout().lock();
    // This executable implements `--launch`; its identity is pinned by init.
    let launcher = std::env::current_exe();
    let mut sup = match launcher.map_err(|_| "launcher_unavailable").and_then(|l| {
        let mut bwrap: Option<&str> = None;
        let mut root: Option<&str> = None;
        let mut tools: Vec<PathBuf> = Vec::new();
        let mut i = 0;
        while i < args.len() {
            match (args[i].as_str(), args.get(i + 1).map(String::as_str)) {
                ("--bwrap", Some(v)) if bwrap.is_none() => bwrap = Some(v),
                ("--run-root", Some(v)) if root.is_none() => root = Some(v),
                ("--tool", Some(v)) => tools.push(PathBuf::from(v)),
                _ => return Err("usage"),
            }
            i += 2;
        }
        match (bwrap, root) {
            (Some(bwrap), Some(root)) => {
                Delegated::init_with_tools(&l, Path::new(bwrap), Path::new(root), &tools)
            }
            _ => Err("usage"),
        }
    }) {
        Ok(s) => s,
        Err(code) => {
            let _ = writeln!(out, "{}", json!({"ready": false, "error": code}));
            std::process::exit(1);
        }
    };
    let _ = writeln!(out, "{}", json!({"ready": true}));
    let _ = out.flush();
    let cancelled = Arc::new(AtomicU64::new(0));
    let control = control_reader(cancelled.clone());
    loop {
        let line = match control.recv_timeout(CLEANUP_TICK) {
            Ok(Control::Line(line)) => line,
            Ok(Control::Invalid) => {
                let _ = writeln!(out, "{}", json!({"verdict": "invalid_request"}));
                let _ = out.flush();
                break;
            }
            Ok(Control::Closed) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                // Idle: keep retrying cleanup of anything retained.
                if !sup.healthy() {
                    sup.cleanup(Instant::now() + Duration::from_millis(50));
                }
                continue;
            }
        };
        let reply = match serde_json::from_slice::<Value>(&line) {
            Ok(req) => {
                let mut v = handle(&mut sup, &req, &cancelled);
                v["id"] = req["id"].clone();
                v
            }
            Err(_) => json!({"verdict": "invalid_request"}),
        };
        let _ = writeln!(out, "{reply}");
        let _ = out.flush();
        if !sup.healthy() {
            sup.cleanup(Instant::now() + Duration::from_millis(50));
        }
    }
    // Input closed: remain the owner until everything retained is cleaned up.
    while !sup.cleanup(Instant::now() + Duration::from_secs(1)) {}
}

fn bounded(l: &Value, key: &str, min: u64, max: u64) -> Option<u64> {
    l[key].as_u64().filter(|v| (min..=max).contains(v))
}

fn handle(sup: &mut Delegated, req: &Value, cancelled: &AtomicU64) -> Value {
    let strings = |v: &Value| -> Option<Vec<String>> {
        v.as_array()?
            .iter()
            .map(|x| x.as_str().map(str::to_owned))
            .collect()
    };
    let st = &req["stage"];
    let stage = (|| {
        Some(Stage {
            ro: strings(&st["ro"])?.into_iter().map(Into::into).collect(),
            binds: st["binds"]
                .as_array()?
                .iter()
                .map(|b| {
                    let pair = strings(b)?;
                    match pair.as_slice() {
                        [src, dst] => Some((src.into(), dst.into())),
                        _ => None,
                    }
                })
                .collect::<Option<_>>()?,
            command: strings(&st["command"])?,
        })
    })();
    let l = &req["limits"];
    let now = monotonic_ns();
    let limits = (|| {
        Some(Limits {
            memory_bytes: bounded(l, "memory_bytes", 16 << 20, 4 << 30)?,
            pids: bounded(l, "pids", 1, 1024)?,
            cpu_quota_us: bounded(l, "cpu_quota_us", 1_000, 10_000_000)?,
            cpu_period_us: bounded(l, "cpu_period_us", 1_000, 1_000_000)?,
            // Any past instant is a valid (elapsed) deadline; only the
            // horizon bounds it from above.
            deadline_ns: bounded(
                l,
                "deadline_ns",
                1,
                now.saturating_add(MAX_HORIZON.as_nanos() as u64),
            )?,
            max_output: bounded(l, "max_output", 1, MAX_OUTPUT as u64)? as usize,
            diagnostics: l["diagnostics"].as_bool().unwrap_or(false),
        })
    })();
    let (Some(limits), Some(stage)) = (limits, stage) else {
        return json!({"verdict": "invalid_request"});
    };
    let Some(stdin) =
        matrix_codeact_runtime::b64::decode_strict(req["stdin_b64"].as_str().unwrap_or(""))
    else {
        return json!({"verdict": "invalid_request"});
    };
    // A valid request that expired in transit is a deadline, not malformed.
    if monotonic_ns() >= limits.deadline_ns {
        return json!({"verdict": "deadline"});
    }
    let req_id = req["id"].as_u64();
    let is_cancelled = || req_id.is_some_and(|id| cancelled.load(Ordering::SeqCst) >= id);
    match sup.run_cancellable(&stage, &stdin, &limits, &is_cancelled) {
        Verdict::Completed { output } => {
            json!({"verdict": "completed", "output_b64": matrix_codeact_runtime::b64::encode(&output)})
        }
        Verdict::Failed {
            exit,
            signal,
            diagnostic,
        } => {
            json!({"verdict": "failed", "exit": exit, "signal": signal, "diagnostic_b64": matrix_codeact_runtime::b64::encode(&diagnostic)})
        }
        Verdict::Deadline => json!({"verdict": "deadline"}),
        Verdict::OutputTooLarge => json!({"verdict": "output_too_large"}),
        Verdict::ContainmentFailure(e) => json!({"verdict": "containment_failure", "error": e}),
        Verdict::Invalid(e) => json!({"verdict": "invalid_request", "error": e}),
    }
}
