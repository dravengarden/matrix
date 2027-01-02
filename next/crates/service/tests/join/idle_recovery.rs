use super::*;
pub(in crate::websocket) async fn frames(ws: &mut Socket, ms: u64) -> Result<Vec<Value>> {
    let end = clock::Instant::now() + Duration::from_millis(ms);
    let mut out = vec![];
    while let Ok(f) = clock::timeout_at(end, read(ws)).await {
        let f = f?;
        if f["frame"]["type"] == "core_command" {
            out.push(f["frame"]["command"].clone());
        }
    }
    Ok(out)
}
pub(in crate::websocket) async fn line(
    host: &Process,
    key: &Path,
    enc: &str,
    w: Vec<Value>,
) -> Result<Socket> {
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
pub(super) struct Lab {
    _root: tempfile::TempDir,
    pub(super) cfg: PathBuf,
    pub(super) host: Process,
    pub(super) key: PathBuf,
    pub(super) enc: String,
    pub(super) ws: Socket,
    pub(super) start: Value,
}
impl Lab {
    pub(super) fn root(&self) -> &Path {
        self._root.path()
    }
}
// One finished turn: worker "w", sequence 4, thread "thread".
async fn lab(idle: u64) -> Result<Lab> {
    lab_owned(idle, false).await
}
async fn lab_owned(idle: u64, child: bool) -> Result<Lab> {
    let mut l = lab_with(idle, child, false).await?;
    finish(&mut l).await?;
    Ok(l)
}
pub(super) async fn finish(l: &mut Lab) -> Result<()> {
    let id = &l.start["turn"];
    event(
        &mut l.ws,
        4,
        json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
    )
    .await
}
// As above, with the turn still running.
pub(super) async fn lab_with(idle: u64, child: bool, trash: bool) -> Result<Lab> {
    configured_lab(idle, child, trash, false).await
}

pub(super) async fn configured_lab(
    idle: u64,
    child: bool,
    trash: bool,
    folder_trash: bool,
) -> Result<Lab> {
    lab_of("codex", idle, child, trash, folder_trash, |_| {}).await
}
pub(super) async fn lab_of(
    provider: &str,
    idle: u64,
    child: bool,
    trash: bool,
    folder_trash: bool,
    change: impl FnOnce(&mut Value),
) -> Result<Lab> {
    let root = tempfile::tempdir()?;
    let cfg = config_for(root.path(), provider, Some(idle), 1)?;
    if child || trash {
        let mut settings: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
        if child {
            settings["agent_calls"] = json!({"mode":"tasks"});
        }
        if folder_trash {
            settings["folders"] = json!(true);
            settings["folder_trash"] = json!(true);
        }
        settings["trash"] = json!(trash);
        settings["hibernate"] = json!(trash);
        settings["session_reload"] = json!(trash);
        settings["queue_control"] = json!(trash);
        settings["queue_lease"] = json!(trash);
        settings["send_first"] = json!(trash);
        settings["drafts"] = json!(trash);
        settings["move_draft"] = json!(trash);
        settings["schedule_draft"] = json!(trash);
        settings["draft_library"] = json!(trash);
        settings["clear_conversation"] = json!(trash);
        settings["uploads"] = json!(trash);
        settings["delete_permanently"] = json!(trash);
        settings["empty_trash"] = json!(trash);
        fs::write(&cfg, settings.to_string())?;
    }
    let mut settings: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    if provider == "antigravity" {
        settings["floors"] = json!({"fixture":crate::floor::set(root.path())?});
    }
    change(&mut settings);
    fs::write(&cfg, settings.to_string())?;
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
        let mut create = create("n-a");
        create["provider"] = json!(provider);
        api(&host, &create).await?;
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
    // History already shows "running" once the write succeeds. Wait for
    // the actor to consume turn_started too, or the test's next request
    // can race that revision and get a legitimate busy refusal.
    let db = rusqlite::Connection::open(root.path().join("ledger/ledger.sqlite"))?;
    awaited(async {
        while !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM service_begin b
             JOIN log l ON l.input_id='result:written:' || b.attempt
             WHERE b.session='n-a' AND b.worker='w' AND b.attempt=?)",
            [id.as_str().context("missing first prompt attempt")?],
            |r| r.get::<_, bool>(0),
        )? {
            clock::sleep(Duration::from_millis(10)).await;
        }
        anyhow::Ok(())
    })
    .await
    .context("waiting for turn_started")?;
    drop(db);
    let mut start = start;
    start["turn"] = id.clone();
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
pub(super) fn worker(start: &Value, seq: u64) -> Value {
    let mut w = snapshot(start);
    w["last_runtime_seq"] = json!(seq);
    w["agent_session_id"] = json!("thread");
    w
}
pub(super) fn slept(start: &Value, seq: u64) -> Value {
    let mut w = worker(start, seq);
    w["state"] = json!("exited");
    w["exit_detail"] = json!("hibernated");
    w
}
pub(super) fn more(op: &str) -> Value {
    json!({"tag":"prompt","session":"n-a","operation":op,"text":op})
}

