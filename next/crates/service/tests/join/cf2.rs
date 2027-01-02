//! Runtime frames from a disposable guest with a synthetic provider.
//! Adapt only the session, launch and generated command IDs to this Lab.
//! Keep event positions, retransmissions, worker epochs and replies intact.
use super::*;
use clock::Instant;
use service::http::Backend;
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

fn adapt(w: &mut Value) {
    w["session_id"] = json!(SESSION);
    if w["worker_epoch"] == "broker-n-test" {
        w["worker_epoch"] = json!("broker-n-a");
    }
    if !w["launch"].is_null() {
        w["launch"] = json!(session(SESSION, None).launch);
    }
    w["generation"] = json!("build");
}

async fn replay(raw: &str, inventory: Option<&str>) -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
    Joined::install_events(&db)?;
    let cat = catalog().await?;
    let service = fixture_service(db.clone(), cat.clone(), "fixture".into());
    let lab = Lab {
        root,
        service,
        db,
        cat,
        store: Store::default(),
    };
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
    link.enroll(enrollment()).unwrap();
    link.bind(session(SESSION, None)).unwrap();
    let peer = lab.peer();
    let c = open(&link, &peer, "one", vec![]);
    call(s,json!({"tag":"create","provider":"fixture","session":SESSION,"operation":"one","first":"one"})).await?;
    unknown(s.reserve(SESSION)?.unwrap().send(&link).await?);
    let mut prompt = None;
    let mut end = None;
    let mut cmd = None;
    let mut epoch = Value::Null;
    for (i, line) in raw.lines().enumerate() {
        if i == 7 {
            s.recover(1).await?;
            let next = s.reserve(SESSION)?.unwrap();
            prompt = Some(next.request().attempt.attempt_id.clone());
            unknown(next.send(&link).await?);
        }
        let mut v: Value = serde_json::from_str(line)?;
        let f = &mut v["frame"];
        match f["type"].as_str().unwrap() {
            "snapshot" => {
                adapt(&mut f["worker"]);
                if i == 0 {
                    epoch = f["worker"]["worker_epoch"].clone();
                }
            }
            "worker_event" | "command_ack" => {
                f["session_id"] = json!(SESSION);
                if i == 8 {
                    cmd = Some(f["command_id"].as_str().unwrap().to_owned());
                }
                if let Some(id) = &cmd {
                    v = serde_json::from_str(&v.to_string().replace(id, prompt.as_ref().unwrap()))?;
                }
                if let Some(id) = &end {
                    assert_eq!(v["frame"]["reason"], "session has no live worker");
                    assert_eq!(v["frame"]["command_id"], "end:n-test:1");
                    v["frame"]["command_id"] = json!(id);
                }
            }
            "core_command" => {
                s.recover(7).await?;
                call(s,json!({"tag":"end_worker","session":SESSION,"operation":"end","attempt_id":prompt})).await?;
                let control = s.reserve(SESSION)?.unwrap();
                let id = control.request().attempt.attempt_id.clone();
                unknown(control.send(&link).await?);
                let expected = &mut f["command"];
                expected["session_id"] = json!(SESSION);
                expected["command_id"] = json!(id);
                assert_eq!(expected["expected_worker_epoch"], epoch);
                assert_eq!(peer.commands().last().unwrap(), expected);
                end = Some(id);
                continue;
            }
            _ => panic!("unexpected recording frame {i}"),
        }
        peer.deliver(&link, c, &v.to_string(), i as i64 + 3)
            .unwrap();
    }
    s.recover(40).await?;
    if let Some(id) = end {
        assert!(s.reserve(SESSION)?.is_none());
        let confirm =
            json!({"tag":"end_anyway","session":SESSION,"operation":"review","end_id":id});
        for tick in [20_000, 40_000] {
            time.store(tick, Ordering::SeqCst);
            peer.deliver(&link, c, &frame(json!({"type":"heartbeat"})), tick as i64)
                .unwrap();
        }
        time.store(59_999, Ordering::SeqCst);
        assert!(
            s.execute(
                Caller::Person {
                    subject: "reader".into()
                },
                serde_json::from_value(confirm.clone())?
            )
            .await
            .is_err()
        );
        time.store(60_000, Ordering::SeqCst);
        call(s, confirm).await?;
        s.recover(60_001).await?;
        call(
            s,
            json!({"tag":"resume","session":SESSION,"operation":"fresh"}),
        )
        .await?;
    } else if let Some(raw) = inventory {
        let mut w: Value = serde_json::from_str(raw)?;
        adapt(&mut w);
        assert_eq!(w["worker_epoch"], epoch);
        link.disconnect(c).unwrap();
        open(&link, &peer, "again", vec![w.clone()]);
        s.recover(41).await?;
        call(
            s,
            json!({"tag":"end_worker","session":SESSION,"operation":"end","attempt_id":prompt}),
        )
        .await?;
        unknown(s.reserve(SESSION)?.unwrap().send(&link).await?);
        let commands = peer.commands();
        let drain = commands.last().unwrap();
        assert_eq!(drain["command"], "drain_crashed_worker");
        assert_eq!(
            drain["acknowledged_uncertain_sequence"],
            w["uncertain_effect"]["sequence"]
        );
    } else {
        assert!(history(s).await?["summary"]["issue"].is_null());
        call(
            s,
            json!({"tag":"prompt","operation":"two","session":SESSION,"text":"next"}),
        )
        .await?;
        unknown(s.reserve(SESSION)?.unwrap().send(&link).await?);
    }
    assert_eq!(peer.commands().len(), 3);
    Ok(())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn idle() -> Result<()> {
    replay(include_str!("cf2/idle.jsonl"), None).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn busy() -> Result<()> {
    replay(include_str!("cf2/busy.jsonl"), None).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn local_gap() -> Result<()> {
    replay(include_str!("cf2/local-gap.jsonl"), None).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn uncertain() -> Result<()> {
    replay(
        include_str!("cf2/uncertain.jsonl"),
        Some(include_str!("cf2/uncertain-inventory.json")),
    )
    .await
}
