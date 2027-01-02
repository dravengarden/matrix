use super::*;
use idle_recovery::*;

pub(super) fn change(tag: &str, operation: &str) -> Value {
    json!({"tag":tag,"session":"n-a","operation":operation})
}
pub(in crate::websocket) async fn refused(
    host: &Process,
    request: &Value,
    why: &str,
) -> Result<()> {
    let error = format!("{:?}", api(host, request).await.unwrap_err());
    ensure!(error.contains(why), "{error}");
    Ok(())
}
/// Accepted as soon as the evidence before it was processed.
pub(in crate::websocket) async fn soon(host: &Process, request: &Value) -> Result<Value> {
    let mut last = String::new();
    for () in asking() {
        match api(host, request).await {
            Ok(receipt) => return Ok(receipt),
            Err(error) => last = format!("{error:#}"),
        }
        clock::sleep(Duration::from_millis(20)).await;
    }
    anyhow::bail!(last)
}
pub(super) fn older(root: &Path) -> Result<String> {
    // The fixture is still writing. Snapshot one committed SQLite state
    // instead of racing the creation and removal of its rollback journal.
    use rusqlite::{Connection, OpenFlags, backup::Backup};
    let copy = tempfile::tempdir()?;
    {
        let source = Connection::open_with_flags(
            root.join("ledger/ledger.sqlite"),
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .context("open fixture ledger for rollback check")?;
        let mut target = Connection::open(copy.path().join("ledger.sqlite"))?;
        Backup::new(&source, &mut target)?
            .run_to_completion(128, Duration::from_millis(5), None)
            .context("snapshot fixture ledger for rollback check")?;
    }
    // Nextest knows where it is now, also outside the mount of tools/warm.py.
    let program = std::env::var_os("NEXTEST_BIN_EXE_service")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_service").into());
    let run = std::process::Command::new(program)
        .arg("--check-call-rollback")
        .arg(copy.path())
        .output()
        .context("run rollback check on fixture snapshot")?;
    ensure!(
        run.status.success() || !run.stderr.is_empty(),
        "rollback check failed without a reason"
    );
    Ok(String::from_utf8(run.stderr)?)
}
/// Every step can be the last one before a kill. The worker's own state
/// survives it, as it does on a Machine.
pub(super) async fn again(l: &mut Lab, now: bool, inventory: Vec<Value>) -> Result<()> {
    if now {
        l.host.child.kill().await?;
        l.host = Process::start(&l.cfg).await?;
        l.ws = line(&l.host, &l.key, &l.enc, inventory).await?;
    }
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn trash_frees_the_place() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    finish(&mut l).await?;
    let token = admin(&l.cfg, "issue", "session", "n-a").await?;
    for tag in ["trash", "restore_shown"] {
        let (status, body) = l
            .host
            .request(
                service::PATH,
                Some(&change(tag, "agent").to_string()),
                &format!("Authorization: Bearer {token}\r\n"),
            )
            .await?;
        assert_eq!(status, 409, "{body}");
        assert!(body.contains("person required"), "{body}");
    }
    let receipt = soon(&l.host, &change("trash", "away")).await?;
    let sleep = workers::next(&mut l.ws, "hibernate_session").await?;
    assert_eq!(sleep["expected_worker_epoch"], "w");
    assert_eq!(api(&l.host, &change("trash", "away")).await?, receipt);
    refused(&l.host, &more("later"), "in Trash").await?;
    let page = history(&l.host, "n-a").await?;
    assert!(page["summary"]["trashed_ms"].as_u64().is_some(), "{page}");
    // The place goes to the next session.
    api(&l.host, &create("n-b")).await?;
    send(
        &mut l.ws,
        json!({"type":"snapshot","worker":slept(&l.start,4)}),
    )
    .await?;
    let other = workers::next(&mut l.ws, "ensure_session").await?;
    assert_eq!(other["session"]["session_id"], "n-b");
    api(&l.host, &change("restore_shown", "back")).await?;
    // A late copy of the first change does not put it back.
    api(&l.host, &change("trash", "away")).await?;
    let page = history(&l.host, "n-a").await?;
    assert!(page["summary"]["trashed_ms"].is_null(), "{page}");
    l.host.stop().await
}

/// A stop, then Trash with a waiting prompt, with a kill before one step.
async fn waiting(kill: usize) -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    // The Machine has sent turn_started. Wait for the host to observe it
    // before asserting the running-turn refusal that precedes Stop.
    super::pausing::running(&l, "first").await?;
    api(&l.host, &more("second")).await?;
    refused(&l.host, &change("trash", "away"), "a turn is running").await?;
    soon(
        &l.host,
        &json!({"tag":"stop","session":"n-a","operation":"halt","prompt":"first"}),
    )
    .await?;
    workers::next(&mut l.ws, "cancel_turn").await?;
    finish(&mut l).await?;
    soon(&l.host, &change("trash", "away")).await?;
    let alive = vec![worker(&l.start, 4)];
    let gone = vec![slept(&l.start, 4)];
    again(&mut l, kill == 0, alive).await?;
    workers::next(&mut l.ws, "hibernate_session").await?;
    if kill == 1 {
        again(&mut l, true, gone.clone()).await?;
    } else {
        send(&mut l.ws, json!({"type":"snapshot","worker":gone[0]})).await?;
    }
    awaited(async {
        while history(&l.host, "n-a").await?["summary"]["worker"]["state"] != "ended" {
            clock::sleep(Duration::from_millis(20)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await?;
    again(&mut l, kill == 2, gone.clone()).await?;
    quiet(&mut l.ws).await?;
    let page = history(&l.host, "n-a").await?;
    assert_eq!(page["summary"]["queued"], 1, "{page}");
    assert_eq!(older(l.root())?, "");
    api(&l.host, &change("restore_shown", "back")).await?;
    again(&mut l, kill == 3, gone.clone()).await?;
    quiet(&mut l.ws).await?;
    // The waiting prompt keeps its place before the one that starts again.
    soon(&l.host, &more("third")).await?;
    let next = workers::next(&mut l.ws, "ensure_session").await?;
    assert_eq!(next["session"]["agent_session_id"], "thread");
    if kill == 4 {
        let mut started = worker(&next, 0);
        started["worker_epoch"] = json!("w2");
        started["generation"] = next["session"]["generation"].clone();
        again(&mut l, true, vec![started]).await?;
    }
    let prompt = workers::ready(&mut l.ws, &next, "w2").await?;
    assert_eq!(prompt["content"][0]["text"], "second");
    api(&l.host, &more("third")).await?;
    let id = &prompt["command_id"];
    for (seq, body) in [
        (
            2,
            json!({"event":"turn_started","command_id":id,"turn_id":id}),
        ),
        (
            3,
            json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
        ),
    ] {
        send(&mut l.ws, json!({"type":"worker_event","session_id":"n-a","worker_epoch":"w2","runtime_seq":seq,"event":body})).await?;
    }
    let prompt = workers::next(&mut l.ws, "prompt").await?;
    assert_eq!(prompt["content"][0]["text"], "third");
    quiet(&mut l.ws).await?;
    l.host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn trash_keeps_waiting_prompts() -> Result<()> {
    waiting(usize::MAX).await
}
#[tasks::test]
#[ignore = "staged Pack"]
async fn trash_survives_a_kill_at_each_step() -> Result<()> {
    for kill in 0..5 {
        waiting(kill).await.context(format!("kill {kill}"))?;
    }
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn trash_holds_a_start_that_waits() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path(), None, 1)?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    api(&host, &create("n-a")).await?;
    refused(&host, &change("trash", "away"), "not available").await?;
    let mut host = host;
    host.child.kill().await?;
    let mut settings: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    settings["trash"] = json!(true);
    fs::write(&cfg, settings.to_string())?;
    let host = Process::start(&cfg).await?;
    api(&host, &change("trash", "away")).await?;
    let told = older(root.path())?;
    assert!(told.contains("no Trash") && told.contains("n-a"), "{told}");
    let mut ws = line(&host, &key, &enc, vec![]).await?;
    quiet(&mut ws).await?;
    api(&host, &change("restore_shown", "back")).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    assert_eq!(
        workers::ready(&mut ws, &start, "w").await?["content"][0]["text"],
        "hello"
    );
    assert_eq!(older(root.path())?, "");
    host.stop().await
}

/// Restored and used while the worker is still on its way out.
#[tasks::test]
#[ignore = "staged Pack"]
async fn trash_restored_before_the_worker_ended() -> Result<()> {
    for stop in [false, true] {
        let mut l = lab_with(600_000, false, true).await?;
        if stop {
            soon(
                &l.host,
                &json!({"tag":"stop","session":"n-a","operation":"halt","prompt":"first"}),
            )
            .await?;
            workers::next(&mut l.ws, "cancel_turn").await?;
        }
        finish(&mut l).await?;
        soon(&l.host, &change("trash", "away")).await?;
        workers::next(&mut l.ws, "hibernate_session").await?;
        api(&l.host, &change("restore_shown", "back")).await?;
        if stop {
            let busy = api_once(&l.host, &more("later")).await.unwrap_err();
            ensure!(busy.to_string().contains("session busy"), "{busy}");
        } else {
            api(&l.host, &more("later")).await?;
        }
        quiet(&mut l.ws).await?;
        send(
            &mut l.ws,
            json!({"type":"snapshot","worker":slept(&l.start,4)}),
        )
        .await?;
        if stop {
            soon(&l.host, &more("later")).await?;
        }
        let next = workers::next(&mut l.ws, "ensure_session").await?;
        assert_eq!(next["session"]["agent_session_id"], "thread");
        let prompt = workers::ready(&mut l.ws, &next, "w2").await?;
        assert_eq!(prompt["content"][0]["text"], "later");
        quiet(&mut l.ws).await?;
        l.host.stop().await?;
    }
    Ok(())
}
