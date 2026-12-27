use super::*;
use service::http::Backend;
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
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
            peer.deliver(&link, c, &snap("w", 5, "crashed"), 3).unwrap();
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
    for (closed, rebound) in [(false, false), (true, false), (true, true)] {
        let (lab, link, peer, _, _) = prompt().await?;
        drop(link);
        let mut adapter = account::adapter(lab.db.clone(), lab.service.clone(), lab.store.clone());
        let old = adapter.view(SESSION).unwrap().unwrap();
        let mut v = old.clone();
        v.binding.launch.provider = "codex".into();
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
        let r=peer.deliver(&link,c,&event(1,json!({"event":"error","message":"Internal error: {\"codexErrorInfo\":\"usageLimitExceeded\"}"})),5);
        r.unwrap();
        assert_eq!(lab.state().holds.len(), 1, "closed={closed}");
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
