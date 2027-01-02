use super::*;
use service::{http::Backend, join::ProviderKind};
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

fn person() -> Caller {
    Caller::Person {
        subject: "reader".into(),
    }
}
fn agent() -> Caller {
    Caller::AgentSession {
        session: "other".into(),
    }
}
fn confirm(end: &str) -> Value {
    json!({"tag":"end_anyway","session":SESSION,"operation":"review","end_id":end})
}
async fn refused(s: &Joined, by: Caller, q: Value) -> Result<()> {
    let answer = s.execute(by, serde_json::from_value(q.clone())?).await;
    anyhow::ensure!(answer.is_err(), "accepted: {q}");
    Ok(())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn end_anyway_requires_each_piece_of_evidence() -> Result<()> {
    evidence(ProviderKind::Codex).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn paid_missing_end() -> Result<()> {
    for kind in [ProviderKind::DeepSeek, ProviderKind::Grok] {
        evidence(kind).await?;
    }
    Ok(())
}
async fn evidence(kind: ProviderKind) -> Result<()> {
    let (mut lab, link, peer, _, target) = prompt().await?;
    let pin = lab.cat.pin("fixture")?.digest().to_owned();
    lab.service = lab.service.with_provider_kinds([(pin, kind)]);
    drop(link);
    let base = Instant::now();
    let time = Arc::new(AtomicU64::new(0));
    let t = time.clone();
    let s = &lab.service;
    let link = Link::with_clock(
        "node".into(),
        account::adapter(lab.db.clone(), s.clone(), lab.store.clone()),
        lab.store.clone(),
        move || base + Duration::from_millis(t.load(Ordering::SeqCst)),
    );
    let c = open(&link, &peer, "back", vec![worker(0)]);
    let end = json!({"tag":"end_worker","session":SESSION,"operation":"end","attempt_id":target});
    refused(s, agent(), end.clone()).await?;
    call(s, end).await?;
    let control = s.reserve(SESSION)?.unwrap();
    let id = control.request().attempt.attempt_id.clone();
    unknown(control.send(&link).await?);
    link.disconnect(c).unwrap();
    time.store(60_000, Ordering::SeqCst);
    let c = open(&link, &peer, "no-ack", vec![]);
    let q = confirm(&id);
    refused(s, person(), q.clone()).await?;
    peer.deliver(
        &link,
        c,
        &ack(&id, false).replace("provider package missing", "session has no live worker"),
        7,
    )
    .unwrap();
    time.store(119_999, Ordering::SeqCst);
    let c = open(&link, &peer, "early", vec![]);
    refused(s, person(), q.clone()).await?;
    link.disconnect(c).unwrap();
    time.store(120_000, Ordering::SeqCst);
    refused(s, person(), q.clone()).await?;
    let c = open(&link, &peer, "live", vec![worker(0)]);
    refused(s, person(), q.clone()).await?;
    peer.deliver(&link, c, &snap("broker-n-a", 0, "crashed"), 8)
        .unwrap();
    refused(s, person(), q.clone()).await?;
    open(&link, &peer, "fresh", vec![]);
    time.store(120_020, Ordering::SeqCst);
    refused(s, agent(), q.clone()).await?;
    refused(s, person(), confirm("other")).await?;
    let digest = lab.cat.pin("fixture")?.digest().to_string();
    let claude = s
        .clone()
        .with_provider_kinds([(digest.clone(), ProviderKind::Claude)]);
    refused(&claude, person(), q.clone()).await?;
    drop(claude);
    let c = open(&link, &peer, "aging", vec![]);
    time.store(140_000, Ordering::SeqCst);
    peer.deliver(&link, c, &frame(json!({"type":"heartbeat"})), 9)
        .unwrap();
    time.store(150_020, Ordering::SeqCst);
    let h = history(s).await?;
    // Even when a separate manual override is eligible, the page
    // must never present it as the way to release a lost prompt.
    assert_eq!(
        h["summary"]["issue"]["input_id"],
        if matches!(
            kind,
            ProviderKind::DeepSeek | ProviderKind::Grok | ProviderKind::PiOpenAi
        ) {
            format!("worker:missing:confirm:{id}")
        } else {
            format!("worker:missing:{target}")
        }
    );
    assert!(
        h["summary"]["issue"]["reason"]
            .as_str()
            .unwrap()
            .contains("Exit is unconfirmed")
    );
    assert_ne!(h["summary"]["again"], "offered");
    let refresh = async {
        tokio::time::sleep(Duration::from_millis(25)).await;
        assert_eq!(
            link.receive(c, &frame(json!({"type":"heartbeat"})), 10),
            Err(Error::Closed)
        );
        open(&link, &peer, "ready", vec![])
    };
    let (response, c) = tokio::join!(call(s, q.clone()), refresh);
    response?;
    call(s, q.clone()).await?;
    call(s, q.clone()).await?;
    s.recover(11).await?;
    assert!(matches!(lab.receipt(&target), Some(Outcome::Unknown(_))));
    assert_eq!(history(s).await?["items"][0]["state"]["tag"], "unknown");
    assert_eq!(peer.commands().len(), 3);
    call(
        s,
        json!({"tag":"resume","operation":"resume","session":SESSION}),
    )
    .await?;
    link.bind(next_epoch()).unwrap();
    let raw = started(1, &target);
    peer.deliver(&link, c, &raw, 12).unwrap();
    assert!(matches!(lab.receipt(&target), Some(Outcome::Unknown(_))));
    let h = history(s).await?;
    assert!(
        h["summary"]["issue"]["reason"]
            .as_str()
            .unwrap_or("")
            .contains("closed worker"),
        "{h}"
    );
    assert_eq!(peer.commands().len(), 3);
    drop(link);
    let lab = lab.reopen();
    call(&lab.service, q).await?;
    assert!(history(&lab.service).await?["summary"]["issue"].is_object());
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn end_anyway_after_restart_waits_again_and_closes_a_running_turn() -> Result<()> {
    let (lab, link, peer, c, target) = prompt().await?;
    peer.deliver(&link, c, &started(1, &target), 5).unwrap();
    lab.service.recover(6).await?;
    peer.deliver(&link, c, &snap("w", 2, "exited"), 7).unwrap();
    call(
        &lab.service,
        json!({"tag":"end_worker","session":SESSION,"operation":"end","attempt_id":target}),
    )
    .await?;
    let control = lab.service.reserve(SESSION)?.unwrap();
    let id = control.request().attempt.attempt_id.clone();
    unknown(control.send(&link).await?);
    peer.deliver(
        &link,
        c,
        &ack(&id, false).replace("provider package missing", "session has no live worker"),
        8,
    )
    .unwrap();
    drop(link);
    let mut lab = lab.reopen();
    let digest = lab.cat.pin("fixture")?.digest().to_owned();
    lab.service = lab
        .service
        .with_provider_kinds([(digest, ProviderKind::Antigravity)]);
    let s = &lab.service;
    let base = Instant::now();
    let time = Arc::new(AtomicU64::new(0));
    let t = time.clone();
    let link = Link::with_clock(
        "node".into(),
        account::adapter(lab.db.clone(), s.clone(), lab.store.clone()),
        lab.store.clone(),
        move || base + Duration::from_millis(t.load(Ordering::SeqCst)),
    );
    open(&link, &peer, "opened", vec![]);
    time.store(59_999, Ordering::SeqCst);
    let c = open(&link, &peer, "inventory", vec![]);
    let q = confirm(&id);
    refused(s, person(), q.clone()).await?;
    time.store(60_000, Ordering::SeqCst);
    assert_eq!(history(s).await?["items"][0]["state"]["tag"], "held");
    call(s, q).await?;
    peer.deliver(&link, c, &ended(2, &target), 10).unwrap();
    drop(link);
    let lab = lab.reopen();
    lab.service.recover(11).await?;
    let h = history(&lab.service).await?;
    assert_eq!(h["items"][0]["state"]["tag"], "ended", "{h}");
    assert!(
        h["summary"]["issue"]["reason"]
            .as_str()
            .unwrap_or("")
            .contains("closed worker")
    );
    assert_eq!(peer.commands().len(), 3);
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn hard_kill_end_cancels_once_then_hibernates_without_deleting() -> Result<()> {
    let (lab, link, peer, c, target) = prompt().await?;
    let s = &lab.service;
    peer.deliver(&link, c, &started(1, &target), 5).unwrap();
    s.recover(6).await?;
    call(
        s,
        json!({"tag":"stop","session":SESSION,"operation":"stop","prompt":"one"}),
    )
    .await?;
    unknown(s.reserve(SESSION)?.unwrap().send(&link).await?);
    call(
        s,
        json!({"tag":"end_worker","session":SESSION,"operation":"end","attempt_id":target}),
    )
    .await?;
    unknown(s.reserve(SESSION)?.unwrap().send(&link).await?);
    assert_eq!(peer.commands().last().unwrap()["command"], "cancel_turn");
    assert!(s.reserve(SESSION)?.is_none());
    peer.deliver(&link, c, &ended(2, &target), 7).unwrap();
    s.recover(8).await?;
    assert!(s.pending_sessions()?.iter().any(|id| id == SESSION));
    let h = s.reserve(SESSION)?.unwrap();
    let id = h.request().attempt.attempt_id.clone();
    unknown(h.send(&link).await?);
    let commands = peer.commands();
    let sleep = commands.last().unwrap();
    assert_eq!(sleep["command"], "hibernate_session");
    assert_eq!(sleep["expected_worker_epoch"], "w");
    let mut snapshot: Value = serde_json::from_str(&snap("w", 3, "exited"))?;
    peer.deliver(&link, c, &snapshot.to_string(), 9).unwrap();
    assert!(link.bind(next_epoch()).is_err());
    snapshot["frame"]["worker"]["exit_detail"] = json!("hibernated");
    peer.deliver(&link, c, &snapshot.to_string(), 10).unwrap();
    peer.deliver(&link, c, &ack(&id, true), 11).unwrap();
    s.recover(12).await?;
    assert!(history(s).await?["summary"]["issue"].is_null());
    call(
        s,
        json!({"tag":"resume","session":SESSION,"operation":"resume"}),
    )
    .await?;
    link.bind(next_epoch()).unwrap();
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn end_anyway_requires_exact_missing_reply_even_after_a_minute() -> Result<()> {
    for (accepted, reason) in [
        (true, ""),
        (false, "session is busy"),
        (false, "worker stop is unconfirmed"),
    ] {
        let (lab, link, peer, c, target) = prompt().await?;
        peer.deliver(&link, c, &snap("w", 1, "crashed"), 1).unwrap();
        let s = &lab.service;
        call(
            s,
            json!({"tag":"end_worker","session":SESSION,"operation":"end","attempt_id":target}),
        )
        .await?;
        let control = s.reserve(SESSION)?.unwrap();
        let id = control.request().attempt.attempt_id.clone();
        unknown(control.send(&link).await?);
        peer.deliver(
            &link,
            c,
            &ack(&id, accepted).replace("provider package missing", reason),
            2,
        )
        .unwrap();
        drop(link);
        let lab = lab.reopen();
        let base = Instant::now();
        let t = Arc::new(AtomicU64::new(0));
        let time = t.clone();
        let link = Link::with_clock(
            "node".into(),
            account::adapter(lab.db.clone(), lab.service.clone(), lab.store.clone()),
            lab.store.clone(),
            move || base + Duration::from_secs(time.load(Ordering::SeqCst)),
        );
        open(&link, &peer, "start", vec![]);
        t.store(61, Ordering::SeqCst);
        open(&link, &peer, "absent", vec![]);
        refused(&lab.service, person(), confirm(&id)).await?;
        assert!(link.bind(next_epoch()).is_err());
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn end_anyway_renews_for_an_unknown_start_without_an_epoch() -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
    Joined::install_events(&db)?;
    let s = fixture_service(db.clone(), catalog().await?, "fixture".into());
    let store = Store::default();
    let peer = Machine::new(&store, None);
    let base = Instant::now();
    let time = Arc::new(AtomicU64::new(0));
    let t = time.clone();
    let link = Link::with_clock(
        "node".into(),
        account::adapter(db.clone(), s.clone(), store.clone()),
        store.clone(),
        move || base + Duration::from_secs(t.load(Ordering::SeqCst)),
    );
    link.enroll(enrollment()).unwrap();
    link.bind(session(SESSION, None)).unwrap();
    let c = open(&link, &peer, "first", vec![]);
    call(&s,json!({"tag":"create","provider":"fixture","session":SESSION,"operation":"one","first":"first"})).await?;
    let start = s.reserve(SESSION)?.unwrap();
    let target = start.request().attempt.attempt_id.clone();
    let reason = "worker exited before readiness";
    peer.refuse_start(reason, true);
    unknown(start.send(&link).await?);
    for r in peer.replies() {
        peer.deliver(&link, c, &r, 3).unwrap();
    }
    let h = history(&s).await?;
    assert_eq!(h["summary"]["start"]["tag"], "unknown");
    assert!(
        h["summary"]["issue"]["reason"]
            .as_str()
            .unwrap()
            .contains(reason)
    );
    assert_eq!(s.end_target(SESSION)?, Some(target.clone()));
    call(
        &s,
        json!({"tag":"end_worker","session":SESSION,"operation":"end","attempt_id":target}),
    )
    .await?;
    let end = s.reserve(SESSION)?.unwrap();
    let id = end.request().attempt.attempt_id.clone();
    unknown(end.send(&link).await?);
    assert!(peer.commands().last().unwrap()["expected_worker_epoch"].is_string());
    for r in peer.replies() {
        peer.deliver(&link, c, &r, 4).unwrap();
    }
    let beat = frame(json!({"type":"heartbeat"}));
    for n in [20, 40, 59] {
        time.store(n, Ordering::SeqCst);
        peer.deliver(&link, c, &beat, 5).unwrap();
    }
    refused(&s, person(), confirm(&id)).await?;
    time.store(60, Ordering::SeqCst);
    refused(&s, agent(), confirm(&id)).await?;
    peer.deliver(&link, c, &beat, 6).unwrap();
    let renew = async {
        tokio::time::sleep(Duration::from_millis(25)).await;
        assert_eq!(link.receive(c, &beat, 7), Err(Error::Closed));
        open(&link, &peer, "new", vec![]);
    };
    let (accepted, ()) = tokio::join!(call(&s, confirm(&id)), renew);
    accepted?;
    let page = history(&s).await?;
    assert_eq!(page["summary"]["again"], "offered", "{page}");
    assert!(
        page["items"][0]["state"].to_string().contains("resume"),
        "{page}"
    );
    s.recover(8).await?;
    assert!(matches!(
        db.attempt(&target)?.unwrap().2,
        Some(Outcome::Unknown(_))
    ));
    assert_eq!(peer.commands().len(), 2);
    call(
        &s,
        json!({"tag":"resume","operation":"resume","session":SESSION}),
    )
    .await?;
    link.bind(next_epoch()).unwrap();
    assert_eq!(s.reserve(SESSION)?.unwrap().request().attempt.epoch, 2);
    Ok(())
}

pub(super) async fn detached(idle: bool, queued: bool, broker: bool) -> Result<()> {
    let (mut lab, link, peer, c, target) = prompt().await?;
    peer.deliver(&link, c, &started(1, &target), 5).unwrap();
    if idle {
        peer.deliver(&link, c, &ended(2, &target), 6).unwrap();
    }
    lab.service.recover(7).await?;
    drop(link);
    let digest = lab.cat.pin("fixture")?.digest().to_owned();
    lab.service = lab
        .service
        .with_provider_kinds([(digest, ProviderKind::Antigravity)]);
    let s = &lab.service;
    let time = Arc::new(AtomicU64::new(0));
    let t = time.clone();
    let base = Instant::now();
    let link = Link::with_clock(
        "node".into(),
        account::adapter(lab.db.clone(), s.clone(), lab.store.clone()),
        lab.store.clone(),
        move || base + Duration::from_millis(t.load(Ordering::SeqCst)),
    );
    let n = if idle { 3 } else { 2 };
    let c = open(&link, &peer, "online", vec![worker(n - 1)]);
    let end = json!({"tag":"end_worker","session":SESSION,"operation":"end","attempt_id":target});
    if queued {
        call(s, end.clone()).await?;
    }
    peer.deliver(&link, c, &snap("w", n, "crashed"), 8).unwrap();
    if broker {
        peer.deliver(&link, c, &snap("broker-n-a", 0, "crashed"), 8)
            .unwrap();
    }
    if !queued {
        call(s, end).await?;
    }
    let control = s.reserve(SESSION)?.unwrap();
    let id = control.request().attempt.attempt_id.clone();
    unknown(control.send(&link).await?);
    assert_eq!(
        peer.commands().last().unwrap()["command"],
        if broker {
            "hibernate_session"
        } else {
            "drain_crashed_worker"
        }
    );
    peer.deliver(
        &link,
        c,
        &ack(&id, false).replace(
            "provider package missing",
            if broker {
                "session has no live worker"
            } else {
                "no live worker attached for session"
            },
        ),
        9,
    )
    .unwrap();
    s.recover(10).await?;
    assert!(s.reserve(SESSION)?.is_none(), "drain must not run twice");
    assert!(
        history(s).await?["summary"]["issue"]["reason"]
            .as_str()
            .unwrap()
            .contains("End anyway")
    );
    for tick in [20_000, 40_000] {
        time.store(tick, Ordering::SeqCst);
        peer.deliver(&link, c, &frame(json!({"type":"heartbeat"})), tick as i64)
            .unwrap();
    }
    time.store(59_999, Ordering::SeqCst);
    refused(s, person(), confirm(&id)).await?;
    time.store(60_000, Ordering::SeqCst);
    call(s, confirm(&id)).await?;
    s.recover(12).await?;
    call(
        s,
        json!({"tag":"resume","session":SESSION,"operation":"fresh"}),
    )
    .await?;
    assert_eq!(peer.commands().len(), 3);
    Ok(())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn cf_queued_cancel() -> Result<()> {
    detached(false, true, true).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn cf_no_broker_snapshot() -> Result<()> {
    detached(false, true, false).await?;
    detached(true, false, false).await?;
    detached(false, false, false).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn cf_healthy_again() -> Result<()> {
    let (lab, link, peer, c, id) = prompt().await?;
    peer.deliver(&link, c, &started(1, &id), 5).unwrap();
    peer.deliver(&link, c, &ended(2, &id), 6).unwrap();
    lab.service.recover(7).await?;
    peer.deliver(&link, c, &snap("w", 3, "crashed"), 8).unwrap();
    peer.deliver(&link, c, &snap("broker-n-a", 0, "crashed"), 8)
        .unwrap();
    peer.deliver(&link, c, &snap("w", 3, "running"), 9).unwrap();
    assert!(history(&lab.service).await?["summary"]["issue"].is_null());
    call(
        &lab.service,
        json!({"tag":"prompt","operation":"two","session":SESSION,"text":"next"}),
    )
    .await?;
    unknown(lab.service.reserve(SESSION)?.unwrap().send(&link).await?);
    assert_eq!(peer.commands().len(), 3);
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn cf_uncertain_drain() -> Result<()> {
    let (lab, link, peer, c, id) = prompt().await?;
    peer.deliver(&link, c, &started(1, &id), 5).unwrap();
    peer.deliver(&link, c, &ended(2, &id), 6).unwrap();
    lab.service.recover(7).await?;
    let mut w: Value = serde_json::from_str(&snap("w", 3, "crashed"))?;
    w["frame"]["worker"]["uncertain_effect"] =
        json!({"method":"fixture","sequence":1798353581880u64});
    peer.deliver(&link, c, &w.to_string(), 8).unwrap();
    drop(link);
    let adapter = account::adapter(lab.db.clone(), lab.service.clone(), lab.store.clone());
    let authority = adapter.authority();
    let link = Link::new("node".into(), adapter, lab.store.clone());
    open(&link, &peer, "again", vec![w["frame"]["worker"].clone()]);
    authority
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
    lab.service.recover(9).await?;
    assert!(lab.service.reserve(SESSION)?.is_none());
    assert!(
        history(&lab.service).await?["summary"]["issue"]["reason"]
            .as_str()
            .unwrap()
            .contains("Only a person")
    );
    assert_eq!(peer.commands().len(), 2);
    call(
        &lab.service,
        json!({"tag":"end_worker","session":SESSION,"operation":"end","attempt_id":id}),
    )
    .await?;
    unknown(lab.service.reserve(SESSION)?.unwrap().send(&link).await?);
    assert_eq!(
        peer.commands().last().unwrap()["acknowledged_uncertain_sequence"],
        1798353581880u64
    );
    Ok(())
}

async fn ck_pending(case: &str) -> Result<()> {
    let (lab, old, peer, _, id) = prompt().await?;
    drop(old);
    let s = &lab.service;
    let adapter = account::adapter(lab.db.clone(), s.clone(), lab.store.clone());
    let authority = adapter.authority();
    let link = Link::new("node".into(), adapter, lab.store.clone());
    let c = open(&link, &peer, "again", vec![worker(0)]);
    let end =
        |op: &str| json!({"tag":"end_worker","session":SESSION,"operation":op,"attempt_id":id});
    peer.deliver(&link, c, &started(1, &id), 5).unwrap();
    s.recover(6).await?;
    if case == "suspended" {
        authority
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
        s.recover(7).await?;
    } else if case != "changed" {
        call(s, end("initial")).await?;
    }
    if matches!(case, "sent" | "suspended") {
        unknown(s.reserve(SESSION)?.unwrap().send(&link).await?);
        assert_eq!(peer.commands().last().unwrap()["command"], "cancel_turn");
    }
    let effect = |n| json!({"event":"update","update":{"sessionUpdate":"cowboy_uncertain_effect","method":"fixture","sequence":n}});
    peer.deliver(&link, c, &event(2, effect(7)), 8).unwrap();
    peer.deliver(&link, c, &ended(3, &id), 9).unwrap();
    peer.deliver(
        &link,
        c,
        &event(4, json!({"event":"status","state":"crashed"})),
        10,
    )
    .unwrap();
    s.recover(11).await?;
    if case == "changed" {
        call(s, end("initial")).await?;
        peer.deliver(&link, c, &event(5, effect(8)), 12).unwrap();
        s.recover(13).await?;
    }
    let r = s.reserve(SESSION)?.unwrap();
    let pending = r.request().attempt.attempt_id.clone();
    let before = peer.commands().len();
    let _ = r.send(&link).await?;
    assert_eq!(peer.commands().len(), before);
    let shown = history(s).await?["summary"]["issue"]["input_id"].clone();
    if case == "dismiss" {
        assert_eq!(shown, pending);
        call(
            s,
            json!({"tag":"dismiss","session":SESSION,"operation":"withdraw","input_id":shown}),
        )
        .await?;
        assert!(s.reserve(SESSION)?.is_none());
        return Ok(());
    }
    call(s, end("acknowledge")).await?;
    let r = s.reserve(SESSION)?.unwrap();
    assert_eq!(r.request().attempt.attempt_id, pending);
    unknown(r.send(&link).await?);
    let commands = peer.commands();
    assert_eq!(commands.len(), before + 1);
    assert_eq!(commands.last().unwrap()["command"], "drain_crashed_worker");
    assert_eq!(
        commands.last().unwrap()["acknowledged_uncertain_sequence"],
        if case == "changed" { 8 } else { 7 }
    );
    assert!(s.reserve(SESSION)?.is_none());
    Ok(())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn ck_cancel_sent() -> Result<()> {
    ck_pending("sent").await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn ck_unsent() -> Result<()> {
    ck_pending("unsent").await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn ck_changed_sequence() -> Result<()> {
    ck_pending("changed").await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn ck_suspended() -> Result<()> {
    ck_pending("suspended").await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn ck_dismiss_shown() -> Result<()> {
    ck_pending("dismiss").await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn ck_running_uncertain() -> Result<()> {
    let (lab, link, peer, c, id) = prompt().await?;
    let s = &lab.service;
    peer.deliver(&link, c, &started(1, &id), 5).unwrap();
    peer.deliver(&link, c, &ended(2, &id), 6).unwrap();
    let mut w = worker(2);
    w["uncertain_effect"] = json!({"method":"fixture","sequence":9});
    peer.deliver(&link, c, &frame(json!({"type":"snapshot","worker":w})), 7)
        .unwrap();
    s.recover(8).await?;
    call(
        s,
        json!({"tag":"end_worker","session":SESSION,"operation":"end","attempt_id":id}),
    )
    .await?;
    unknown(s.reserve(SESSION)?.unwrap().send(&link).await?);
    assert_eq!(
        peer.commands().last().unwrap()["command"],
        "hibernate_session"
    );
    Ok(())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn ck_local_gap() -> Result<()> {
    gap(false).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn ck_local_gap_late_reply() -> Result<()> {
    gap(true).await
}
async fn gap(late: bool) -> Result<()> {
    let (lab, link, peer, c, id) = prompt().await?;
    let s = &lab.service;
    peer.deliver(&link, c, &started(1, &id), 5).unwrap();
    peer.deliver(&link, c, &ended(2, &id), 6).unwrap();
    peer.deliver(&link, c, &snap("w", 3, "crashed"), 7).unwrap();
    peer.deliver(&link, c, &snap("broker-n-a", 0, "crashed"), 8)
        .unwrap();
    s.recover(9).await?;
    call(
        s,
        json!({"tag":"end_worker","session":SESSION,"operation":"end","attempt_id":id}),
    )
    .await?;
    let r = s.reserve(SESSION)?.unwrap();
    let end = r.request().attempt.attempt_id.clone();
    unknown(r.send(&link).await?);
    let missing =
        ack(&end, false).replace("provider package missing", "session has no live worker");
    let returned = snap("w", 3, "running");
    let (first, second) = if late {
        (&returned, &missing)
    } else {
        (&missing, &returned)
    };
    peer.deliver(&link, c, first, 10).unwrap();
    peer.deliver(&link, c, second, 11).unwrap();
    s.recover(12).await?;
    refused(s, person(), confirm(&end)).await?;
    assert!(history(s).await?["summary"]["issue"].is_null());
    call(
        s,
        json!({"tag":"prompt","operation":"two","session":SESSION,"text":"next"}),
    )
    .await?;
    unknown(s.reserve(SESSION)?.unwrap().send(&link).await?);
    assert_eq!(peer.commands().last().unwrap()["command"], "prompt");
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn lost_start_inventory_checks_provider_and_outcome() -> Result<()> {
    for (provider, refused) in [("antigravity", false), ("fixture", false), ("codex", true)] {
        let root = tempfile::tempdir()?;
        let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
        Joined::install_events(&db)?;
        let s = fixture_service(db.clone(), catalog_for(provider).await?, "fixture".into())
            .with_login_generation(|| Some(1));
        let store = Store::default();
        let peer = Machine::new(&store, None);
        let link = Link::new(
            "node".into(),
            account::adapter(db.clone(), s.clone(), store.clone()),
            store.clone(),
        );
        link.enroll(enrollment()).unwrap();
        let mut bound = named(&store);
        bound.launch.provider = provider.into();
        store.route(&bound.launch);
        open(&link, &peer, "first", vec![]);
        peer.allow_google();
        link.bind(bound).unwrap();
        call(&s,json!({"tag":"create","provider":provider,"session":SESSION,"operation":"one","first":"first"})).await?;
        let start = s.reserve(SESSION)?.unwrap();
        let id = start.request().attempt.attempt_id.clone();
        unknown(start.send(&link).await?);
        if refused {
            let result = Outcome::NotWritten(a::NotWritten {
                tag: a::NotWrittenTag::NotWritten,
                proof: "not-started".into(),
            });
            let (scope, attempt, _) = db.attempt(&id)?.unwrap();
            db.settle(&scope, &attempt, &result)?;
        }
        drop(link);
        let link = Link::new(
            "node".into(),
            account::adapter(db.clone(), s.clone(), store.clone()),
            store.clone(),
        );
        open(&link, &peer, "second", vec![]);
        let unreachable = db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT body FROM link_views WHERE session=?",
                [SESSION],
                |r| r.get::<_, Vec<u8>>(0),
            )?)
        })?;
        let page = history(&s).await?;
        assert_eq!(
            serde_json::from_slice::<Value>(&unreachable)?["unreachable"],
            provider == "antigravity",
            "{page}"
        );
        if provider == "antigravity" {
            assert_eq!(page["items"][0]["state"]["tag"], "held", "{page}");
            assert_eq!(page["summary"]["worker"]["attempt_id"], id, "{page}");
        }
    }
    Ok(())
}

#[test]
#[ignore = "staged Pack"]
fn lost_start_only_rebinds_end_to_its_own_start() -> Result<()> {
    for (scope, session_id, epoch, action, matches) in [
        ("fixture", SESSION, 1, Action::Start, true),
        ("other", SESSION, 1, Action::Start, false),
        ("fixture", "n-other", 1, Action::Start, false),
        ("fixture", SESSION, 2, Action::Start, false),
        ("fixture", SESSION, 1, Action::Prompt("text".into()), false),
    ] {
        // Claim a real attempt, then point an unanswered End at it. Each
        // negative case disagrees with the target on exactly one field.
        let prompt = action != Action::Start;
        let (lab, link) = setup(prompt);
        let peer = lab.peer();
        let workers = if prompt { vec![worker(0)] } else { vec![] };
        open(&link, &peer, "first", workers);
        let target = lab.effect("target", action);
        unknown(if prompt {
            run(link.write(&target, "text"))
        } else {
            run(link.start(&target))
        });
        drop(link);
        let unbound = format!("unbound-start-{epoch}");
        lab.db.write_with(|tx| {
            tx.execute(
                "INSERT INTO service_ends(session,epoch,worker,target,effect)
                 VALUES(?,?,?,?,'pending-end')",
                (session_id, epoch, &unbound, &target.attempt_id),
            )?;
            Ok(())
        })?;
        let service = fixture_service(lab.db.clone(), lab.cat.clone(), scope.into());
        let mut adapter = account::adapter(lab.db.clone(), service, lab.store.clone());
        let prior = adapter.view(session_id).unwrap();
        let mut binding = session(session_id, Some("returned"));
        binding.account = scope.into();
        binding.epoch = epoch;
        let next = machine_link::View::new(binding).unwrap();
        adapter.bind(&next, prior.as_ref(), None).unwrap();
        let actual: String = lab.db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT worker FROM service_ends WHERE effect='pending-end'",
                [],
                |r| r.get(0),
            )?)
        })?;
        assert_eq!(
            actual,
            if matches { "returned" } else { &unbound },
            "{scope} {session_id} epoch {epoch} prompt={prompt}"
        );
    }
    Ok(())
}