pub(super) async fn quiet(ws: &mut Socket) -> Result<()> {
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

/// The Machine lists the worker after it was asked to end it. It is asked
/// again, and answers that the worker works.
async fn still_works(ws: &mut Socket, end: &Value) -> Result<Value> {
    let again = workers::next(ws, "hibernate_session").await?;
    assert_eq!(&again, end);
    send(ws, json!({"type":"command_ack","session_id":"n-a","command_id":end["command_id"],"accepted":false,"reason":"session is busy"})).await?;
    workers::next(ws, "prompt").await
}

async fn interrupted(alive: Option<bool>) -> Result<()> {
    let mut l = lab(100).await?;
    let end = workers::next(&mut l.ws, "hibernate_session").await?;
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
        _ if alive.is_some() => {
            // The Machine may still be stopping the worker that it lists. Its
            // exit was no planned one before, and the prompt stayed here.
            if alive == Some(true) {
                assert_eq!(workers::next(&mut ws, "hibernate_session").await?, end);
                event(&mut ws, 5, json!({"event":"status","state":"exited"})).await?;
                quiet(&mut ws).await?;
                send(
                    &mut ws,
                    json!({"type":"snapshot","worker":slept(&l.start,5)}),
                )
                .await?;
            }
            let start = workers::next(&mut ws, "ensure_session").await?;
            assert_eq!(start["session"]["agent_session_id"], "thread");
            workers::ready(&mut ws, &start, "w2").await?
        }
        _ => {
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
            still_works(&mut ws, &end).await?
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
    brake_wake(false).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn brake_covers_a_prompt_queued_during_hibernation() -> Result<()> {
    brake_wake(true).await
}

// A snapshot can arrive at the link before the Pack has applied the exit.
// Wait for both pieces of evidence for this worker, even on a busy host.
pub(super) async fn confirmed_sleep(root: &Path) -> Result<()> {
    let db = rusqlite::Connection::open(root.join("ledger/ledger.sqlite"))?;
    awaited(async {
        while !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM service_runs JOIN service_hibernated USING(session,worker)
             WHERE session='n-a' AND worker='w' AND exited=1 AND restart=1)",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            clock::sleep(Duration::from_millis(15)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await
}

fn account_snapshot(root: &Path) -> Result<account_authority::State> {
    let db = rusqlite::Connection::open(root.join("ledger/ledger.sqlite"))?;
    let bytes: Vec<u8> = db.query_row(
        "SELECT state FROM snapshots WHERE scope='fixture'",
        [],
        |r| r.get(0),
    )?;
    account_authority::State::read(&bytes).map_err(anyhow::Error::msg)
}

async fn brake_wake(deferred: bool) -> Result<()> {
    let mut l = lab(100).await?;
    workers::next(&mut l.ws, "hibernate_session").await?;
    let asleep = slept(&l.start, 4);
    if deferred {
        api(&l.host, &more("later")).await?;
    } else {
        send(&mut l.ws, json!({"type":"snapshot","worker":asleep})).await?;
        confirmed_sleep(l.root()).await?;
    }
    let mut host = l.host;
    for crash in 1..=3 {
        host.child.kill().await?;
        host = Process::start(&l.cfg).await?;
        // With no Machine connected, the next start cannot race the disconnect.
        if crash == 1 && !deferred {
            api(&host, &more("later")).await?;
        }
    }
    let root = l._root.path();
    let state = account_snapshot(root)?;
    assert!(state.looping);
    let deadline = state.opened.context("missing brake origin")?.up_ms + policy().brake_window_ms;
    let mut ws = line(
        &host,
        &l.key,
        &l.enc,
        deferred.then_some(asleep).into_iter().collect(),
    )
    .await?;
    if deferred {
        confirmed_sleep(root).await?;
    }
    let page = history(&host, "n-a").await?;
    let start = &page["summary"]["start"];
    let remaining = deadline
        .checked_sub(Time.now().up_ms)
        .context("missed brake window")?;
    assert!(
        frames(&mut ws, remaining.saturating_sub(1000))
            .await?
            .is_empty()
    );
    let mut changes = watch(&host).await?;
    let next = workers::next(&mut ws, "ensure_session").await?;
    assert!(
        heard(&mut changes, 300)
            .await
            .contains(&json!({"session":"n-a"}).to_string())
    );
    assert_eq!(next["session"]["agent_session_id"], "thread");
    let prompt = workers::ready(&mut ws, &next, "w2").await?;
    assert_eq!(prompt["content"][0]["text"], "later");
    quiet(&mut ws).await?;
    // A slow reader can see an early command late. Check the authority's
    // durable timestamp for the one new start, independent of socket timing.
    let after = account_snapshot(root)?;
    assert_eq!(after.starts.len(), state.starts.len() + 1);
    let admitted = after.starts.last().context("missing start")?.up_ms;
    assert!(
        admitted >= deadline,
        "admitted {admitted} before {deadline}"
    );
    assert_eq!(
        start["tag"], "waiting",
        "{page}, admitted {admitted}, deadline {deadline}"
    );
    assert!(
        start["reason"]
            .as_str()
            .unwrap()
            .contains("waiting after crashes until "),
        "{start}"
    );
    assert_eq!(page["items"][1]["state"]["tag"], "waiting", "{page}");
    assert!(
        !page["items"][1]["state"]
            .to_string()
            .contains("person to resume"),
        "{page}"
    );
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
    let issue =
        async |host: &Process| anyhow::Ok(history(host, "n-a").await?["summary"]["issue"].clone());
    assert_eq!(issue(&l.host).await?["state"], "waiting");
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
    let mut changes = watch(&l.host).await?;
    drop(l.ws);
    awaited(async {
        while !issue(&l.host).await?["reason"]
            .as_str()
            .is_some_and(|r| r.contains("disconnected"))
        {
            use tokio::io::AsyncBufReadExt;
            changes.read_line(&mut String::new()).await?;
        }
        anyhow::Ok(())
    })
    .await?;
    let mut ws = line(&l.host, &l.key, &l.enc, vec![worker(&l.start, 4)]).await?;
    let prompt = still_works(&mut ws, &end).await?;
    assert_eq!(prompt["content"][0]["text"], "later");
    assert!(issue(&l.host).await?.is_null());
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
        still_works(&mut ws, &end).await?["content"][0]["text"],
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
    let mut changes = watch(&host).await?;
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
    assert!(
        heard(&mut changes, 300)
            .await
            .contains(&json!({"session":"n-b"}).to_string())
    );
    host.stop().await
}

/// Another session waits for the only place. The stopped one gives it away
/// and starts again with the person's next prompt, never by itself.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_stopped_session_keeps_no_place_from_another_one() -> Result<()> {
    let mut l = lab_with(600_000, false, false).await?;
    let stop = json!({"tag":"stop","session":"n-a","operation":"halt","prompt":"first"});
    awaited(async {
        while api(&l.host, &stop).await.is_err() {
            clock::sleep(Duration::from_millis(15)).await;
        }
    })
    .await;
    workers::next(&mut l.ws, "cancel_turn").await?;
    finish(&mut l).await?;
    quiet(&mut l.ws).await?;
    api(&l.host, &create("n-b")).await?;
    let sleep = workers::next(&mut l.ws, "hibernate_session").await?;
    assert_eq!(sleep["session_id"], "n-a");
    send(
        &mut l.ws,
        json!({"type":"snapshot","worker":slept(&l.start,4)}),
    )
    .await?;
    let other = workers::next(&mut l.ws, "ensure_session").await?;
    assert_eq!(other["session"]["session_id"], "n-b");
    quiet(&mut l.ws).await?;
    api(&l.host, &more("later")).await?;
    let page = wait_start(&l.host, "n-a", "waiting").await?;
    let reason = page["summary"]["start"]["reason"].as_str();
    assert!(reason.is_some_and(|r| r.contains("n-b")), "{page}");
    l.host.stop().await
}

/// A prompt sent during the hold stays in the queue. The worker can still give
/// its place away, and the release starts it again for this prompt, once.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_held_prompt_keeps_no_place_and_runs_after_the_release() -> Result<()> {
    held_wake(false).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn a_held_prompt_after_confirmed_sleep_runs_after_release() -> Result<()> {
    held_wake(true).await
}

async fn hibernate_held(l: &mut Lab) -> Result<()> {
    workers::next(&mut l.ws, "hibernate_session").await?;
    send(
        &mut l.ws,
        json!({"type":"snapshot","worker":slept(&l.start,4)}),
    )
    .await?;
    confirmed_sleep(l.root()).await
}

async fn held_wake(asleep: bool) -> Result<()> {
    let mut l = lab_with(1500, false, false).await?;
    let id = &l.start["turn"];
    event(&mut l.ws,4,json!({"event":"turn_ended","turn_id":id,"stop_reason":r#"error: Internal error: {"codexErrorInfo":"usageLimitExceeded"}"#})).await?;
    let holds = wait_holds(&l.host).await?;
    // The hold comes before the end of the refused turn is recorded.
    awaited(async {
        while history(&l.host, "n-a").await?["items"][0]["state"]["tag"] == "running" {
            clock::sleep(Duration::from_millis(15)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await?;
    if asleep {
        hibernate_held(&mut l).await?;
    }
    api(&l.host, &more("later")).await?;
    let page = history(&l.host, "n-a").await?;
    assert_eq!(page["items"][1]["state"]["tag"], "waiting", "{page}");
    let reason = page["items"][1]["state"]["reason"]["reason"].as_str();

    if !asleep {
        hibernate_held(&mut l).await?;
    }
    quiet(&mut l.ws).await?;
    l.host.child.kill().await?;
    l.host = Process::start(&l.cfg).await?;
    l.ws = line(&l.host, &l.key, &l.enc, vec![]).await?;
    quiet(&mut l.ws).await?;
    for h in holds {
        account_request(
            &l.host,
            json!({"tag":"release","id":h["id"],"reason":h["reason"]}),
        )
        .await?;
    }
    let next = workers::next(&mut l.ws, "ensure_session").await?;
    assert_eq!(next["session"]["agent_session_id"], "thread");
    let prompt = workers::ready(&mut l.ws, &next, "w2").await?;
    assert_eq!(prompt["content"][0]["text"], "later");
    quiet(&mut l.ws).await?;
    assert!(reason.is_some_and(|r| r.contains("on hold")), "{page}");
    l.host.stop().await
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
    awaited(async {
        while !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM service_ends WHERE session='n-a')",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            clock::sleep(Duration::from_millis(20)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await?;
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

/// The report was sent while the line was down. The worker may still be
/// stopping in the first inventory.
#[tokio::test]
#[ignore = "staged Pack"]
async fn lost_hibernation_report_is_proven_by_the_next_inventory() -> Result<()> {
    for stopping in [false, true] {
        let mut l = lab(100).await?;
        workers::next(&mut l.ws, "hibernate_session").await?;
        api(&l.host, &more("later")).await?;
        event(&mut l.ws, 5, json!({"event":"status","state":"exited"})).await?;
        quiet(&mut l.ws).await?;
        if stopping {
            l.host.child.kill().await?;
            l.host = Process::start(&l.cfg).await?;
            l.ws = line(&l.host, &l.key, &l.enc, vec![worker(&l.start, 5)]).await?;
            quiet(&mut l.ws).await?;
        }
        l.host.child.kill().await?;
        l.host = Process::start(&l.cfg).await?;
        l.ws = line(&l.host, &l.key, &l.enc, vec![]).await?;
        let next = workers::next(&mut l.ws, "ensure_session").await?;
        assert_eq!(next["session"]["agent_session_id"], "thread");
        assert_eq!(
            workers::ready(&mut l.ws, &next, "w2").await?["content"][0]["text"],
            "later"
        );
        quiet(&mut l.ws).await?;
        l.host.stop().await?;
    }
    Ok(())
}

/// Service or Machine went away during the hibernation, and the worker is in
/// no inventory. Its own exit may still come. Nobody reports the hibernation,
/// and the prompt waited until a person did something.
#[test]
#[ignore = "staged Pack"]
fn a_worker_that_stays_away_after_its_hibernation_sleeps() -> Result<()> {
    for exits in [false, true] {
        tasks::simulated(async move {
            let mut l = lab(100).await?;
            workers::next(&mut l.ws, "hibernate_session").await?;
            api(&l.host, &more("later")).await?;
            l.host.child.kill().await?;
            l.host = Process::start(&l.cfg).await?;
            l.ws = line(&l.host, &l.key, &l.enc, vec![]).await?;
            if exits {
                let mut gone = worker(&l.start, 5);
                gone["state"] = json!("exited");
                send(&mut l.ws, json!({"type":"snapshot","worker":gone})).await?;
                event(&mut l.ws, 5, json!({"event":"status","state":"exited"})).await?;
            }
            // A worker that outlived its Machine comes back within a minute.
            let beat = json!({"type":"heartbeat","sent_at_ms":1}).to_string();
            for _ in 0..5 {
                l.ws.send(Message::Text(beat.clone().into())).await?;
                ensure!(frames(&mut l.ws, 11_000).await?.is_empty(), "{exits}");
            }
            clock::sleep(Duration::from_secs(6)).await;
            l.ws.send(Message::Text(beat.into())).await?;
            let next = workers::next(&mut l.ws, "ensure_session").await?;
            assert_eq!(next["session"]["agent_session_id"], "thread");
            let prompt = workers::ready(&mut l.ws, &next, "w2").await?;
            assert_eq!(prompt["content"][0]["text"], "later");
            quiet(&mut l.ws).await?;
            l.host.stop().await
        })?;
    }
    Ok(())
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
type Web = tokio::io::BufReader<TcpStream>;
async fn watch(h: &Process) -> Result<Web> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let mut s = TcpStream::connect(h.addr).await?;
    s.write_all(format!("POST /v1/watch HTTP/1.1\r\nHost: {NAME}\r\nOrigin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}").as_bytes()).await?;
    let mut r = tokio::io::BufReader::new(s);
    let mut line = String::new();
    r.read_line(&mut line).await?;
    ensure!(line.contains(" 200 "), "{line}");
    while line != "\r\n" {
        line.clear();
        r.read_line(&mut line).await?;
    }
    Ok(r)
}
async fn heard(r: &mut Web, ms: u64) -> Vec<String> {
    use tokio::io::AsyncBufReadExt;
    let end = clock::Instant::now() + Duration::from_millis(ms);
    let mut out = vec![];
    loop {
        let mut l = String::new();
        match clock::timeout_at(end, r.read_line(&mut l)).await {
            Ok(Ok(n)) if n > 0 => {
                if l.starts_with('{') {
                    out.push(l.trim().to_owned())
                }
            }
            Ok(_) => {
                out.push("END".into());
                return out;
            }
            Err(_) => return out,
        }
    }
}
fn ended(turn: &Value) -> Value {
    json!({"event":"turn_ended","turn_id":turn,"stop_reason":"EndTurn"})
}
fn begun(turn: &Value) -> Value {
    json!({"event":"turn_started","command_id":turn,"turn_id":turn})
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn watch_closes_on_shutdown() -> Result<()> {
    let root = tempfile::tempdir()?;
    let host = Process::start(&config(root.path(), None, 1)?).await?;
    let mut w = watch(&host).await?;
    assert_eq!(heard(&mut w, 100).await, ["{}"]);
    within(
        Duration::from_secs(8),
        "an open watch does not hold up the stop for its 10 s",
        host.stop(),
    )
    .await?;
    assert!(heard(&mut w, 500).await.iter().any(|line| line == "END"));
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn watch_line_and_inventory() -> Result<()> {
    let l = lab(0).await?;
    let mut w = watch(&l.host).await?;
    heard(&mut w, 500).await;
    let own = json!({"session":"n-a"}).to_string();
    drop(l.ws);
    let lost = heard(&mut w, 1200).await;
    let ws = line(&l.host, &l.key, &l.enc, vec![]).await?;
    let missing = heard(&mut w, 1200).await;
    assert!(
        lost.contains(&own) && missing.contains(&own),
        "lost {lost:?}, missing {missing:?}"
    );
    drop(ws);
    l.host.stop().await?;
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn refused_idle_can_sleep_again() -> Result<()> {
    let mut l = lab(100).await?;
    let first = workers::next(&mut l.ws, "hibernate_session").await?;
    send(&mut l.ws,json!({"type":"command_ack","command_id":first["command_id"],"session_id":"n-a","accepted":false,"reason":"session is busy"})).await?;
    api(&l.host, &more("later")).await?;
    let id = workers::next(&mut l.ws, "prompt").await?["command_id"].clone();
    event(&mut l.ws, 5, begun(&id)).await?;
    api(&l.host, &create("n-b")).await?;
    assert!(frames(&mut l.ws, 2200).await?.is_empty());
    event(&mut l.ws, 6, ended(&id)).await?;
    let second = workers::next(&mut l.ws, "hibernate_session").await?;
    assert_ne!(first["command_id"], second["command_id"]);
    send(
        &mut l.ws,
        json!({"type":"snapshot","worker":slept(&l.start,6)}),
    )
    .await?;
    assert_eq!(
        workers::next(&mut l.ws, "ensure_session").await?["session"]["session_id"],
        "n-b"
    );
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn brake_watch_without_a_machine() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path(), None, 1)?;
    let mut host = Process::start(&cfg).await?;
    api(&host, &create("n-a")).await?;
    for _ in 0..3 {
        host.child.kill().await?;
        host = Process::start(&cfg).await?;
    }
    let mut w = watch(&host).await?;
    let start = history(&host, "n-a").await?;
    assert_eq!(start["summary"]["start"]["tag"], "waiting", "{start}");
    heard(&mut w, 1500).await;
    let updates = heard(&mut w, 11000).await;
    assert!(
        updates.contains(&json!({"session":"n-a"}).to_string()),
        "{updates:?}"
    );
    drop(w);
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn two_idle_refusals_wake_distinct_prompts_on_one_epoch() -> Result<()> {
    let mut l = lab(100).await?;
    let mut old = None;
    for (seq, op) in [(5, "first-wake"), (7, "second-wake")] {
        let cmd = workers::next(&mut l.ws, "hibernate_session").await?;
        let refuse = |id: &Value| json!({"type":"command_ack","command_id":id,"session_id":"n-a","accepted":false,"reason":"session is busy"});
        api(&l.host, &more(op)).await?;
        if let Some(id) = &old {
            assert_ne!(&cmd["command_id"], id);
            send(&mut l.ws, refuse(id)).await?;
            quiet(&mut l.ws).await?;
        }
        send(&mut l.ws, refuse(&cmd["command_id"])).await?;
        old = Some(cmd["command_id"].clone());
        let prompt = workers::next(&mut l.ws, "prompt").await?;
        assert_eq!(prompt["content"][0]["text"], op);
        event(&mut l.ws, seq, begun(&prompt["command_id"])).await?;
        quiet(&mut l.ws).await?;
        event(&mut l.ws, seq + 1, ended(&prompt["command_id"])).await?;
    }
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn checkpoint_is_not_downgraded_before_the_worker_offers_it() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path(), Some(600_000), 1)?;
    let mut settings: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    for flag in ["steer", "delivery_steer", "checkpoint"] {
        settings[flag] = json!(true);
    }
    fs::write(&cfg, settings.to_string())?;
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
    let target = json!({"worker_epoch":"w","turn_id":id});
    let ask = json!({"tag":"steer","operation":"one","session":"n-a","text":"more","prompt":"first","checkpoint":true,"target":target});
    let wait = async |offered: bool| {
        awaited(async {
            loop {
                let page =
                    api_reading(&host, &json!({"tag":"history","session":"n-a"}), "delivery")
                        .await?;
                let steer = &page["summary"]["steer"];
                if steer["target"] == target && (steer["checkpoint"] == true) == offered {
                    break;
                }
                clock::sleep(Duration::from_millis(25)).await;
            }
            Ok::<_, anyhow::Error>(())
        })
        .await?;
        Ok::<_, anyhow::Error>(())
    };
    wait(false).await?;
    assert!(api(&host, &ask).await.is_err());
    let mut w = worker(&start, 3);
    w["current_turn_id"] = id.clone();
    w["delivery_controls"]["next_checkpoint"] = json!(true);
    send(&mut ws, json!({"type":"snapshot","worker":w})).await?;
    wait(true).await?;
    assert_eq!(api(&host, &ask).await?["tag"], "accepted");
    let command = workers::next(&mut ws, "steer").await?;
    assert_eq!(command["turn_id"], *id);
    assert_eq!(command["next_checkpoint"], true);
    assert_eq!(api(&host, &ask).await?["tag"], "accepted");
    let mut changed = ask;
    changed["checkpoint"] = json!(false);
    assert!(api(&host, &changed).await.is_err());
    host.stop().await
}

#[path = "checkpoint_probes.rs"]
mod checkpoint_probes;
