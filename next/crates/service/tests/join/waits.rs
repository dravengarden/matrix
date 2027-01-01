use super::*;
fn create(s: &str) -> Value {
    json!({"tag":"create","provider":"codex","session":s,"operation":"first","first":"hello"})
}
async fn history(h: &Process, s: &str) -> Result<Value> {
    api(h, &json!({"tag":"history","session":s})).await
}
fn config(root: &Path, idle: Option<u64>, pace: u64) -> Result<PathBuf> {
    config_for(root, "codex", idle, pace)
}
fn config_for(root: &Path, provider: &str, idle: Option<u64>, pace: u64) -> Result<PathBuf> {
    let cfg = prepare_for(root, provider)?;
    let mut settings: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    settings["account"]["policy"]["limits"]["sessions_at_once"] = json!(1);
    settings["account"]["policy"]["first_start_ms"] = json!(pace);
    if let Some(ms) = idle {
        settings["idle_hibernate_ms"] = json!(ms);
    }
    fs::write(&cfg, settings.to_string())?;
    Ok(cfg)
}
async fn wait_start(h: &Process, s: &str, tag: &str) -> Result<Value> {
    timeout(Duration::from_secs(3), async {
        loop {
            let page = history(h, s).await?;
            if page["summary"]["start"]["tag"] == tag {
                return Ok(page);
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .context(format!("waiting for {s} {tag}"))?
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn in_progress_until_disconnect() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path(), None, 1)?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    workers::next(&mut ws, "ensure_session").await?;
    let first = history(&host, "n-a").await?;
    assert_eq!(first["summary"]["start"]["tag"], "starting", "{first}");
    drop(ws);
    let lost = wait_start(&host, "n-a", "unknown").await?;
    assert_eq!(
        first["summary"]["start"]["attempt_id"],
        lost["summary"]["start"]["attempt_id"]
    );
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn pacing_has_time() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path(), None, 10000)?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let _ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let page = wait_start(&host, "n-a", "waiting").await?;
    let reason = page["summary"]["start"]["reason"].as_str().unwrap();
    assert!(reason.contains("ms") && reason.contains("start"), "{page}");
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn upgrade_known_refusal_once() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path(), None, 1)?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    workers::next(&mut ws, "ensure_session").await?;
    let reason = "session workspace is outside this Machine's trusted roots: /";
    send(&mut ws,json!({"type":"command_ack","command_id":"ensure:n-a","session_id":"n-a","accepted":false,"reason":reason})).await?;
    timeout(Duration::from_secs(3), async {
        loop {
            let page = history(&host, "n-a").await?;
            if page["summary"]["start"]["reason"] == reason {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    host.stop().await?;
    // Model the previous ledger, before the one-time upgrade.
    let db = rusqlite::Connection::open(root.path().join("ledger/ledger.sqlite"))?;
    db.execute_batch("DROP TABLE IF EXISTS service_workspace_upgrade")?;
    drop(db);
    for _ in 0..2 {
        let host = Process::start(&cfg).await?;
        let page = history(&host, "n-a").await?;
        assert_eq!(page["summary"]["start"]["tag"], "refused", "{page}");
        assert_eq!(page["items"][0]["text"], "hello");
        host.stop().await?;
    }
    let host = Process::start(&cfg).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-b")).await?;
    let next = workers::next(&mut ws, "ensure_session").await?;
    assert_eq!(next["session"]["session_id"], "n-b");
    host.stop().await
}

async fn sleep_worker(pressure: bool, terminal: bool) -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path(), (!pressure).then_some(100), 1)?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    let prompt = workers::ready(&mut ws, &start, "w").await?;
    let id = &prompt["command_id"];
    event(
        &mut ws,
        2,
        json!({"event":"agent_session_id","agent_session_id":"thread","materialized":true}),
    )
    .await?;
    event(
        &mut ws,
        3,
        json!({"event":"turn_started","command_id":id,"turn_id":id}),
    )
    .await?;
    if pressure {
        api(&host, &create("n-b")).await?;
        let page = wait_start(&host, "n-b", "waiting").await?;
        assert!(
            page["summary"]["start"]["reason"]
                .as_str()
                .unwrap()
                .contains("n-a"),
            "{page}"
        );
    }
    let mut seq = 4;
    if pressure {
        event(&mut ws,seq,json!({"event":"update","update":{"sessionUpdate":"cowboy_background_tasks","count":1,"workerPins":0}})).await?;
        seq += 1;
    }
    event(
        &mut ws,
        seq,
        json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
    )
    .await?;
    if pressure {
        ensure!(
            timeout(
                Duration::from_millis(250),
                workers::next(&mut ws, "hibernate_session")
            )
            .await
            .is_err(),
            "background task interrupted"
        );
        let ask = json!({"tag":"history","session":"n-a"});
        assert_eq!(
            api_reading(&host, &ask, "sidebar").await?["summary"]["background"],
            1
        );
        assert!(
            history(&host, "n-a").await?["summary"]
                .get("background")
                .is_none()
        );
        seq += 1;
        event(&mut ws,seq,json!({"event":"update","update":{"sessionUpdate":"cowboy_background_tasks","count":0,"workerPins":0}})).await?;
    }
    let sleep = workers::next(&mut ws, "hibernate_session").await?;
    assert_eq!(sleep["expected_worker_epoch"], "w");
    if pressure {
        let ask = json!({"tag":"history","session":"n-a"});
        assert!(
            api_reading(&host, &ask, "sidebar").await?["summary"]
                .get("background")
                .is_none()
        );
    }
    let db = rusqlite::Connection::open_with_flags(
        root.path().join("ledger/ledger.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    if terminal {
        seq += 1;
        event(&mut ws, seq, json!({"event":"status","state":"exited"})).await?;
        timeout(Duration::from_secs(3), async {
            while !db.query_row(
                "SELECT exited FROM service_runs WHERE session='n-a'",
                [],
                |r| r.get::<_, bool>(0),
            )? {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            Ok::<_, anyhow::Error>(())
        })
        .await??;
    }
    let mut ended = snapshot(&start);
    ended["state"] = json!("exited");
    ended["exit_detail"] = json!("hibernated");
    ended["last_runtime_seq"] = json!(seq);
    send(&mut ws, json!({"type":"snapshot","worker":ended})).await?;
    if pressure {
        let start = workers::next(&mut ws, "ensure_session").await?;
        assert_eq!(start["session"]["session_id"], "n-b");
    } else {
        timeout(Duration::from_secs(3), async {
            while history(&host,"n-a").await?["summary"]["worker"]["state"]!="ended" ||
            !db.query_row("SELECT EXISTS(SELECT 1 FROM service_runs JOIN service_hibernated USING(session,worker) WHERE session='n-a' AND exited=1)",[],|r|r.get::<_,bool>(0))? {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            Ok::<_, anyhow::Error>(())
        })
        .await??;
        api(
            &host,
            &json!({"tag":"prompt","session":"n-a","operation":"second","text":"more"}),
        )
        .await?;
        let next = workers::next(&mut ws, "ensure_session").await?;
        assert_eq!(next["session"]["agent_session_id"], "thread");
        assert_eq!(
            workers::ready(&mut ws, &next, "w2").await?["content"][0]["text"],
            "more"
        );
    }
    host.stop().await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn idle_timeout_resumes_thread() -> Result<()> {
    sleep_worker(false, false).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn idle_frees_place() -> Result<()> {
    sleep_worker(true, false).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn terminal_before_hibernation_snapshot() -> Result<()> {
    sleep_worker(false, true).await
}

#[path = "again.rs"]
mod again;
#[path = "clearing.rs"]
mod clearing;
#[path = "commands.rs"]
mod commands;
#[path = "drafting.rs"]
mod drafting;
#[path = "folders.rs"]
mod folders;
#[path = "fork.rs"]
mod fork;
#[path = "hibernate.rs"]
mod hibernate;
#[path = "idle_recovery.rs"]
pub(super) mod idle_recovery;
#[path = "mute.rs"]
mod mute;
#[path = "pausing.rs"]
mod pausing;
#[path = "purge.rs"]
mod purge;
#[path = "renewal.rs"]
mod renewal;
#[path = "restored.rs"]
mod restored;
#[path = "maintenance.rs"]
mod maintenance;
#[path = "supervisor.rs"]
mod supervisor;
#[path = "trash.rs"]
pub(super) mod trash;
pub(super) use idle_recovery::frames;
pub(super) use trash::{refused, soon};
#[path = "delivery_recovery.rs"]
mod delivery_recovery;

#[tokio::test]
#[ignore = "staged Pack"]
async fn lost_start_is_visible_until_the_original_worker_returns() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path(), None, 1)?;
    let mut host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    drop(ws);
    let lost = wait_start(&host, "n-a", "unknown").await?;
    host.child.kill().await?;
    let mut host = Process::start(&cfg).await?;
    let mut ws = online(&host, &key, &enc).await?;
    let page = timeout(Duration::from_secs(3), async {
        loop {
            let page = history(&host, "n-a").await?;
            if page["summary"]["issue"]["reason"]
                .as_str()
                .is_some_and(|r| r.contains("unconfirmed"))
            {
                return Ok::<_, anyhow::Error>(page);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await??;
    assert_eq!(page["summary"]["start"]["tag"], "unknown");
    assert_eq!(
        page["summary"]["start"]["attempt_id"],
        lost["summary"]["start"]["attempt_id"]
    );
    assert_eq!(page["items"][0]["text"], "hello");
    assert_eq!(page["items"][0]["state"]["tag"], "held", "{page}");
    assert_eq!(lost["items"][0]["state"]["tag"], "held");
    let prompt = workers::ready(&mut ws, &start, "w").await?;
    assert_eq!(prompt["content"][0]["text"], "hello");
    drop(ws);
    host.child.kill().await?;
    let host = Process::start(&cfg).await?;
    let mut w = snapshot(&start);
    w["generation"] = start["session"]["generation"].clone();
    let mut ws = workers::inventory(&host, &key, &enc, w).await?;
    assert!(
        timeout(
            Duration::from_millis(1500),
            workers::next(&mut ws, "prompt")
        )
        .await
        .is_err()
    );
    host.stop().await
}

async fn wait_for_issue(host: &Process, expected: &str) -> Result<Value> {
    timeout(Duration::from_secs(5), async {
        loop {
            let page = history(host, "n-a").await?;
            if page["summary"]["issue"]["input_id"] == expected {
                return Ok::<_, anyhow::Error>(page);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context(format!("waiting for issue {expected}"))?
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn lost_start_returns_after_end() -> Result<()> {
    answered_end(false).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn lost_start_lost_again_after_answered_end() -> Result<()> {
    answered_end(true).await
}

async fn answered_end(lost_again: bool) -> Result<()> {
    let root = tempfile::tempdir()?;
    let host = Process::start(&prepare(root.path())?).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    drop(ws);
    let lost = wait_start(&host, "n-a", "unknown").await?;
    let id = &lost["summary"]["start"]["attempt_id"];
    let mut ws = online(&host, &key, &enc).await?;
    let page = wait_for_issue(&host, id.as_str().unwrap()).await?;
    assert_eq!(page["summary"]["worker"]["attempt_id"], *id, "{page}");
    assert_eq!(page["summary"]["worker"]["state"], "unknown", "{page}");
    api(
        &host,
        &json!({"tag":"end_worker","operation":"end","session":"n-a","attempt_id":id}),
    )
    .await?;
    let end = workers::next(&mut ws, "hibernate_session").await?;
    send(&mut ws,json!({"type":"command_ack","command_id":end["command_id"],"session_id":"n-a","accepted":false,"reason":"session has no live worker"})).await?;
    let issue = format!("worker:force:{}", end["command_id"].as_str().unwrap());
    let page = wait_for_issue(&host, &issue).await?;
    assert_eq!(page["summary"]["worker"]["attempt_id"], *id, "{page}");
    assert!(
        timeout(Duration::from_secs(1), workers::ready(&mut ws, &start, "w"))
            .await
            .is_err()
    );
    let page = history(&host, "n-a").await?;
    assert!(
        page["summary"]["issue"]["reason"]
            .as_str()
            .is_some_and(|r| r.contains("End again")),
        "{page}"
    );
    assert_eq!(page["items"][0]["text"], "hello");
    assert_eq!(page["items"][0]["state"]["tag"], "held", "{page}");
    assert_eq!(page["summary"]["worker"]["attempt_id"], *id, "{page}");
    if lost_again {
        drop(ws);
        ws = online(&host, &key, &enc).await?;
        timeout(Duration::from_secs(4), async {
            loop {
                let page = history(&host, "n-a").await?;
                if page["summary"]["worker"]["state"] == "unknown" {
                    assert_eq!(
                        page["summary"]["issue"]["input_id"],
                        "worker:returned:end:n-a:1"
                    );
                    assert_eq!(page["summary"]["worker"]["attempt_id"], *id);
                    return Ok::<_, anyhow::Error>(());
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await??;
    }
    api(
        &host,
        &json!({"tag":"end_worker","operation":"again","session":"n-a","attempt_id":id}),
    )
    .await?;
    let second = workers::next(&mut ws, "hibernate_session").await?;
    assert_ne!(end["command_id"], second["command_id"]);
    assert_eq!(second["expected_worker_epoch"], "w");
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn lost_start_end_queued_offline() -> Result<()> {
    queued_end(false, "n-a").await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn lost_start_end_queued_across_restart() -> Result<()> {
    queued_end(true, "n-a").await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn lost_start_end_frees_only_place() -> Result<()> {
    queued_end(false, "n-b").await
}

async fn queued_end(restart: bool, next_session: &str) -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path(), None, 1)?;
    let mut host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    drop(ws);
    let lost = wait_start(&host, "n-a", "unknown").await?;
    let id = &lost["summary"]["start"]["attempt_id"];
    let ws = online(&host, &key, &enc).await?;
    wait_for_issue(&host, id.as_str().unwrap()).await?;
    drop(ws);
    tokio::time::sleep(Duration::from_millis(200)).await;
    api(
        &host,
        &json!({"tag":"end_worker","operation":"end","session":"n-a","attempt_id":id}),
    )
    .await?;
    wait_for_issue(&host, "end:n-a:1").await?;
    if restart {
        host.child.kill().await?;
        host = Process::start(&cfg).await?;
    }
    let mut w = snapshot(&start);
    w["generation"] = start["session"]["generation"].clone();
    let mut ws = workers::inventory(&host, &key, &enc, w).await?;
    event(&mut ws, 1, json!({"event":"status","state":"running"})).await?;
    let end = timeout(
        Duration::from_secs(4),
        workers::next(&mut ws, "hibernate_session"),
    )
    .await??;
    assert_eq!(end["command_id"], "end:n-a:1");
    assert_eq!(end["expected_worker_epoch"], "w");
    let mut ended = snapshot(&start);
    ended["generation"] = start["session"]["generation"].clone();
    ended["state"] = json!("exited");
    ended["exit_detail"] = json!("hibernated");
    send(&mut ws, json!({"type":"snapshot","worker":ended})).await?;
    timeout(Duration::from_secs(4), async {
        loop {
            let page = history(&host, "n-a").await?;
            if page["summary"]["worker"]["state"] == "ended"
                || page["summary"]["again"] == "offered"
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    if next_session == "n-b" {
        let mut other = create(next_session);
        other["operation"] = json!("other");
        api(&host, &other).await?;
        let next = workers::next(&mut ws, "ensure_session").await?;
        assert_eq!(next["session"]["session_id"], next_session);
        return host.stop().await;
    }
    let resume = json!({"tag":"resume","operation":"resume","session":"n-a"});
    slow::ask(&host, &resume).await?;
    let next = workers::next(&mut ws, "ensure_session").await?;
    let sent = workers::ready(&mut ws, &next, "w2").await?;
    assert_eq!(sent["content"][0]["text"], "hello");
    slow::ask(&host, &resume).await?;
    assert!(
        timeout(Duration::from_secs(1), workers::next(&mut ws, "prompt"))
            .await
            .is_err()
    );
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn sidebar_line_closed_forgets_background() -> Result<()> {
    let pressure = true;
    let root = tempfile::tempdir()?;
    let cfg = config(root.path(), (!pressure).then_some(100), 1)?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    let prompt = workers::ready(&mut ws, &start, "w").await?;
    let id = &prompt["command_id"];
    event(
        &mut ws,
        2,
        json!({"event":"agent_session_id","agent_session_id":"thread","materialized":true}),
    )
    .await?;
    event(
        &mut ws,
        3,
        json!({"event":"turn_started","command_id":id,"turn_id":id}),
    )
    .await?;

    event(&mut ws,4,json!({"event":"update","update":{"sessionUpdate":"cowboy_background_tasks","count":1,"workerPins":0}})).await?;
    let ask = json!({"tag":"history","session":"n-a"});
    for expected in [json!(1), Value::Null] {
        timeout(Duration::from_secs(3), async {
            loop {
                if api_reading(&host, &ask, "sidebar").await?["summary"]["background"] == expected {
                    return Ok::<_, anyhow::Error>(());
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .context(format!("expected background {expected}"))??;
        if expected == json!(1) {
            ws.close(None).await?;
        }
    }
    host.stop().await
}

/// Two places. A lost start has one, and the Machine has answered its End. An
/// idle worker has the other one and gives it to the session that waits.
#[tokio::test]
#[ignore = "staged Pack"]
async fn answered_end_of_a_lost_start_lets_an_idle_worker_yield() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path(), None, 1)?;
    let mut settings: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    settings["account"]["policy"]["limits"]["sessions_at_once"] = json!(2);
    fs::write(&cfg, settings.to_string())?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    let new = |s: &str| {
        let mut q = create(s);
        q["operation"] = json!(format!("first-{s}"));
        q
    };
    api(&host, &new("n-b")).await?;
    workers::next(&mut ws, "ensure_session").await?;
    drop(ws);
    let lost = wait_start(&host, "n-b", "unknown").await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &json!({"tag":"end_worker","operation":"end","session":"n-b","attempt_id":lost["summary"]["start"]["attempt_id"]})).await?;
    let end = workers::next(&mut ws, "hibernate_session").await?;
    send(&mut ws,json!({"type":"command_ack","command_id":end["command_id"],"session_id":"n-b","accepted":false,"reason":"session has no live worker"})).await?;
    api(&host, &new("n-a")).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    let prompt = workers::ready(&mut ws, &start, "w").await?;
    let id = &prompt["command_id"];
    for (seq, body) in [
        (
            2,
            json!({"event":"agent_session_id","agent_session_id":"thread","materialized":true}),
        ),
        (
            3,
            json!({"event":"turn_started","command_id":id,"turn_id":id}),
        ),
        (
            4,
            json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
        ),
    ] {
        event(&mut ws, seq, body).await?;
    }
    api(&host, &new("n-c")).await?;
    let sleep = workers::next(&mut ws, "hibernate_session").await?;
    assert_eq!(sleep["session_id"], "n-a");
    let mut ended = snapshot(&start);
    ended["state"] = json!("exited");
    ended["exit_detail"] = json!("hibernated");
    ended["last_runtime_seq"] = json!(4);
    send(&mut ws, json!({"type":"snapshot","worker":ended})).await?;
    let next = workers::next(&mut ws, "ensure_session").await?;
    assert_eq!(next["session"]["session_id"], "n-c");
    // The lost start is still unknown. Only its silence settles it.
    assert_eq!(
        history(&host, "n-b").await?["summary"]["start"]["tag"],
        "unknown"
    );
    host.stop().await
}
