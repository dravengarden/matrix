use super::*;
use clock::Instant;
use service::http::Backend;
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
async fn ask(s: &Joined, q: Value) -> String {
    match s
        .execute(
            Caller::Person {
                subject: "reader".into(),
            },
            serde_json::from_value(q).unwrap(),
        )
        .await
    {
        Ok(_) => "ok".into(),
        Err(e) => format!("REFUSED {} / {e:?}", e.rule)
            .chars()
            .take(300)
            .collect(),
    }
}
fn clocked(lab: &Lab) -> (Line, Arc<AtomicU64>) {
    let base = Instant::now();
    let t = Arc::new(AtomicU64::new(0));
    let k = t.clone();
    (
        Link::with_clock(
            "node".into(),
            account::adapter(lab.db.clone(), lab.service.clone(), lab.store.clone()),
            lab.store.clone(),
            move || base + Duration::from_millis(k.load(Ordering::SeqCst)),
        ),
        t,
    )
}
fn end(id: &str, op: &str) -> Value {
    json!({"tag":"end_worker","session":SESSION,"operation":op,"attempt_id":id})
}
fn missing(id: &str) -> String {
    ack(id, false).replace("provider package missing", "session has no live worker")
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn missing_replay_after_worker_loss() -> Result<()> {
    for restart in [false, true] {
        let (lab, link, peer, _, id) = prompt().await?;
        drop(link);
        let (link, _) = clocked(&lab);
        let c = open(&link, &peer, "two", vec![worker(4)]);
        if restart {
            peer.deliver(&link, c, &snap("w", 5, "exited"), 3).unwrap();
        } else {
            link.disconnect(c).unwrap();
        }
        let c = if restart {
            c
        } else {
            open(&link, &peer, "three", vec![])
        };
        lab.service.recover(3).await?;
        call(&lab.service, end(&id, "e")).await?;
        let r = lab.service.reserve(SESSION)?.unwrap();
        let e = r.request().attempt.attempt_id.clone();
        r.send(&link).await?;
        peer.deliver(&link, c, &missing(&e), 5).unwrap();
        drop(link);
        let lab = if restart { lab.reopen() } else { lab };
        let (link, t) = clocked(&lab);
        open(&link, &peer, "four", vec![]);
        t.store(61_000, Ordering::SeqCst);
        open(&link, &peer, "five", vec![]);
        call(
            &lab.service,
            json!({"tag":"end_anyway","session":SESSION,"operation":"a","end_id":e}),
        )
        .await?;
        lab.service.recover(8).await?;
        let h = history(&lab.service).await.unwrap();
        let reason = h["summary"]["issue"]["reason"].as_str().unwrap();
        assert!(
            reason.contains("last output") && reason.contains("2..=5"),
            "{reason}"
        );
        link.bind(next_epoch()).unwrap();
    }
    Ok(())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn closed_worker_refusal() -> Result<()> {
    for (provider, message) in [
        (
            "codex",
            r#"Internal error: {"codexErrorInfo":"usageLimitExceeded"}"#,
        ),
        (
            "claude-code",
            r#"Internal error: held: {"errorKind":"account_on_hold"}"#,
        ),
        (
            "antigravity",
            r#"antigravity_backend_refusal:verification_required: {"cowboy":{"antigravity_backend":{"class":"verification_required"}}}"#,
        ),
    ] {
        for (closed, rebound) in [(false, false), (true, false), (true, true)] {
            let (lab, link, peer, _, _) = prompt().await?;
            drop(link);
            let mut adapter =
                account::adapter(lab.db.clone(), lab.service.clone(), lab.store.clone());
            let old = adapter.view(SESSION).unwrap().unwrap();
            let mut v = old.clone();
            v.binding.launch.provider = provider.into();
            adapter.bind(&v, Some(&old), None).unwrap();
            if closed {
                lab.db.write_with(|tx| {
                    tx.execute(
                        "INSERT INTO service_forced_ends VALUES(?,?,?,?)",
                        (SESSION, "w", 1, "x"),
                    )?;
                    Ok(())
                })?;
            }
            if rebound {
                let prior = adapter.view(SESSION).unwrap().unwrap();
                let mut next = prior.clone();
                next.binding.epoch += 1;
                next.binding.worker = Some("replacement".into());
                next.binding.launch.provider = "fixture".into();
                adapter.bind(&next, Some(&prior), None).unwrap();
            }
            let link = Link::new("node".into(), adapter, lab.store.clone());
            let mut w = worker(0);
            w["launch"] = json!(v.binding.launch);
            let c = open(
                &link,
                &peer,
                "again",
                if rebound { vec![] } else { vec![w] },
            );
            peer.deliver(
                &link,
                c,
                &event(1, json!({"event":"error","message":message})),
                5,
            )
            .unwrap();
            assert_eq!(
                lab.state().holds.len(),
                1,
                "{provider} closed={closed} rebound={rebound}"
            );
        }
    }
    Ok(())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn background_refuses_end_without_blocking_prompt() -> Result<()> {
    let (lab, link, peer, c, id) = prompt().await?;
    peer.deliver(&link, c, &started(1, &id), 5).unwrap();
    peer.deliver(&link,c,&event(2,json!({"event":"update","update":{"sessionUpdate":"cowboy_background_tasks","count":1}})),6).unwrap();
    peer.deliver(&link, c, &ended(3, &id), 7).unwrap();
    lab.service.recover(8).await?;
    let reason = ask(&lab.service, end(&id, "e")).await;
    assert!(
        reason.contains("session has background work in progress"),
        "{reason}"
    );
    call(
        &lab.service,
        json!({"tag":"prompt","session":SESSION,"operation":"two","text":"n"}),
    )
    .await?;
    let r = lab.service.reserve(SESSION)?.unwrap();
    assert!(matches!(
        r.request().action,
        machine_link::Action::Prompt(_)
    ));
    r.send(&link).await?;
    assert_eq!(peer.commands().last().unwrap()["command"], "prompt");
    Ok(())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn withdraw_before_claim() -> Result<()> {
    let (lab, link, peer, c, id) = prompt().await?;
    peer.deliver(&link, c, &started(1, &id), 5).unwrap();
    peer.deliver(&link, c, &ended(2, &id), 6).unwrap();
    lab.service.recover(7).await?;
    call(&lab.service, end(&id, "e")).await?;
    let r = lab.service.reserve(SESSION)?.unwrap();
    let e = r.request().attempt.attempt_id.clone();
    let h = history(&lab.service).await.unwrap();
    assert_eq!(h["summary"]["issue"]["input_id"], e);
    let before = peer.commands().len();
    call(
        &lab.service,
        json!({"tag":"dismiss","session":SESSION,"operation":"withdraw","input_id":e}),
    )
    .await?;
    let _ = r.send(&link).await;
    assert_eq!(before, peer.commands().len());
    assert!(lab.service.reserve(SESSION)?.is_none());
    call(
        &lab.service,
        json!({"tag":"prompt","session":SESSION,"operation":"next","text":"continue"}),
    )
    .await?;
    lab.service.reserve(SESSION)?.unwrap().send(&link).await?;
    assert_eq!(peer.commands().last().unwrap()["command"], "prompt");
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn question_and_start_refuse_end() -> Result<()> {
    for question in [true, false] {
        let (lab, link, peer, c, id) = prompt().await?;
        let expected = if question {
            peer.deliver(&link, c, &started(1, &id), 5).unwrap();
            peer.deliver(&link,c,&event(2,json!({"event":"permission_request","request_id":"rq","tool_call":{"title":"Continue?"},"options":[{"optionId":"yes"}]})),6).unwrap();
            "session is waiting for a permission decision"
        } else {
            peer.deliver(&link, c, &snap("w", 1, "starting"), 5)
                .unwrap();
            "session is starting"
        };
        lab.service.recover(8).await?;
        let reason = ask(&lab.service, end(&id, "e")).await;
        assert!(reason.contains(expected), "{reason}");
        assert!(lab.service.reserve(SESSION)?.is_none());
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn uncertain_effect_visible_immediately_and_after_restart() -> Result<()> {
    for snapshot in [false, true] {
        let (lab, link, peer, c, id) = prompt().await?;
        peer.deliver(&link, c, &started(1, &id), 5).unwrap();
        let raw = if snapshot {
            let mut w = worker(1);
            w["uncertain_effect"] = json!({"method":"process/start","sequence":7});
            frame(json!({"type":"snapshot","worker":w}))
        } else {
            event(
                2,
                json!({"event":"update","update":{"sessionUpdate":"cowboy_uncertain_effect","method":"process/start","sequence":7}}),
            )
        };
        peer.deliver(&link, c, &raw, 6).unwrap();
        let h = history(&lab.service).await.unwrap();
        assert!(
            h["summary"]["issue"]["reason"]
                .as_str()
                .is_some_and(|r| r.contains("uncertain")),
            "{}",
            h["summary"]["issue"]
        );
        drop(link);
        let lab = lab.reopen();
        let h = history(&lab.service).await.unwrap();
        assert!(
            h["summary"]["issue"]["reason"]
                .as_str()
                .is_some_and(|r| r.contains("uncertain"))
        );
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn undelivered_releases_pending_count_without_reconnect() -> Result<()> {
    let (lab, link, peer, c, id) = first_prompt(true).await?;
    peer.deliver(&link, c, &event(1, returned(&id)), 6).unwrap();
    lab.service.recover(7).await?;
    call(&lab.service, end(&id, "e")).await?;
    lab.service.reserve(SESSION)?.unwrap().send(&link).await?;
    assert_eq!(
        peer.commands().last().unwrap()["command"],
        "hibernate_session"
    );
    Ok(())
}

/// The worker lives on after such a turn, so only this hold stops the queue.
#[tokio::test]
#[ignore = "staged Pack"]
async fn unproven_antigravity_refusal_holds_its_queue_and_no_account() -> Result<()> {
    let (lab, link, peer, c, id) = prompt().await?;
    peer.deliver(&link, c, &started(1, &id), 5).unwrap();
    peer.deliver(&link, c, &ended(2, &id), 6).unwrap();
    lab.service.recover(7).await?;
    call(
        &lab.service,
        json!({"tag":"prompt","session":SESSION,"operation":"two","text":"next"}),
    )
    .await?;
    drop(link);
    let refuse = |stop_reason: &str| -> Result<()> {
        let mut adapter = account::adapter(lab.db.clone(), lab.service.clone(), lab.store.clone());
        let old = adapter.view(SESSION).unwrap().unwrap();
        let mut v = old.clone();
        v.binding.launch.provider = "antigravity".into();
        adapter.bind(&v, Some(&old), None).unwrap();
        let raw = event(
            v.position,
            json!({"event":"turn_ended","turn_id":id,"stop_reason":stop_reason}),
        );
        let f = machine_wire::decode_from(machine_wire::FromPeer::Machine, &raw).unwrap();
        assert!(adapter.refusals("node", &f).unwrap().is_empty());
        adapter.bind(&old, Some(&v), None).unwrap();
        Ok(())
    };
    // agy died while a command ran: that turn alone failed.
    refuse(
        r#"error: antigravity_turn_error: {"cowboy":{"antigravity_backend":{"class":"ok"},"uncertain_effect":"process/start"}}"#,
    )?;
    assert!(lab.service.reserve(SESSION)?.is_some());
    refuse(
        r#"error: antigravity_backend_refusal:unknown_refusal: {"cowboy":{"antigravity_backend":{"class":"unknown_refusal"}}}"#,
    )?;
    assert!(lab.state().holds.is_empty());
    assert!(lab.service.reserve(SESSION)?.is_none());
    let lab = lab.reopen();
    assert!(lab.service.reserve(SESSION)?.is_none());
    let issue = history(&lab.service).await?["summary"]["issue"].clone();
    assert_eq!(issue["state"], "held");
    call(&lab.service,json!({"tag":"dismiss","session":SESSION,"operation":"review","input_id":issue["input_id"]})).await?;
    assert!(lab.service.reserve(SESSION)?.is_some());
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn refused_answer_pauses_only_its_queue_across_restart() -> Result<()> {
    let (lab, link, peer, c, id) = prompt().await?;
    peer.deliver(&link, c, &started(1, &id), 5).unwrap();
    peer.deliver(&link, c, &ended(2, &id), 6).unwrap();
    lab.service.recover(7).await?;
    call(
        &lab.service,
        json!({"tag":"prompt","session":SESSION,"operation":"two","text":"next"}),
    )
    .await?;
    assert!(lab.service.reserve(SESSION)?.is_some());
    drop(link);
    // Feed the refusal hook a synthetic pinned launch. Never enable the
    // protected provider or send it work. Restore the fixture to test that
    // the session hold alone fences the already queued prompt.
    let mut adapter = account::adapter(lab.db.clone(), lab.service.clone(), lab.store.clone());
    let old = adapter.view(SESSION).unwrap().unwrap();
    let mut v = old.clone();
    v.binding.launch.provider = "claude-code".into();
    adapter.bind(&v, Some(&old), None).unwrap();
    let raw = event(
        v.position,
        json!({"event":"turn_ended","turn_id":id,"stop_reason":"Refusal"}),
    );
    let f = machine_wire::decode_from(machine_wire::FromPeer::Machine, &raw).unwrap();
    for _ in 0..2 {
        assert!(adapter.refusals("node", &f).unwrap().is_empty());
    }
    adapter.bind(&old, Some(&v), None).unwrap();
    drop(adapter);
    assert!(lab.service.reserve(SESSION)?.is_none());
    assert!(lab.state().holds.is_empty());
    let lab = lab.reopen();
    let issue = history(&lab.service).await?["summary"]["issue"].clone();
    assert_eq!(issue["state"], "held");
    assert!(issue["reason"].as_str().unwrap().contains("refused"));
    assert!(lab.service.reserve(SESSION)?.is_none());
    call(&lab.service,json!({"tag":"create","provider":"fixture","session":"n-b","operation":"other","first":"second"})).await?;
    assert!(lab.service.reserve("n-b")?.is_some());
    call(&lab.service,json!({"tag":"dismiss","session":SESSION,"operation":"review","input_id":issue["input_id"]})).await?;
    assert!(lab.service.reserve(SESSION)?.is_some());
    assert_eq!(peer.commands().len(), 2);
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn bx_resume_after_confirmed_missing_range() -> Result<()> {
    for lost in [1, 4] {
        for reopen in [false, true] {
            let (lab, link, peer, _, id) = prompt().await?;
            drop(link);
            let (link, time) = clocked(&lab);
            let c = open(&link, &peer, "two", vec![worker(lost)]);
            link.disconnect(c).unwrap();
            let c = open(&link, &peer, "three", vec![]);
            lab.service.recover(3).await?;
            call(&lab.service, end(&id, "e")).await?;
            let r = lab.service.reserve(SESSION)?.unwrap();
            let end_id = r.request().attempt.attempt_id.clone();
            r.send(&link).await?;
            peer.deliver(&link, c, &missing(&end_id), 5).unwrap();
            time.store(61_000, Ordering::SeqCst);
            open(&link, &peer, "four", vec![]);
            call(
                &lab.service,
                json!({"tag":"end_anyway","session":SESSION,"operation":"a","end_id":end_id}),
            )
            .await?;
            let (lab, link) = if reopen {
                drop(link);
                let lab = lab.reopen();
                let link = lab.line();
                (lab, link)
            } else {
                (lab, link)
            };
            lab.service.recover(6).await?;
            call(
                &lab.service,
                json!({"tag":"resume","session":SESSION,"operation":"r"}),
            )
            .await?;
            link.bind(next_epoch()).unwrap();
            let c = open(&link, &peer, "five", vec![]);
            call(
                &lab.service,
                json!({"tag":"prompt","session":SESSION,"operation":"two","text":"fresh"}),
            )
            .await?;
            let before = peer.commands().len();
            lab.service.reserve(SESSION)?.unwrap().send(&link).await?;
            let mut sn: Value = serde_json::from_str(&snap("w2", 1, "running"))?;
            sn["frame"]["worker"]["launch"]["agent_session_id"] = json!("native");
            peer.deliver(&link, c, &sn.to_string(), 9).unwrap();
            let mut ready: Value =
                serde_json::from_str(&event(0, json!({"event":"status","state":"running"})))?;
            ready["frame"]["worker_epoch"] = json!("w2");
            peer.deliver(&link, c, &ready.to_string(), 9).unwrap();
            lab.service.recover(10).await?;
            lab.service.reserve(SESSION)?.unwrap().send(&link).await?;
            let cmds = peer.commands();
            assert_eq!(cmds.len(), before + 2);
            assert_eq!(cmds[before]["command"], "ensure_session");
            assert_eq!(cmds[before + 1]["content"][0]["text"], "fresh");
        }
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn bx_withdraw_unsent_hibernate_after_cancel() -> Result<()> {
    let (lab, link, peer, c, id) = prompt().await?;
    peer.deliver(&link, c, &started(1, &id), 5).unwrap();
    lab.service.recover(6).await?;
    call(&lab.service, end(&id, "e")).await?;
    lab.service.reserve(SESSION)?.unwrap().send(&link).await?;
    assert_eq!(peer.commands().last().unwrap()["command"], "cancel_turn");
    let before = peer.commands().len();
    peer.deliver(&link, c, &ended(2, &id), 7).unwrap();
    peer.deliver(&link,c,&event(3,json!({"event":"update","update":{"sessionUpdate":"cowboy_background_tasks","count":1}})),8).unwrap();
    lab.service.recover(9).await?;
    lab.service.reserve(SESSION)?.unwrap().send(&link).await?;
    call(
        &lab.service,
        json!({"tag":"prompt","session":SESSION,"operation":"two","text":"fresh"}),
    )
    .await?;
    assert_eq!(peer.commands().len(), before);
    let h = history(&lab.service).await?;
    let pending = &h["summary"]["issue"]["input_id"];
    assert!(pending.as_str().unwrap().starts_with("sleep:cancel:end:"));
    call(
        &lab.service,
        json!({"tag":"dismiss","session":SESSION,"operation":"withdraw","input_id":pending}),
    )
    .await?;
    lab.service.recover(10).await?;
    lab.service.reserve(SESSION)?.unwrap().send(&link).await?;
    let cmds = peer.commands();
    assert_eq!(cmds.len(), before + 1);
    assert_eq!(cmds[before]["command"], "prompt");
    assert_eq!(cmds[before]["content"][0]["text"], "fresh");
    assert!(lab.service.reserve(SESSION)?.is_none());
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn d5_pending_forever_offers_a_safe_end_after_five_minutes() -> Result<()> {
    let (lab, link, peer, c, id) = first_prompt(true).await?;
    let s = &lab.service;
    s.recover(5).await?;
    tokio::time::pause();
    let mut w = worker(0);
    w["last_runtime_seq"] = json!(1);
    w["pending_prompt_count"] = json!(1);
    let snapshot = frame(json!({"type":"snapshot","worker":w}));
    // The link follows this clock too, and ends after 30 s without a frame.
    for n in 1..=10 {
        tokio::time::advance(std::time::Duration::from_millis(29_500)).await;
        peer.deliver(&link, c, &snapshot, 5 + n).unwrap();
        let h = history(s).await?;
        assert!(h["summary"]["issue"].is_null(), "{h}");
    }
    tokio::time::advance(std::time::Duration::from_secs(6)).await;
    peer.deliver(&link, c, &snapshot, 16).unwrap();
    let h = history(s).await?;
    assert_eq!(
        h["summary"]["issue"]["input_id"],
        format!("worker:delivery:{id}"),
        "{h}"
    );
    assert_eq!(h["summary"]["worker"]["state"], "available");
    let q = end(&id, "personal");
    let first = call(s, q.clone()).await?;
    assert_eq!(first, call(s, q).await?);
    let h = history(s).await?;
    let why = h["summary"]["issue"]["reason"].as_str().unwrap();
    assert!(
        why.contains("queued") && why.contains("operator") && !why.contains("Dismiss"),
        "{why}"
    );
    assert_ne!(h["summary"]["again"], "offered");
    let _ = s.reserve(SESSION)?.unwrap().send(&link).await;
    assert_eq!(peer.commands().len(), 2);
    peer.deliver(&link, c, &snap("w", 1, "running"), 12)
        .unwrap();
    unknown(s.reserve(SESSION)?.unwrap().send(&link).await?);
    assert_eq!(peer.commands().len(), 3);
    assert_eq!(peer.commands()[2]["command"], "hibernate_session");
    unknown(lab.receipt(&id).unwrap());
    Ok(())
}
