//! Worker frames through the real reservation, transcript and session Pack.
use super::*;

async fn prompt() -> Result<(Lab, Line, Machine, Connection, String)> {
    first_prompt(false).await
}
async fn first_prompt(queued: bool) -> Result<(Lab, Line, Machine, Connection, String)> {
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
    Joined::install_events(&db)?;
    let cat = catalog().await?;
    let service = fixture_service(db.clone(), cat.clone(), "fixture".into());
    let lab = Lab {
        root,
        db,
        cat,
        service,
        store: Store::default(),
    };
    let link = lab.line();
    link.enroll(enrollment()).unwrap();
    link.bind(session(SESSION, None)).unwrap();
    let peer = lab.peer();
    let c = open(&link, &peer, "one", vec![]);
    call(&lab.service,json!({"tag":"create","provider":"fixture","session":SESSION,"operation":"one","first":"first"})).await?;
    unknown(lab.service.reserve(SESSION)?.unwrap().send(&link).await?);
    link.bind(session(SESSION, Some("w"))).unwrap();
    peer.deliver(&link, c, &snap("w", 1, "running"), 3).unwrap();
    peer.deliver(
        &link,
        c,
        &event(0, json!({"event":"status","state":"running"})),
        4,
    )
    .unwrap();
    assert!(lab.service.recover(1).await?.is_empty());
    let next = lab.service.reserve(SESSION)?.unwrap();
    let id = next.request().attempt.attempt_id.clone();
    unknown(next.send(&link).await?);
    // Other scripts deliberately cut the line or supply their own snapshots.
    let replies = peer.replies();
    if queued {
        assert_eq!(replies.len(), 2);
        let snapshot: Value = serde_json::from_str(&replies[0])?;
        assert_eq!(snapshot["frame"]["worker"]["pending_prompt_count"], 1);
        let ack: Value = serde_json::from_str(&replies[1])?;
        assert_eq!(ack["frame"]["accepted"], true);
        assert_eq!(ack["frame"]["command_id"], id);
        for reply in replies {
            peer.deliver(&link, c, &reply, 5).unwrap();
        }
        unknown(lab.receipt(&id).unwrap());
    }
    Ok((lab, link, peer, c, id))
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn hard_kill_running() -> Result<()> {
    anyway::detached(false, false, true).await
}
#[tasks::test]
#[ignore = "staged Pack"]
async fn hard_kill_idle() -> Result<()> {
    anyway::detached(true, false, true).await
}
#[tasks::test]
#[ignore = "staged Pack"]
async fn exited_snapshot_keeps_late_evidence() -> Result<()> {
    killed("idle").await?;
    killed("running").await
}
#[tasks::test]
#[ignore = "staged Pack"]
async fn hard_kill_unknown() -> Result<()> {
    killed("unknown").await
}
async fn killed(turn: &str) -> Result<()> {
    use service::http::Backend;
    let (lab, link, peer, c, id) = prompt().await?;
    if turn != "unknown" {
        peer.deliver(&link, c, &started(1, &id), 5).unwrap();
    }
    if turn == "idle" {
        peer.deliver(&link, c, &ended(2, &id), 6).unwrap();
    }
    lab.service.recover(7).await?;
    let raw = match turn {
        "unknown" => snap("broker-n-a", 0, "crashed"),
        "idle" => snap("w", 3, "exited"),
        _ => snap("w", 2, "exited"),
    };
    peer.deliver(&link, c, &raw, 8).unwrap();
    link.disconnect(c).unwrap();
    let w: Value = serde_json::from_str(&raw)?;
    drop(link);
    let lab = lab.reopen();
    let link = lab.line();
    assert!(history(&lab.service).await?["summary"]["issue"].is_object());
    let c = open(&link, &peer, "two", vec![w["frame"]["worker"].clone()]);
    lab.service.recover(9).await?;
    let h = history(&lab.service).await?;
    assert!(
        h["summary"]["issue"]["reason"]
            .as_str()
            .is_some_and(|s| s.contains("not reachable")),
        "{h}"
    );
    assert!(link.bind(next_epoch()).is_err());
    let refuse = async |body: Value| -> Result<String> {
        let error = lab
            .service
            .execute(
                Caller::Person {
                    subject: "reader".into(),
                },
                serde_json::from_value(body)?,
            )
            .await
            .unwrap_err();
        Ok(format!("{error:?}"))
    };
    match turn {
        "running" => {
            assert_eq!(h["items"][0]["state"]["tag"], "held");
            let reason =
                refuse(json!({"tag":"stop","session":SESSION,"operation":"stop","prompt":"one"}))
                    .await?;
            assert!(
                reason.contains("not reachable") && reason.contains("End"),
                "{reason}"
            );
        }
        "idle" => {
            call(
                &lab.service,
                json!({"tag":"prompt","session":SESSION,"operation":"next","text":"second"}),
            )
            .await?;
            assert_eq!(
                history(&lab.service).await?["items"][1]["state"]["tag"],
                "held"
            );
        }
        _ => assert_eq!(h["items"][0]["state"]["tag"], "unknown"),
    }
    let input = if turn == "unknown" {
        format!("worker:end:{id}:0")
    } else {
        id.clone()
    };
    assert_eq!(h["summary"]["issue"]["input_id"], input);
    call(
        &lab.service,
        json!({"tag":"end_worker","session":SESSION,"operation":"end","attempt_id":id}),
    )
    .await?;
    let stop = lab.service.reserve(SESSION)?.unwrap();
    let end = stop.request().attempt.attempt_id.clone();
    let _ = peer.replies();
    unknown(stop.send(&link).await?);
    assert_eq!(
        peer.commands().last().unwrap()["command"],
        "hibernate_session"
    );
    assert!(
        peer.replies()
            .iter()
            .all(|r| r.contains("session is busy") || r.contains("session has no live worker"))
    );
    peer.deliver(&link, c, &ack(&end, true), 9).unwrap();
    refuse(json!({"tag":"end_anyway","session":SESSION,"operation":"too-early","end_id":end}))
        .await?;
    refuse(json!({"tag":"resume","session":SESSION,"operation":"resume"})).await?;
    assert_eq!(peer.commands().len(), 3);
    assert!(lab.state().sessions[SESSION].start.is_some());
    // A worker can reappear after the broker lost contact. A replayed
    // terminal event can now release it without inferring exit from absence.
    if turn == "unknown" {
        peer.deliver(&link, c, &snap("w", 1, "running"), 10)
            .unwrap();
        assert!(
            history(&lab.service).await?["summary"]["issue"]["reason"]
                .as_str()
                .is_some_and(|s| s.contains("not ended"))
        );
        assert!(link.bind(next_epoch()).is_err());
        assert!(matches!(lab.receipt(&id), Some(Outcome::Unknown(_))));
    } else {
        let n = if turn == "idle" { 3 } else { 2 };
        peer.deliver(
            &link,
            c,
            &event(n, json!({"event":"status","state":"exited"})),
            10,
        )
        .unwrap();
        lab.service.recover(11).await?;
        assert!(history(&lab.service).await?["summary"]["issue"].is_null());
        call(
            &lab.service,
            json!({"tag":"resume","session":SESSION,"operation":"after-exit"}),
        )
        .await?;
        link.bind(next_epoch()).unwrap();
    }
    assert_eq!(peer.commands().len(), 3);
    Ok(())
}

#[path = "anyway.rs"]
mod anyway;

fn through(lab: &Lab) -> Result<u64> {
    lab.db
        .read_with(|tx| Ok(transcript::Stream::new(SESSION, "w")?.position(tx)?.through))
}

fn returned(id: &str) -> Value {
    json!({"event":"undelivered_prompt","command_id":id,"cmid":null,"content":[],"error":"e"})
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn undelivered_is_kept_even_after_reopen() -> Result<()> {
    let (lab, link, peer, c, id) = prompt().await?;
    let raw = event(1, returned(&id));
    peer.deliver(&link, c, &raw, 5).unwrap();
    peer.deliver(&link, c, &raw, 6).unwrap();
    assert!(matches!(lab.receipt(&id), Some(Outcome::NotWritten(_))));
    assert!(lab.state().sessions[SESSION].turn.is_none());
    drop(link);
    let lab = lab.reopen();
    assert!(lab.service.recover(2).await?.is_empty());
    assert_eq!(through(&lab)?, 2);
    let page = history(&lab.service).await?;
    assert_eq!(page["items"][0]["state"]["tag"], "kept");
    assert!(
        page["items"][0]["state"]["reason"]
            .as_str()
            .unwrap()
            .contains("did not send")
    );
    assert!(lab.service.reserve(SESSION)?.is_none());
    assert_eq!(peer.commands().len(), 2);
    Ok(())
}

async fn with_end(body: Value) -> Result<()> {
    let (lab, link, peer, c, id) = first_prompt(true).await?;
    peer.deliver(&link, c, &started(1, &id), 5).unwrap();
    let mut body = body;
    if body["command_id"] == "known" {
        body["command_id"] = json!(id);
    }
    peer.deliver(&link, c, &event(2, body), 6).unwrap();
    peer.deliver(&link, c, &ended(3, &id), 7).unwrap();
    assert!(lab.service.recover(2).await?.is_empty());
    assert_eq!(through(&lab)?, 4);
    let h = history(&lab.service).await?;
    assert!(h["summary"]["issue"].is_null());
    assert_ne!(h["items"][0]["state"]["tag"], "running");
    assert!(lab.service.reserve(SESSION)?.is_none());
    assert_eq!(peer.commands().len(), 2);
    call(
        &lab.service,
        json!({"tag":"prompt","session":SESSION,"operation":"two","text":"next"}),
    )
    .await?;
    unknown(lab.service.reserve(SESSION)?.unwrap().send(&link).await?);
    assert_eq!(peer.commands().len(), 3);
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn wakeup_does_not_start_work() -> Result<()> {
    with_end(json!({"event":"schedule_wakeup","delay_seconds":1,"prompt":"p"})).await
}
#[tasks::test]
#[ignore = "staged Pack"]
async fn rejection_does_not_hide_the_end() -> Result<()> {
    with_end(json!({"event":"command_rejected","command_id":"known","message":"m"})).await
}
#[tasks::test]
#[ignore = "staged Pack"]
async fn diagnostic_does_not_hide_the_end() -> Result<()> {
    with_end(json!({"event":"error","message":"m"})).await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn unknown_commands_hold_only_their_session() -> Result<()> {
    for body in [
        returned("x"),
        json!({"event":"command_rejected","command_id":"x","message":"m"}),
        json!({"event":"turn_started","turn_id":"x","command_id":"x"}),
    ] {
        let (lab, link, peer, c, id) = prompt().await?;
        peer.deliver(&link, c, &event(1, body), 5).unwrap();
        peer.deliver(
            &link,
            c,
            &event(2, json!({"event":"status","state":"busy","detail":null})),
            6,
        )
        .unwrap();
        assert!(lab.service.recover(2).await?.is_empty());
        assert_eq!(through(&lab)?, 3);
        unknown(lab.receipt(&id).unwrap());
        let h = history(&lab.service).await?;
        let issue = &h["summary"]["issue"];
        assert_eq!(issue["state"], "held");
        call(&lab.service,json!({"tag":"create","provider":"fixture","session":"n-b","operation":"other","first":"second"})).await?;
        assert!(lab.service.reserve("n-b")?.is_some());
        drop(link);
        let lab = lab.reopen();
        assert_eq!(history(&lab.service).await?["summary"]["issue"], *issue);
        call(&lab.service,json!({"tag":"dismiss","session":SESSION,"operation":"review","input_id":issue["input_id"]})).await?;
        // Dismissing the foreign event cannot settle our own prompt.
        let after = history(&lab.service).await?;
        assert_ne!(after["summary"]["issue"], *issue);
        assert_eq!(
            after["summary"]["issue"]["input_id"],
            format!("worker:delivery:{id}")
        );
        assert_eq!(after["items"][0]["state"]["tag"], "unknown");
        assert_eq!(peer.commands().len(), 2);
    }
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn error_holds_account_before_another_claim() -> Result<()> {
    let (lab, link, peer, _, _) = prompt().await?;
    drop(link);
    let mut adapter = account::adapter(lab.db.clone(), lab.service.clone(), lab.store.clone());
    let old = adapter.view(SESSION).unwrap().unwrap();
    let mut v = old.clone();
    v.binding.launch.provider = "codex".into();
    adapter.bind(&v, Some(&old), None).unwrap();
    let link = Link::new("node".into(), adapter, lab.store.clone());
    let mut w = worker(0);
    w["launch"] = json!(v.binding.launch);
    let c = open(&link, &peer, "again", vec![w]);
    let raw = event(
        1,
        json!({"event":"error","message":"Internal error: {\"codexErrorInfo\":\"usageLimitExceeded\"}"}),
    );
    peer.deliver(&link, c, &raw, 5).unwrap();
    assert!(!lab.state().holds.is_empty());
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn foreign_command_cannot_hide_the_current_turn_end() -> Result<()> {
    for body in [
        returned("x"),
        json!({"event":"command_rejected","command_id":"x","message":"m"}),
        json!({"event":"turn_started","turn_id":"x","command_id":"x"}),
    ] {
        let (lab, link, peer, c, id) = prompt().await?;
        peer.deliver(&link, c, &started(1, &id), 5).unwrap();
        peer.deliver(&link, c, &event(2, body), 6).unwrap();
        peer.deliver(&link, c, &ended(3, &id), 7).unwrap();
        assert!(lab.service.recover(3).await?.is_empty());
        assert_eq!(through(&lab)?, 4);
        written(lab.receipt(&id).unwrap());
        assert!(lab.state().sessions[SESSION].turn.is_none());
        assert!(lab.db.attempt("x")?.is_none());
        let h = history(&lab.service).await?;
        assert_eq!(h["summary"]["issue"]["state"], "held");
        use service::http::Backend as _;
        let request = serde_json::from_value(
            json!({"tag":"prompt","session":SESSION,"operation":"two","text":"next"}),
        )?;
        let problem = lab
            .service
            .execute(
                Caller::Person {
                    subject: "reader".into(),
                },
                request,
            )
            .await
            .unwrap_err();
        assert_eq!(problem.rule, "not accepted: session held");
        assert_eq!(peer.commands().len(), 2);
    }
    Ok(())
}

#[path = "launch.rs"]
mod launch;

#[tasks::test]
#[ignore = "staged Pack"]
async fn bm_suspension_cancels_then_hibernates_once() -> Result<()> {
    use anyhow::Context as _;
    let (lab, link, peer, c, id) = prompt().await?;
    peer.deliver(&link, c, &started(1, &id), 5).unwrap();
    let adapter = account::adapter(lab.db.clone(), lab.service.clone(), lab.store.clone());
    adapter
        .authority()
        .signal(
            "fixture",
            account_authority::Signal {
                name: "suspended".into(),
                group: None,
                login: None,
                for_ms: None,
            },
        )
        .unwrap();
    drop(link);
    let link = Link::new("node".into(), adapter, lab.store.clone());
    let c = open(&link, &peer, "held", vec![worker(1)]);
    let s = &lab.service;
    s.recover(6).await?;
    let cancel = s.reserve(SESSION)?.context("missing suspension cancel")?;
    unknown(cancel.send(&link).await?);
    assert_eq!(peer.commands().last().unwrap()["command"], "cancel_turn");
    s.recover(7).await?;
    assert!(s.reserve(SESSION)?.is_none());
    assert!(history(s).await?["summary"]["issue"].is_object());
    peer.deliver(&link, c, &ended(2, &id), 8).unwrap();
    s.recover(9).await?;
    unknown(
        s.reserve(SESSION)?
            .context("missing suspension hibernate")?
            .send(&link)
            .await?,
    );
    for reply in peer.replies() {
        peer.deliver(&link, c, &reply, 10).unwrap();
    }
    s.recover(11).await?;
    assert!(s.reserve(SESSION)?.is_none());
    assert_eq!(peer.commands().len(), 4);
    assert_eq!(peer.commands()[3]["command"], "hibernate_session");
    assert!(lab.state().sessions[SESSION].start.is_none());
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn bm_person_end_pins_the_latest_target_running_and_idle() -> Result<()> {
    for running in [true, false] {
        let (lab, link, peer, c, id) = first_prompt(true).await?;
        peer.deliver(&link, c, &started(1, &id), 5).unwrap();
        if !running {
            peer.deliver(&link, c, &ended(2, &id), 6).unwrap();
        }
        let s = &lab.service;
        s.recover(7).await?;
        assert_eq!(s.end_target(SESSION)?.as_ref(), Some(&id));
        call(
            s,
            json!({"tag":"end_worker","session":SESSION,"operation":"direct","attempt_id":id}),
        )
        .await?;
        unknown(s.reserve(SESSION)?.unwrap().send(&link).await?);
        assert_eq!(
            peer.commands().last().unwrap()["command"],
            if running {
                "cancel_turn"
            } else {
                "hibernate_session"
            }
        );
        if !running {
            for r in peer.replies() {
                peer.deliver(&link, c, &r, 9).unwrap();
            }
            s.recover(10).await?;
            assert!(s.end_target(SESSION)?.is_none());
        }
    }
    Ok(())
}
#[tasks::test]
#[ignore = "staged Pack"]
async fn bm_resume_after_reopen_sends_materialized_thread() -> Result<()> {
    let (lab, link, peer, c, id) = prompt().await?;
    peer.deliver(&link, c, &started(1, &id), 5).unwrap();
    peer.deliver(
        &link,
        c,
        &event(
            2,
            json!({"event":"agent_session_id","agent_session_id":"thread","materialized":true}),
        ),
        6,
    )
    .unwrap();
    peer.deliver(&link, c, &ended(3, &id), 7).unwrap();
    peer.deliver(
        &link,
        c,
        &event(4, json!({"event":"status","state":"exited"})),
        8,
    )
    .unwrap();
    lab.service.recover(9).await?;
    drop(link);
    let lab = lab.reopen();
    let link = lab.line();
    open(&link, &peer, "new", vec![]);
    call(
        &lab.service,
        json!({"tag":"resume","operation":"again","session":SESSION}),
    )
    .await?;
    link.bind(next_epoch()).unwrap();
    unknown(lab.service.reserve(SESSION)?.unwrap().send(&link).await?);
    assert_eq!(
        peer.commands().last().unwrap()["session"]["agent_session_id"],
        "thread"
    );
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn bm_cannot_resume_an_unmaterialized_replacement_thread() -> Result<()> {
    use service::http::Backend;
    let (lab, link, peer, c, id) = prompt().await?;
    peer.deliver(&link, c, &started(1, &id), 5).unwrap();
    peer.deliver(&link, c, &ended(2, &id), 6).unwrap();
    peer.deliver(
        &link,
        c,
        &event(
            3,
            json!({"event":"agent_session_id","agent_session_id":"empty","materialized":false}),
        ),
        7,
    )
    .unwrap();
    peer.deliver(
        &link,
        c,
        &event(4, json!({"event":"status","state":"exited"})),
        8,
    )
    .unwrap();
    lab.service.recover(9).await?;
    let h = history(&lab.service).await?;
    assert!(
        h["summary"]["issue"]["reason"]
            .as_str()
            .is_some_and(|s| s.contains("conversation")),
        "{h}"
    );
    let req = json!({"tag":"resume","operation":"again","session":SESSION});
    assert!(
        lab.service
            .execute(
                Caller::Person {
                    subject: "reader".into()
                },
                serde_json::from_value(req)?
            )
            .await
            .is_err()
    );
    assert!(lab.service.reserve(SESSION)?.is_none());
    assert_eq!(peer.commands().len(), 2);
    Ok(())
}

#[path = "suspension.rs"]
mod suspension;

#[path = "worker_review.rs"]
mod worker_review;

#[tasks::test]
#[ignore = "staged Pack"]
async fn invalid_worker_bodies_are_durable_session_issues() -> Result<()> {
    for body in [
        json!({"event":"permission_request","request_id":"ask","tool_call":{"title":"Continue?"},"options":[{"option_id":"yes"}]}),
        json!({"event":"update","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text"}}}),
        json!({"event":"turn_ended","stop_reason":"Cancelled"}),
    ] {
        let (lab, link, peer, c, id) = prompt().await?;
        peer.deliver(&link, c, &started(1, &id), 5).unwrap();
        let raw = event(2, body);
        peer.deliver(&link, c, &raw, 6).unwrap();
        peer.deliver(
            &link,
            c,
            &event(3, json!({"event":"status","state":"busy"})),
            7,
        )
        .unwrap();
        assert!(lab.service.recover(2).await?.is_empty());
        assert_eq!(through(&lab)?, 4);
        let h = history(&lab.service).await?;
        let issue = &h["summary"]["issue"];
        assert_eq!(issue["state"], "held");
        assert!(issue["reason"].as_str().unwrap().contains("decode"));
        assert!(h["approvals"].as_array().is_none_or(Vec::is_empty));
        lab.db.read_with(|tx| {
            let page = transcript::Stream::new(SESSION, "w")?.page(tx, 2, 1)?;
            assert_eq!(page.events[0].raw(), raw);
            Ok(())
        })?;
        call(&lab.service,json!({"tag":"create","provider":"fixture","session":"n-b","operation":"other","first":"second"})).await?;
        assert!(lab.service.reserve("n-b")?.is_some());
        drop(link);
        let lab = lab.reopen();
        assert_eq!(history(&lab.service).await?["summary"]["issue"], *issue);
        assert_eq!(peer.commands().len(), 2);
    }
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn recorded_question_answers_the_exact_worker_request() -> Result<()> {
    let (lab, link, peer, c, id) = prompt().await?;
    peer.deliver(&link, c, &started(1, &id), 5).unwrap();
    let recording = include_str!("../../../machine-wire/tests/data/worker-events.jsonl");
    let question = recording
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|raw| raw["frame"]["event"]["event"] == "permission_request")
        .unwrap();
    peer.deliver(&link, c, &event(2, question["frame"]["event"].clone()), 6)
        .unwrap();
    assert!(lab.service.recover(2).await?.is_empty());
    let page = history(&lab.service).await?;
    let ask = &page["items"][0]["state"]["approval"];
    assert_eq!(ask["options"], json!(["yes", "no"]));
    call(&lab.service,json!({"tag":"approve","session":SESSION,"operation":"decide","request":ask["request"],"epoch":1,"sequence":1,"option":"yes"})).await?;
    unknown(lab.service.reserve(SESSION)?.unwrap().send(&link).await?);
    let commands = peer.commands();
    let answer = commands.last().unwrap();
    assert_eq!(answer["command"], "permission");
    assert_eq!(answer["request_id"], r#""ask""#);
    assert_eq!(answer["option_id"], "yes");
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn cb_crash_is_live_until_drain_proof() -> Result<()> {
    use service::http::Backend;
    for held in [false, true] {
        let (lab, link, peer, c, id) = prompt().await?;
        peer.deliver(&link, c, &started(1, &id), 5).unwrap();
        peer.deliver(&link, c, &ended(2, &id), 6).unwrap();
        peer.deliver(
            &link,
            c,
            &event(3, json!({"event":"status","state":"crashed"})),
            7,
        )
        .unwrap();
        lab.service.recover(8).await?;
        let h = history(&lab.service).await?;
        assert!(
            h["summary"]["issue"]["reason"]
                .as_str()
                .unwrap_or_default()
                .contains("crashed, still running"),
            "{h}"
        );
        assert!(
            lab.service
                .execute(
                    Caller::AgentSession {
                        session: SESSION.into()
                    },
                    serde_json::from_value(
                        json!({"tag":"resume","operation":"bad","session":SESSION})
                    )?
                )
                .await
                .is_err()
        );
        assert!(link.bind(next_epoch()).is_err());
        call(
            &lab.service,
            json!({"tag":"prompt","session":SESSION,"operation":"queued","text":"keep me"}),
        )
        .await?;
        let queued = history(&lab.service).await?;
        assert_eq!(queued["items"][1]["text"], "keep me");
        assert!(
            matches!(
                queued["items"][1]["state"]["tag"].as_str(),
                Some("held" | "waiting")
            ),
            "{queued}"
        );
        drop(link);
        let lab = lab.reopen();
        let adapter = account::adapter(lab.db.clone(), lab.service.clone(), lab.store.clone());
        if held {
            adapter
                .authority()
                .signal(
                    "fixture",
                    account_authority::Signal {
                        name: "suspended".into(),
                        group: None,
                        login: None,
                        for_ms: None,
                    },
                )
                .unwrap();
        }
        let link = Link::new("node".into(), adapter, lab.store.clone());
        let mut w = worker(3);
        w["state"] = json!("crashed");
        let c = open(&link, &peer, "reopened", vec![w]);
        let s = &lab.service;
        s.recover(9).await?;
        if !held {
            call(
                s,
                json!({"tag":"end_worker","operation":"end","session":SESSION,"attempt_id":id}),
            )
            .await?;
        }
        let request = s.reserve(SESSION)?.unwrap();
        unknown(request.send(&link).await?);
        let commands = peer.commands();
        assert_eq!(commands.len(), 3);
        assert_eq!(commands[2]["command"], "drain_crashed_worker");
        assert_eq!(commands[2]["acknowledged_uncertain_sequence"], 0);
        assert_eq!(commands[2]["worker_epoch"], "w");
        let replies = peer.replies();
        assert_eq!(replies.len(), 2);
        peer.deliver(&link, c, &replies[0], 10).unwrap();
        let stale = replies[1].replace("\"worker_epoch\":\"w\"", "\"worker_epoch\":\"old\"");
        assert_ne!(stale, replies[1]);
        peer.deliver(&link, c, &stale, 11).unwrap();
        s.recover(11).await?;
        assert!(link.bind(next_epoch()).is_err());
        assert!(s.reserve(SESSION)?.is_none());
        peer.deliver(&link, c, &replies[1], 12).unwrap();
        s.recover(13).await?;
        assert!(s.end_target(SESSION)?.is_none());
        assert!(lab.state().sessions[SESSION].start.is_none());
        assert_eq!(peer.commands().len(), 3);
    }
    Ok(())
}

#[path = "answer_forms.rs"]
mod answer_forms;
#[path = "approval_cut.rs"]
mod approval_cut;

#[tasks::test]
#[ignore = "staged Pack"]
async fn resume_at_drain_boundary() -> Result<()> {
    drain_boundary(true).await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn resume_at_drain_with_concurrent_input() -> Result<()> {
    drain_boundary(false).await
}

async fn drain_boundary(queued: bool) -> Result<()> {
    let (lab, link, peer, c, id) = prompt().await?;
    let s = &lab.service;
    peer.deliver(&link, c, &started(1, &id), 5).unwrap();
    peer.deliver(&link, c, &ended(2, &id), 6).unwrap();
    peer.deliver(
        &link,
        c,
        &event(3, json!({"event":"status","state":"crashed"})),
        7,
    )
    .unwrap();
    s.recover(8).await?;
    if queued {
        call(
            s,
            json!({"tag":"prompt","session":SESSION,"operation":"queued","text":"keep me"}),
        )
        .await?;
    }
    call(
        s,
        json!({"tag":"end_worker","operation":"end","session":SESSION,"attempt_id":id}),
    )
    .await?;
    unknown(s.reserve(SESSION)?.unwrap().send(&link).await?);
    let replies = peer.replies();
    assert_eq!(replies.len(), 2, "{replies:?}");
    let resume = json!({"tag":"resume","session":SESSION,"operation":"continue"});
    peer.deliver(&link, c, &replies[0], 9).unwrap();
    let ack = post(s, resume.clone()).await?;
    peer.deliver(&link, c, &replies[1], 10).unwrap();
    let worker = history(s).await?["summary"]["worker"].clone();
    let early = post(s, resume.clone()).await?;
    assert_eq!(worker["state"], "ending");
    for (status, reply) in [ack, early] {
        assert_eq!(status, 409);
        assert_eq!(
            serde_json::to_value(reply)?["rule"],
            "not accepted: session busy, retry with the same operation ID"
        );
    }
    assert_eq!(peer.commands().len(), 3);
    if queued {
        // Apply the terminal event but stop before retire_closed settles the
        // prompt that could never be sent to the crashed worker.
        s.follow(SESSION, "w", 11).await?;
        assert_eq!(history(s).await?["summary"]["worker"]["state"], "ending");
        let (status, reply) = post(s, resume.clone()).await?;
        assert_eq!(status, 409);
        assert_eq!(
            serde_json::to_value(reply)?["rule"],
            "not accepted: session busy, retry with the same operation ID"
        );
    }
    s.recover(11).await?;
    if queued {
        let receipt = call(
            s,
            json!({"tag":"lookup","session":SESSION,"operation":"queued"}),
        )
        .await?;
        // It never left, so it waits again and goes first after the Resume.
        assert!(receipt["not_written"].is_null(), "{receipt}");
        assert_eq!(history(s).await?["queue"]["prompts"], json!(["queued"]));
    }
    assert_eq!(history(s).await?["summary"]["worker"]["state"], "ended");
    if !queued {
        race_resume(s, &resume).await?;
    }
    assert!(
        lab.db
            .item(&format!("session:{SESSION}"), "command:continue")?
            .is_none()
    );
    let accepted = call(s, resume.clone()).await?;
    assert_eq!(call(s, resume).await?, accepted);
    assert!(history(s).await?["summary"]["worker"].is_null());
    let start = s.reserve(SESSION)?.unwrap();
    assert_eq!(start.request().attempt.epoch, 2);
    link.bind(next_epoch()).unwrap();
    unknown(start.send(&link).await?);
    assert!(s.reserve(SESSION)?.is_none());
    assert_eq!(peer.commands().len(), 4);
    assert_eq!(peer.commands()[3]["command"], "ensure_session");
    Ok(())
}

async fn race_resume(s: &Joined, resume: &Value) -> Result<()> {
    // Hold the caller between reading the cold revision and entering the
    // actor lane. A separate accepted input wins that lane.
    let (entered, waiting) = tokio::sync::oneshot::channel();
    let (release, released) = std::sync::mpsc::channel();
    let pause = std::sync::Mutex::new(Some((entered, released)));
    let delayed = s.clone().with_admission(move |_| {
        if let Some((entered, released)) = pause.lock().unwrap().take() {
            entered.send(()).unwrap();
            released.recv().unwrap();
        }
        service::join::StartGate::Open
    });
    let request = resume.clone();
    let (tell, told) = tokio::sync::oneshot::channel();
    let raced = tasks::thread(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _ = tell.send(runtime.block_on(post(&delayed, request)));
    });
    waiting.await?;
    call(
        s,
        json!({"tag":"prompt","session":SESSION,"operation":"queued","text":"keep me"}),
    )
    .await?;
    release.send(())?;
    let (status, reply) = told.await??;
    raced.join().unwrap();
    assert_eq!(status, 409, "{reply:?}");
    assert_eq!(
        serde_json::to_value(reply)?["rule"],
        "not accepted: session changed, retry with the same operation ID"
    );
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn r8_only_committed_questions_and_turn_ends() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let (mut lab, link, peer, c, id) = prompt().await?;
    let file = lab.root.path().join("private");
    std::fs::write(&file, [9; 32])?;
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600))?;
    let config = serde_json::from_value(
        json!({"private_key_file":file,"subject":"mailto:test@example.invalid","origins":["https://push.invalid"]}),
    )?;
    let push = session_push::Push::open(lab.db.clone(), &config, "fixture")?;
    push.edit(serde_json::from_value(json!({"tag":"subscribe","operation":"one","endpoint":"https://push.invalid/device","keys":{"p256dh":push.key().public_key,"auth":"AAAAAAAAAAAAAAAAAAAAAA"}}))?)?;
    lab.service = lab.service.with_push(Some(push));
    peer.deliver(&link, c, &started(1, &id), 5).unwrap();
    let question = event(
        2,
        json!({"event":"permission_request","request_id":"question","tool_call":{"title":"private text"},"options":[{"optionId":"yes"},{"optionId":"no"}]}),
    );
    for _ in 0..2 {
        peer.deliver(&link, c, &question, 6).unwrap();
    }
    let queued = || {
        lab.db.read_with(|tx| {
            let mut stmt = tx.prepare("SELECT body FROM push_queue ORDER BY id")?;
            let bodies = stmt
                .query_map([], |r| r.get::<_, Vec<u8>>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            bodies
                .iter()
                .map(|b| Ok(serde_json::from_slice::<Value>(b)?))
                .collect::<Result<Vec<_>>>()
        })
    };
    assert!(queued()?.is_empty());
    lab.service.recover(7).await?;
    let approval = json!({"session":SESSION,"kind":"approval"});
    assert_eq!(queued()?, std::slice::from_ref(&approval));
    peer.deliver(
        &link,
        c,
        &event(
            3,
            json!({"event":"permission_resolved","request_id":"question","option_id":"no"}),
        ),
        8,
    )
    .unwrap();
    let end = ended(4, &id);
    for _ in 0..2 {
        peer.deliver(&link, c, &end, 9).unwrap();
        lab.service.recover(10).await?;
    }
    assert_eq!(
        queued()?,
        [approval, json!({"session":SESSION,"kind":"finished"})]
    );
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn lost_machine_answer_preserves_receipt() -> Result<()> {
    let (lab, _link, _peer, _c, id) = prompt().await?;
    let mut readers = Vec::new();
    for _ in 0..16 {
        let s = lab.service.clone();
        readers.push(tokio::spawn(async move {
            call(
                &s,
                json!({"tag":"lookup","session":SESSION,"operation":"one"}),
            )
            .await
        }));
    }
    for r in readers {
        let receipt = r.await??;
        assert_eq!(receipt["operation"], "one");
        assert_eq!(receipt["record"]["items"][0]["state"]["tag"], "unknown");
    }
    unknown(lab.receipt(&id).unwrap());
    assert!(lab.service.reserve(SESSION)?.is_none());
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn prompt_ack_returns_text_without_replaying_after_restart() -> Result<()> {
    let (lab, link, peer, c, id) = prompt().await?;
    let raw = frame(
        json!({"type":"command_ack","session_id":SESSION,"command_id":id,
        "accepted":false,"reason":"prompt has no valid content blocks"}),
    );
    peer.deliver(&link, c, &raw, 5).unwrap();
    assert!(matches!(lab.receipt(&id), Some(Outcome::NotWritten(_))));
    let check = async |lab: &Lab| -> Result<()> {
        let page = history(&lab.service).await?;
        let row = &page["items"][0];
        assert_eq!(row["text"], "first");
        assert_eq!(row["state"]["tag"], "kept");
        assert!(
            row["state"]["reason"]
                .as_str()
                .unwrap()
                .contains("did not send")
        );
        assert!(lab.service.reserve(SESSION)?.is_none());
        Ok(())
    };
    check(&lab).await?;
    drop(link);
    let lab = lab.reopen();
    assert!(lab.service.recover(2).await?.is_empty());
    check(&lab).await?;
    assert_eq!(peer.commands().len(), 2);
    Ok(())
}

#[path = "absent_start.rs"]
mod absent_start;
