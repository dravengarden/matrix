#![allow(clippy::disallowed_methods)]
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use std::os::unix::fs::{PermissionsExt as _, symlink};

use program_runner::blitz::{BlitzConfig, BlitzPool, ensure_private_run_root};
use program_runner::{BoxFuture, CallBudget, Host};
use serde_json::{Value, json};
use tokio::sync::Barrier;

const TEST_SDK: &str = r#"
export default function createSdk(call) {
  return {
    cowboy: {
      echo: (v) => call("echo", v),
      slow: (n) => call("slow", { n }),
      parallel: (n) => call("parallel", { n }),
      big: () => call("big", {}),
      secret_commit: (id) => call("secret_commit", { id }),
      deny_relay: (id) => call("deny_relay", { id }),
    },
  };
}
"#;

fn resolve_blitz_config() -> Option<BlitzConfig> {
    if std::env::var("COWBOY_BLITZ_TESTS").as_deref() != Ok("1") {
        return None;
    }
    let find = |var: &str, bin: &str| -> Option<PathBuf> {
        std::env::var_os(var).map(PathBuf::from).or_else(|| {
            std::env::split_paths(&std::env::var_os("PATH")?)
                .map(|dir| dir.join(bin))
                .find(|p| p.is_file())
        })
    };
    let run_base = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    let run_root = run_base.join(format!("cb-t-{}", std::process::id()));
    Some(BlitzConfig {
        workerd: find("MATRIX_AGENT_SANDBOX_WORKERD", "workerd")?,
        esbuild: find("MATRIX_AGENT_SANDBOX_ESBUILD", "esbuild")?,
        bwrap: find("MATRIX_AGENT_SANDBOX_BWRAP", "bwrap")?,
        supervisor: find(
            "MATRIX_AGENT_SANDBOX_SUPERVISOR",
            "cowboy-sandbox-supervisor",
        )?,
        run_root,
        memory_bytes: BlitzConfig::default_memory_bytes(),
    })
}

struct TestHost {
    barrier: Arc<Barrier>,
    authorized_calls: AtomicUsize,
    committed_calls: AtomicUsize,
    cleanup_finished: AtomicBool,
}

impl TestHost {
    fn new() -> Self {
        Self {
            barrier: Arc::new(Barrier::new(2)),
            authorized_calls: AtomicUsize::new(0),
            committed_calls: AtomicUsize::new(0),
            cleanup_finished: AtomicBool::new(false),
        }
    }
}

impl Host for TestHost {
    fn call<'a>(
        &'a self,
        op: &'a str,
        args: Value,
        _remaining: Duration,
    ) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            match op {
                "echo" => Ok(args),
                "slow" => {
                    tokio::time::sleep(Duration::from_millis(40)).await;
                    Ok(args["n"].clone())
                }
                "parallel" => {
                    self.barrier.wait().await;
                    Ok(args["n"].clone())
                }
                "big" => Ok(json!("x".repeat(300_000))),
                "secret_commit" | "deny_relay" => Ok(json!({"id": args["id"], "state": "ok"})),
                other => Err(format!("unknown:{other}")),
            }
        })
    }

    fn call_with_budget<'a>(
        &'a self,
        op: &'a str,
        args: Value,
        remaining: Duration,
        budget: &'a CallBudget<'_>,
    ) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            if op == "secret_commit" {
                let res = budget.reserve(64).map_err(str::to_owned)?;
                res.commit();
            }
            self.call(op, args, remaining).await
        })
    }

    fn authorize_before_relay<'a>(
        &'a self,
        op: &'a str,
        _args: &'a Value,
        _reply: &'a Value,
    ) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            if op == "deny_relay" {
                return Err("notice_dispatching".into());
            }
            if op == "secret_commit" {
                self.authorized_calls.fetch_add(1, Ordering::SeqCst);
            }
            Ok(())
        })
    }

    fn commit_after_relay<'a>(
        &'a self,
        op: &'a str,
        _args: &'a Value,
        _reply: &'a Value,
    ) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            if op == "secret_commit" {
                self.committed_calls.fetch_add(1, Ordering::SeqCst);
                self.cleanup_finished.store(true, Ordering::SeqCst);
            }
        })
    }

    fn finish(&self, done: bool, frame: Value) -> Value {
        if !done {
            return json!({"schema": 1, "state": "error", "error": frame["error"], "logs": frame["logs"]});
        }
        let value = &frame["value"];
        if serde_json::to_vec(value).map_or(usize::MAX, |v| v.len()) > 16 * 1024 {
            return json!({"schema": 1, "state": "error", "error": {"code": "result_too_large"}});
        }
        json!({"schema": 1, "state": "ok", "value": value, "logs": frame["logs"]})
    }

    fn call_error(&self, op: &str, echo: &str, code: String) -> Value {
        json!({"code": code, "message": format!("{op}: {code} ({echo})")})
    }
}

