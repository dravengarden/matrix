use super::*;
async fn frames(ws: &mut Socket, ms: u64) -> Result<Vec<Value>> {
    let end = tokio::time::Instant::now() + Duration::from_millis(ms);
    let mut out = vec![];
    while let Ok(f) = tokio::time::timeout_at(end, read(ws)).await {
        // read() gives up after 4 quiet seconds.
        let f = match f {
            Err(error) if error.is::<tokio::time::error::Elapsed>() => continue,
            frame => frame?,
        };
        if f["frame"]["type"] == "core_command" {
            out.push(f["frame"]["command"].clone());
        }
    }
    Ok(out)
}
async fn line(host: &Process, key: &Path, enc: &str, w: Vec<Value>) -> Result<Socket> {
    let mut ws = dial(host, key, enc).await?;
    let hello = read(&mut ws).await?;
    read(&mut ws).await?;
    let mut inv = frame("runtime");
    inv["frame"]["controller_epoch"] = hello["controller_epoch"].clone();
    inv["frame"]["workers"] = json!(w);
    ws.send(Message::Text(inv.to_string().into())).await?;
    Ok(ws)
}
fn kinds(f: &[Value]) -> Vec<String> {
    f.iter()
        .map(|c| c["command"].as_str().unwrap().to_owned())
        .collect()
}
struct Lab {
    _root: tempfile::TempDir,
    cfg: PathBuf,
    host: Process,
    key: PathBuf,
    enc: String,
    ws: Socket,
    start: Value,
}
// One finished turn: worker "w", sequence 4, thread "thread".
async fn lab(idle: u64) -> Result<Lab> {
    lab_owned(idle, false).await
}
async fn lab_owned(idle: u64, child: bool) -> Result<Lab> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path(), Some(idle), 1)?;
    if child {
        let mut settings: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
        settings["agent_calls"] = json!({"mode":"tasks"});
        fs::write(&cfg, settings.to_string())?;
    }
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    if child {
        let token = admin(&cfg, "issue", "session", "n-parent").await?;
        let (status, body) = host
            .request(
                service::PATH,
                Some(&create("n-a").to_string()),
                &format!("Authorization: Bearer {token}\r\n"),
            )
            .await?;
        ensure!(status == 200, "child create {status} {body}");
    } else {
        api(&host, &create("n-a")).await?;
    }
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
    event(
        &mut ws,
        4,
        json!({"event":"turn_ended","turn_id":id,"stop_reason":"end_turn"}),
    )
    .await?;
    Ok(Lab {
        _root: root,
        cfg,
        host,
        key,
        enc,
        ws,
        start,
    })
}
fn worker(start: &Value, seq: u64) -> Value {
    let mut w = snapshot(start);
    w["last_runtime_seq"] = json!(seq);
    w["agent_session_id"] = json!("thread");
    w
}
fn slept(start: &Value, seq: u64) -> Value {
    let mut w = worker(start, seq);
    w["state"] = json!("exited");
    w["exit_detail"] = json!("hibernated");
    w
}
fn more(op: &str) -> Value {
    json!({"tag":"prompt","session":"n-a","operation":op,"text":op})
}