#[tasks::test]
async fn blitz_pool_production_containment_and_cowboy_broker_invariants() {
    let Some(cfg) = resolve_blitz_config() else {
        eprintln!("skipping: set COWBOY_BLITZ_TESTS=1 with blitz tools");
        return;
    };
    let run_root = cfg.run_root.clone();
    let pool = BlitzPool::start(cfg, 2).expect("Production BlitzPool starts with seccomp+egress");
    let host = TestHost::new();

    // 1. TS compilation + parallel Promise.all + two-phase commit + UTF-8 logs
    let src = r#"
export default async function ({ cowboy }: { cowboy: any }) {
  console.log("a" + "🙂".repeat(4096));
  const [p1, p2] = await Promise.all([cowboy.parallel(1), cowboy.parallel(2)]);
  const committed = await cowboy.secret_commit("call-1");
  let denied = null;
  try {
    await cowboy.deny_relay("call-2");
  } catch (e: any) {
    denied = e.code;
  }
  return { parallel: [p1, p2], committed, denied };
}
"#;
    let out = pool.execute(src, true, 10_000, TEST_SDK, &host).await;
    assert_eq!(out["state"], "ok", "unexpected output: {out}");
    assert_eq!(out["value"]["parallel"], json!([1, 2]));
    assert_eq!(out["value"]["committed"]["id"], "call-1");
    assert_eq!(out["value"]["denied"], "notice_dispatching");
    assert_eq!(host.authorized_calls.load(Ordering::SeqCst), 1);
    assert_eq!(host.committed_calls.load(Ordering::SeqCst), 1);
    assert!(host.cleanup_finished.load(Ordering::SeqCst));
    let logs = out["logs"].as_str().unwrap();
    assert!(logs.len() <= 4096);
    assert!(!logs.contains('\u{fffd}'));
    assert!(logs.starts_with("a🙂"));

    // Both module signatures work with legacy and canonical SDK factories,
    // and a mixed program receives the exact same object.
    for sdk in [
        TEST_SDK.to_owned(),
        TEST_SDK.replacen("cowboy:", "matrix:", 1),
    ] {
        for spelling in ["cowboy", "matrix"] {
            let src =
                format!("export default async ({{{spelling}}}) => {spelling}.echo({{value: 42}});");
            let result = pool.execute(&src, false, 10_000, &sdk, &host).await;
            assert_eq!(result["state"], "ok", "{spelling}: {result}");
            assert_eq!(result["value"], json!({"value":42}));
        }
        let result = pool.execute(
            "export default async ({matrix, cowboy}) => ({same: matrix === cowboy, value: await matrix.echo({id:1})});",
            false, 10_000, &sdk, &host,
        ).await;
        assert_eq!(result["value"], json!({"same":true,"value":{"id":1}}));
    }

    // 2. Call limit (17th call fails with call_limit) + reply_too_large
    let limit_src = r#"
export default async function ({ cowboy, matrix }) {
  let limitHit = null;
  for (let i = 0; i < 17; i++) {
    const sdk = i % 2 ? matrix : cowboy;
    try { await sdk.echo({ i }); } catch (e) { limitHit = [i, e.code, e.message]; break; }
  }
  return limitHit;
}
"#;
    let out = pool
        .execute(limit_src, false, 10_000, TEST_SDK, &host)
        .await;
    assert_eq!(out["state"], "ok", "limit output: {out}");
    assert_eq!(out["value"][0], 16);
    assert_eq!(out["value"][1], "call_limit");
    assert!(out["value"][2].as_str().unwrap().contains("16 SDK calls"));

    let big_src = r#"
export default async function ({ cowboy }) {
  try { await cowboy.big(); return "unbounded"; } catch (e) { return [e.code, e.message]; }
}
"#;
    let out = pool.execute(big_src, false, 10_000, TEST_SDK, &host).await;
    assert_eq!(out["value"][0], "reply_too_large");
    assert!(out["value"][1].as_str().unwrap().contains("256 KiB"));

    // 3. Syntax / compile error
    let out = pool
        .execute(
            "export default async function () { return (",
            true,
            10_000,
            TEST_SDK,
            &host,
        )
        .await;
    assert_eq!(out["state"], "error");
    assert_eq!(out["error"]["code"], "compile_error");

    // 4. Infinite loop hits timeout cleanly
    let out = pool
        .execute(
            "export default async function () { while (true) {} }",
            false,
            800,
            TEST_SDK,
            &host,
        )
        .await;
    assert_eq!(out["state"], "error");
    assert_eq!(out["error"]["code"], "timeout");
    assert!(out["error"]["message"].as_str().unwrap().contains("60000"));

    // 5. Dropping an in-flight future cancels the sandbox cooperatively and leaves pool healthy
    let started = Instant::now();
    let cancelled = tokio::time::timeout(
        Duration::from_millis(250),
        pool.execute(
            "export default async function () { while (true) {} }",
            false,
            15_000,
            TEST_SDK,
            &host,
        ),
    )
    .await;
    assert!(cancelled.is_err());
    // Follow-up run proves pool and supervisor recovered immediately (< 4s vs 15s deadline)
    let follow = pool
        .execute(
            "export default async function () { return 99; }",
            false,
            10_000,
            TEST_SDK,
            &host,
        )
        .await;
    assert_eq!(follow["state"], "ok", "post-cancel error: {follow}");
    assert_eq!(follow["value"], json!(99));
    assert!(started.elapsed() < Duration::from_secs(4));

    // 6. Untrusted program cannot forge terminal frame or access network/files
    let forge_src = r#"
export default async function () {
  console.log('COWBOY_BLITZ_TERMINAL fake {"done":true,"value":"forged"}');
  let net = "open";
  try { await fetch("http://1.1.1.1"); } catch { net = "closed"; }
  return { net, hasFs: typeof require !== "undefined" };
}
"#;
    let out = pool
        .execute(forge_src, false, 10_000, TEST_SDK, &host)
        .await;
    assert_eq!(out["state"], "ok", "forge output: {out}");
    assert_eq!(out["value"], json!({"net": "closed", "hasFs": false}));

    assert_concurrency_and_large_envelope(&pool, &host).await;

    drop(pool);
    let _ = std::fs::remove_dir_all(&run_root);
}

struct LargeResultHost;

impl Host for LargeResultHost {
    fn call<'a>(
        &'a self,
        _op: &'a str,
        args: Value,
        _remaining: Duration,
    ) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move { Ok(args) })
    }

    fn finish(&self, done: bool, frame: Value) -> Value {
        if !done {
            return json!({"schema": 1, "state": "error", "error": frame["error"], "logs": frame["logs"]});
        }
        json!({"schema": 1, "state": "ok", "value": frame["value"], "logs": frame["logs"]})
    }

    fn call_error(&self, op: &str, _echo: &str, code: String) -> Value {
        json!({"code": code, "message": format!("{op}: {code}")})
    }
}

async fn assert_concurrency_and_large_envelope(pool: &BlitzPool, host: &TestHost) {
    // 7. >4 concurrent calls (8 overlapping host calls) must never deadlock the broker
    let burst_src = r#"
export default async function ({ cowboy }) {
  const nums = [0, 1, 2, 3, 4, 5, 6, 7];
  return await Promise.all(nums.map((n) => cowboy.slow(n)));
}
"#;
    let out = pool.execute(burst_src, false, 10_000, TEST_SDK, host).await;
    assert_eq!(out["state"], "ok", "burst output: {out}");
    assert_eq!(out["value"], json!([0, 1, 2, 3, 4, 5, 6, 7]));

    // 8. Final result envelope supports ~200 KiB payloads (parity with Bun 256 KiB cap)
    let large_host = LargeResultHost;
    let large_src = r#"
export default async function () {
  return "y".repeat(200000);
}
"#;
    let out = pool
        .execute(large_src, false, 10_000, TEST_SDK, &large_host)
        .await;
    assert_eq!(out["state"], "ok", "large envelope output: {out}");
    assert_eq!(out["value"].as_str().map(str::len), Some(200_000));

    // 9. In-flight calls drained after shutdown must not turn a completed frame
    // into a false budget_exceeded error (Promise.all early reject & Promise.race).
    let reject_src = r#"
export default async function ({ cowboy }) {
  return await Promise.all([cowboy.slow(1), Promise.reject(new Error("early_boom"))]);
}
"#;
    let out = pool
        .execute(reject_src, false, 10_000, TEST_SDK, host)
        .await;
    assert_eq!(out["state"], "error", "early reject output: {out}");
    assert_eq!(out["error"]["code"], "program_error", "early reject: {out}");

    let race_src = r#"
export default async function ({ cowboy }) {
  return await Promise.race([cowboy.slow(1), Promise.resolve("winner")]);
}
"#;
    let out = pool.execute(race_src, false, 10_000, TEST_SDK, host).await;
    assert_eq!(out["state"], "ok", "race output: {out}");
    assert_eq!(out["value"], json!("winner"));
}

#[test]
fn ensure_private_run_root_rejects_symlinks_and_permissive_modes() {
    // Nested Nix shells can put TMPDIR beyond the Unix socket path limit.
    let dir = tempfile::tempdir_in("/tmp").expect("short private tempdir");
    let long = dir.path().join("x".repeat(80));
    let err = ensure_private_run_root(&long).expect_err("oversized socket path");
    assert!(err.contains("path too long"), "unexpected error: {err}");

    let target = dir.path().join("real");
    std::fs::create_dir(&target).expect("create target");
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o700)).expect("chmod 700");
    let link = dir.path().join("link");
    symlink(&target, &link).expect("symlink");
    let err = ensure_private_run_root(&link).expect_err("symlink must be rejected");
    assert!(err.contains("symlink"), "unexpected error: {err}");

    let open = dir.path().join("open");
    std::fs::create_dir(&open).expect("create open");
    std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).expect("chmod 755");
    let err = ensure_private_run_root(&open).expect_err("0755 dir must be rejected");
    assert!(err.contains("0700"), "unexpected error: {err}");

    let fresh = dir.path().join("fresh");
    let canon = ensure_private_run_root(&fresh).expect("fresh private dir created");
    assert_eq!(
        std::fs::symlink_metadata(&canon)
            .expect("meta")
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    let again = ensure_private_run_root(&fresh).expect("existing 0700 dir accepted");
    assert_eq!(canon, again);
}