async fn quiet(ws: &mut Socket) -> Result<()> {
    let seen = kinds(&frames(ws, 350).await?);
    ensure!(seen.is_empty(), "{seen:?}");
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn refusal_returns_the_worker_without_repeating_end() -> Result<()> {
    let mut l = lab(100).await?;
    let c = workers::next(&mut l.ws, "hibernate_session").await?;
    send(&mut l.ws,json!({"type":"command_ack","command_id":c["command_id"],"session_id":"n-a","accepted":false,"reason":"session is busy"})).await?;
    quiet(&mut l.ws).await?;
    api(&l.host, &more("later")).await?;
    let prompt = workers::next(&mut l.ws, "prompt").await?;
    assert_eq!(prompt["content"][0]["text"], "later");
    quiet(&mut l.ws).await?;
    l.host.stop().await
}

async fn interrupted(alive: Option<bool>) -> Result<()> {
    let mut l = lab(100).await?;
    workers::next(&mut l.ws, "hibernate_session").await?;
    l.host.child.kill().await?;
    drop(l.ws);
    let host = Process::start(&l.cfg).await?;
    api(&host, &more("later")).await?;
    let page = history(&host, "n-a").await?;
    assert_eq!(page["items"][1]["text"], "later");
    let inv = match alive {
        Some(true) => vec![worker(&l.start, 4)],
        Some(false) => vec![slept(&l.start, 4)],
        None => vec![],
    };
    let mut ws = line(&host, &l.key, &l.enc, inv).await?;
    let prompt = match alive {
        Some(true) => workers::next(&mut ws, "prompt").await?,
        Some(false) => {
            let start = workers::next(&mut ws, "ensure_session").await?;
            assert_eq!(start["session"]["agent_session_id"], "thread");
            workers::ready(&mut ws, &start, "w2").await?
        }
        None => {
            quiet(&mut ws).await?;
            let page = history(&host, "n-a").await?;
            assert!(
                page["summary"]["issue"]["reason"]
                    .as_str()
                    .is_some_and(|r| r.contains("hibernat")),
                "{page}"
            );
            send(
                &mut ws,
                json!({"type":"snapshot","worker":worker(&l.start,4)}),
            )
            .await?;
            workers::next(&mut ws, "prompt").await?
        }
    };
    assert_eq!(prompt["content"][0]["text"], "later");
    api(&host, &more("later")).await?;
    quiet(&mut ws).await?;
    host.stop().await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn alive_after_kill() -> Result<()> {
    interrupted(Some(true)).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn hibernated_after_kill() -> Result<()> {
    interrupted(Some(false)).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn missing_after_kill() -> Result<()> {
    interrupted(None).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn brake_expires_without_restart() -> Result<()> {
    let mut l = lab(100).await?;
    workers::next(&mut l.ws, "hibernate_session").await?;
    send(
        &mut l.ws,
        json!({"type":"snapshot","worker":slept(&l.start,4)}),
    )
    .await?;
    tokio::time::sleep(Duration::from_millis(500)).await;
    drop(l.ws);
    api(&l.host, &more("later")).await?;
    let mut host = l.host;
    for _ in 0..3 {
        host.child.kill().await?;
        host = Process::start(&l.cfg).await?;
    }
    let mut ws = line(&host, &l.key, &l.enc, vec![]).await?;
    quiet(&mut ws).await?;
    let page = history(&host, "n-a").await?;
    let start = &page["summary"]["start"];
    assert!(frames(&mut ws, 8000).await?.is_empty());
    let f = frames(&mut ws, 4000).await?;
    assert_eq!(start["tag"], "waiting", "{page}, commands {:?}", kinds(&f));
    assert!(
        start["reason"]
            .as_str()
            .unwrap()
            .contains("waiting after crashes until "),
        "{start}"
    );
    assert_eq!(kinds(&f), ["ensure_session"]);
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn line_loss_keeps_edited_queue_until_same_worker_returns() -> Result<()> {
    let mut l = lab(100).await?;
    let end = workers::next(&mut l.ws, "hibernate_session").await?;
    api(&l.host, &more("withdrawn")).await?;
    api(&l.host, &more("later")).await?;
    api(
        &l.host,
        &json!({"tag":"withdraw","session":"n-a","operation":"remove","prompt":"withdrawn"}),
    )
    .await?;
    // An ambiguous reply, a refusal for the wrong attempt, and a pre-End
    // snapshot on the same line cannot undo this request.
    for (id, reason) in [
        (&end["command_id"], "stop unconfirmed"),
        (&json!("end:idle:other:1"), "session is busy"),
    ] {
        send(&mut l.ws,json!({"type":"command_ack","session_id":"n-a","command_id":id,"accepted":false,"reason":reason})).await?;
    }
    send(
        &mut l.ws,
        json!({"type":"snapshot","worker":worker(&l.start,4)}),
    )
    .await?;
    quiet(&mut l.ws).await?;
    drop(l.ws);
    let mut ws = line(&l.host, &l.key, &l.enc, vec![worker(&l.start, 4)]).await?;
    let prompt = workers::next(&mut ws, "prompt").await?;
    assert_eq!(prompt["content"][0]["text"], "later");
    quiet(&mut ws).await?;
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn late_refusal_after_restart_cannot_repeat_the_prompt() -> Result<()> {
    let mut l = lab(100).await?;
    let end = workers::next(&mut l.ws, "hibernate_session").await?;
    api(&l.host, &more("later")).await?;
    l.host.child.kill().await?;
    drop(l.ws);
    let host = Process::start(&l.cfg).await?;
    let mut ws = line(&host, &l.key, &l.enc, vec![]).await?;
    quiet(&mut ws).await?;
    send(
        &mut ws,
        json!({"type":"snapshot","worker":worker(&l.start,4)}),
    )
    .await?;
    assert_eq!(
        workers::next(&mut ws, "prompt").await?["content"][0]["text"],
        "later"
    );
    send(&mut ws,json!({"type":"command_ack","session_id":"n-a","command_id":end["command_id"],"accepted":false,"reason":"session is busy"})).await?;
    quiet(&mut ws).await?;
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn brake_expiry_cannot_release_an_account_hold() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path(), None, 1)?;
    let mut host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    let prompt = workers::ready(&mut ws, &start, "w").await?;
    let id = &prompt["command_id"];
    event(
        &mut ws,
        2,
        json!({"event":"turn_started","command_id":id,"turn_id":id}),
    )
    .await?;
    event(&mut ws,3,json!({"event":"turn_ended","turn_id":id,"stop_reason":r#"error: Internal error: {"codexErrorInfo":"misalignmentPolicyViolation"}"#})).await?;
    let holds = wait_holds(&host).await?;
    workers::next(&mut ws, "hibernate_session").await?;
    send(&mut ws, json!({"type":"snapshot","worker":slept(&start,3)})).await?;
    api(&host, &create("n-b")).await?;
    drop(ws);
    for _ in 0..3 {
        host.child.kill().await?;
        host = Process::start(&cfg).await?;
    }
    let mut ws = line(&host, &key, &enc, vec![]).await?;
    assert!(frames(&mut ws, 11500).await?.is_empty());
    assert_eq!(
        history(&host, "n-b").await?["summary"]["start"]["tag"],
        "held"
    );
    for h in holds {
        account_request(
            &host,
            json!({"tag":"release","id":h["id"],"reason":h["reason"]}),
        )
        .await?;
    }
    assert_eq!(
        workers::next(&mut ws, "ensure_session").await?["session"]["session_id"],
        "n-b"
    );
    host.stop().await
}

// Hold the test host between the durable idle decision and the first claim.
#[tokio::test]
#[ignore = "staged Pack"]
async fn before_claim_live_inventory_withdraws_unsent_idle_end() -> Result<()> {
    let mut l = lab(750).await?;
    let db = rusqlite::Connection::open(l._root.path().join("ledger/ledger.sqlite"))?;
    db.execute_batch(
        "CREATE TRIGGER pause_sleep BEFORE INSERT ON attempts
        WHEN NEW.attempt_id GLOB 'end:idle:*' BEGIN SELECT RAISE(ABORT,'before claim'); END;",
    )?;
    timeout(Duration::from_secs(5), async {
        while !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM service_ends WHERE session='n-a')",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    l.host.child.kill().await?;
    drop(l.ws);
    db.execute_batch("DROP TRIGGER pause_sleep")?;
    drop(db);
    let host = Process::start(&l.cfg).await?;
    api(&host, &more("later")).await?;
    let mut ws = line(&host, &l.key, &l.enc, vec![worker(&l.start, 4)]).await?;
    assert_eq!(
        workers::next(&mut ws, "prompt").await?["content"][0]["text"],
        "later"
    );
    quiet(&mut ws).await?;
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn exit_event_alone_does_not_restart_the_worker() -> Result<()> {
    resume_after_confirmation(lab(100).await?).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn child_wakes_for_person_after_confirmed_idle() -> Result<()> {
    resume_after_confirmation(lab_owned(100, true).await?).await
}

async fn resume_after_confirmation(mut l: Lab) -> Result<()> {
    workers::next(&mut l.ws, "hibernate_session").await?;
    api(&l.host, &more("later")).await?;
    event(&mut l.ws, 5, json!({"event":"status","state":"exited"})).await?;
    quiet(&mut l.ws).await?;
    send(
        &mut l.ws,
        json!({"type":"snapshot","worker":slept(&l.start,5)}),
    )
    .await?;
    let next = workers::next(&mut l.ws, "ensure_session").await?;
    assert_eq!(next["session"]["agent_session_id"], "thread");
    assert_eq!(
        workers::ready(&mut l.ws, &next, "w2").await?["content"][0]["text"],
        "later"
    );
    quiet(&mut l.ws).await?;
    l.host.stop().await
}
