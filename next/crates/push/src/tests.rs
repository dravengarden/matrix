use super::*;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;

fn fixture() -> Result<(tempfile::TempDir, Journal, Config)> {
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
    let key = root.path().join("key");
    std::fs::write(&key, [7; 32])?;
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600))?;
    Ok((
        root,
        db,
        Config {
            private_key_file: key,
            subject: "mailto:push@example.invalid".into(),
            origins: vec!["https://push.invalid".into()],
        },
    ))
}
fn subscription() -> serde_json::Value {
    let secret = p256::SecretKey::from_slice(&[8; 32]).unwrap();
    json!({"tag":"subscribe","operation":"sub","endpoint":"https://push.invalid/a",
     "keys":{"p256dh":URL_SAFE_NO_PAD.encode(secret.public_key().to_sec1_bytes()),"auth":URL_SAFE_NO_PAD.encode([1;16])}})
}
fn edit(p: &Push, body: serde_json::Value) -> Result<Stored> {
    p.edit(serde_json::from_value(body)?)
}
fn record(p: &Push, attempt: &str, request: Option<&str>) -> Result<()> {
    p.db.write_with(|tx| {
        p.record(
            tx,
            "n-test",
            attempt,
            request,
            if request.is_some() {
                Kind::Approval
            } else {
                Kind::Finished
            },
            false,
        )
    })
}
#[test]
fn receipt_survives_a_change_of_allowed_push_origins() -> Result<()> {
    let (_root, db, mut cfg) = fixture()?;
    let receipt = edit(&Push::open(db.clone(), &cfg, "scope")?, subscription())?;
    cfg.origins = vec!["https://other.invalid".into()];
    let p = Push::open(db, &cfg, "scope")?;
    assert_eq!(edit(&p, subscription())?, receipt);
    let mut body = subscription();
    body["operation"] = json!("fresh");
    assert!(edit(&p, body).is_err());
    Ok(())
}
#[test]
fn subscription_replay_and_removal() -> Result<()> {
    let (_root, db, cfg) = fixture()?;
    let p = Push::open(db, &cfg, "scope")?;
    for endpoint in [
        "http://push.invalid/a",
        "https://other.invalid/a",
        "https://push.invalid:444/a",
        "https://id@push.invalid/a",
        "https://push.invalid/a#x",
    ] {
        let mut bad = subscription();
        bad["endpoint"] = json!(endpoint);
        assert!(edit(&p, bad).is_err());
    }
    let mut bad = subscription();
    bad["keys"]["p256dh"] = json!("invalid");
    assert!(edit(&p, bad).is_err());
    let receipt = edit(&p, subscription())?;
    assert_eq!(receipt, edit(&p, subscription())?);
    let mut conflict = subscription();
    conflict["endpoint"] = json!("https://push.invalid/b");
    assert!(edit(&p, conflict).is_err());
    record(&p, "first", None)?;
    let remove = json!({"tag":"remove","operation":"remove","endpoint":"https://push.invalid/a"});
    edit(&p, remove.clone())?;
    edit(&p, subscription())?;
    record(&p, "second", None)?;
    assert!(p.take()?.is_none());
    let mut again = subscription();
    again["operation"] = json!("again");
    edit(&p, again)?;
    edit(&p, remove)?;
    record(&p, "third", None)?;
    assert!(p.take()?.is_some());
    Ok(())
}
#[tokio::test]
async fn claim_survives_loss_and_payload_is_minimal() -> Result<()> {
    let (root, db, cfg) = fixture()?;
    let p = Push::open(db, &cfg, "scope")?;
    edit(&p, subscription())?;
    let lost: Result<()> = p.db.write_with(|tx| {
        p.record(tx, "n-test", "first", None, Kind::Finished, false)?;
        anyhow::bail!("rollback")
    });
    assert!(lost.is_err());
    assert!(p.take()?.is_none());
    for _ in 0..2 {
        record(&p, "first", Some("private question"))?;
        record(&p, "first", None)?;
    }
    let item = p.take()?.unwrap();
    let request = p.build(&item)?;
    assert!(
        request.headers()["authorization"]
            .to_str()?
            .starts_with("vapid t=")
    );
    let body = web_push_native::decrypt(
        request.body().unwrap().as_bytes().unwrap().to_vec(),
        &p256::SecretKey::from_slice(&[8; 32])?,
        &[1; 16].into(),
    )?;
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body)?,
        json!({"session":"n-test","kind":"approval"})
    );
    drop(p);
    let db = Journal::open(&root.path().join("db"), &root.path().join("stamp"))?;
    let p = Push::open(db, &cfg, "scope")?;
    record(&p, "first", Some("private question"))?;
    record(&p, "first", None)?;
    assert_eq!(p.take()?.unwrap().notice.kind, Kind::Finished);
    assert!(p.take()?.is_none());
    Ok(())
}
#[tokio::test]
async fn failed_and_stalled_delivery_never_lock_the_journal_or_retry() -> Result<()> {
    let (_root, db, cfg) = fixture()?;
    let p = Push::open(db, &cfg, "scope")?;
    edit(&p, subscription())?;
    record(&p, "first", None)?;
    let (started, ready) = tokio::sync::oneshot::channel();
    let worker = p.clone();
    let task = tokio::spawn(async move {
        worker
            .once(|_| async move {
                started.send(()).unwrap();
                std::future::pending().await
            })
            .await
    });
    ready.await?;
    record(&p, "second", Some("request"))?;
    task.abort();
    let _ = task.await;
    assert!(
        p.once(|_| async { anyhow::bail!("offline") })
            .await
            .is_err()
    );
    record(&p, "second", Some("request"))?;
    assert!(p.take()?.is_none());
    Ok(())
}

#[tokio::test]
async fn expired_device_does_not_remove_a_replacement() -> Result<()> {
    let (_root, db, cfg) = fixture()?;
    let p = Push::open(db, &cfg, "scope")?;
    edit(&p, subscription())?;
    record(&p, "first", None)?;
    p.once(|_| async {
        let mut replacement = subscription();
        replacement["operation"] = json!("new");
        replacement["keys"]["auth"] = json!(URL_SAFE_NO_PAD.encode([2; 16]));
        edit(&p, replacement)?;
        Ok(410)
    })
    .await?;
    record(&p, "next", None)?;
    assert!(p.once(|_| async { Ok(404) }).await?);
    record(&p, "last", None)?;
    assert!(p.take()?.is_none());
    Ok(())
}

#[test]
fn new_scope_cannot_inherit_a_device_or_a_pending_send() -> Result<()> {
    let (_root, db, cfg) = fixture()?;
    let p = Push::open(db.clone(), &cfg, "scope")?;
    edit(&p, subscription())?;
    record(&p, "first", None)?;
    drop(p);
    let p = Push::open(db, &cfg, "changed")?;
    record(&p, "later", None)?;
    assert!(p.take()?.is_none());
    Ok(())
}

#[test]
fn a_device_gets_only_what_it_chose_and_nothing_of_a_muted_session() -> Result<()> {
    let (_root, db, cfg) = fixture()?;
    let p = Push::open(db.clone(), &cfg, "scope")?;
    let choose = |operation: &str, input: bool, completed: bool| json!({"tag":"choose","operation":operation,"endpoint":"https://push.invalid/a","choices":{"input":input,"error":true,"completed":completed}});
    assert!(edit(&p, choose("early", true, true)).is_err());
    edit(&p, subscription())?;
    let read = |p: &Push| -> Result<_> {
        Ok(serde_json::to_value(
            p.choices("https://push.invalid/a")?.choices,
        )?)
    };
    assert_eq!(
        read(&p)?,
        json!({"input":true,"error":true,"completed":true})
    );
    edit(&p, choose("one", true, false))?;
    edit(&p, choose("one", true, false))?;
    assert!(edit(&p, choose("one", false, false)).is_err());
    let queued = || {
        db.read_with(|tx| {
            Ok(tx.query_row("SELECT count(*) FROM push_queue", [], |r| {
                r.get::<_, u64>(0)
            })?)
        })
    };
    record(&p, "finished", None)?;
    assert_eq!(queued()?, 0);
    record(&p, "finished", Some("question"))?;
    assert_eq!(queued()?, 1);
    let quiet =
        |muted| db.write_with(|tx| p.record(tx, "n-test", "quiet", None, Kind::Failed, muted));
    quiet(true)?;
    // Unmuting later tells nothing about the past.
    quiet(false)?;
    assert_eq!(queued()?, 1);
    // New keys of the same browser keep its choices, a removal forgets them.
    let mut keys = subscription();
    keys["operation"] = json!("keys");
    keys["keys"]["auth"] = json!(URL_SAFE_NO_PAD.encode([2; 16]));
    edit(&p, keys)?;
    let p = Push::open(db.clone(), &cfg, "scope")?;
    assert_eq!(read(&p)?["completed"], false);
    edit(
        &p,
        json!({"tag":"remove","operation":"gone","endpoint":"https://push.invalid/a"}),
    )?;
    assert!(read(&p).is_err());
    let mut again = subscription();
    again["operation"] = json!("again");
    edit(&p, again)?;
    assert_eq!(read(&p)?["completed"], true);
    Ok(())
}

#[test]
fn presence_defers_only_completion_and_failure_until_last_device_leaves() -> Result<()> {
    let (_root, db, cfg) = fixture()?;
    let p = Push::open(db, &cfg, "owner")?;
    edit(&p, subscription())?;
    assert!(p.presence("bad id".into(), Some("n-test".into())).is_err());
    for name in ["desktop", "phone"] {
        p.presence(name.into(), Some("n-test".into()))?;
    }
    record(&p, "a", None)?;
    p.db.write_with(|tx| p.record(tx, "n-test", "b", None, Kind::Failed, false))?;
    record(&p, "c", Some("approval"))?;
    p.db.write_with(|tx| p.record(tx, "n-test", "d", Some("q"), Kind::Question, false))?;
    p.db.write_with(|tx| p.record(tx, "n-other", "e", None, Kind::Finished, false))?;
    assert_eq!(p.take()?.unwrap().notice.kind, Kind::Approval);
    assert_eq!(p.take()?.unwrap().notice.kind, Kind::Question);
    assert_eq!(p.take()?.unwrap().notice.session, "n-other");
    p.presence("desktop".into(), None)?;
    assert!(p.take()?.is_none());
    p.presence("phone".into(), Some("n-other".into()))?;
    assert_eq!(p.take()?.unwrap().notice.kind, Kind::Finished);
    p.presence("phone".into(), Some("n-test".into()))?;
    assert!(p.take()?.is_none());
    p.leases.lock().unwrap().get_mut("phone").unwrap().1 = Instant::now();
    assert_eq!(p.take()?.unwrap().notice.kind, Kind::Failed);
    assert!(p.take()?.is_none());
    Ok(())
}

/// A release that does not know the kind would stop at the first such row.
#[test]
fn a_used_up_limit_waits_outside_the_queue() -> Result<()> {
    let (_root, db, cfg) = fixture()?;
    let p = Push::open(db, &cfg, "scope")?;
    edit(&p, subscription())?;
    let limit = |attempt: &str| {
        p.db.write_with(|tx| p.record(tx, "n-test", attempt, Some("1"), Kind::Limit, false))
    };
    limit("a")?;
    limit("a")?;
    record(&p, "b", None)?;
    let queued: u64 = p
        .db
        .read_with(|tx| Ok(tx.query_row("SELECT count(*) FROM push_queue", [], |r| r.get(0))?))?;
    assert_eq!(queued, 1);
    // Not while its session is open on a screen.
    p.presence("phone".into(), Some("n-test".into()))?;
    assert!(p.take()?.is_none());
    p.presence("phone".into(), None)?;
    assert_eq!(p.take()?.unwrap().notice.kind, Kind::Finished);
    assert_eq!(p.take()?.unwrap().notice.kind, Kind::Limit);
    assert!(p.take()?.is_none());
    limit("c")?;
    edit(
        &p,
        json!({"tag":"remove","operation":"gone","endpoint":"https://push.invalid/a"}),
    )?;
    let mut again = subscription();
    again["operation"] = json!("again");
    edit(&p, again)?;
    assert!(p.take()?.is_none());
    Ok(())
}

/// The release before leaves a waiting limit notice alone, also when it ends
/// the device or the session of it.
#[test]
fn a_limit_notice_that_lost_its_purpose_ends_once() -> Result<()> {
    let (root, db, cfg) = fixture()?;
    let p = Push::open(db.clone(), &cfg, "scope")?;
    edit(&p, subscription())?;
    let put = |key: &str, at: u64, device: &str, session: &str| {
        db.write_with(|tx| {
            tx.execute(
                "INSERT INTO service_about_layout VALUES('push-limit:'||?,?,?,?)",
                (
                    key,
                    at,
                    device,
                    json!({"session":session,"kind":"limit"}).to_string(),
                ),
            )?;
            Ok(())
        })
    };
    let now = now_ms()?;
    put("away", now, "gone", "n-test")?;
    let stamp = || std::fs::read(root.path().join("stamp"));
    let before = stamp()?;
    assert!(p.take()?.is_none());
    assert_eq!(stamp()?, before, "a look was an empty commit");

    put("old", now - KEPT_MS, "sub", "n-test")?;
    put("erased", now, "sub", "n-erased")?;
    put("waits", now, "sub", "n-test")?;
    db.write_with(|tx| {
        Ok(tx.execute_batch(
            "CREATE TABLE service_sessions(session TEXT PRIMARY KEY) STRICT;
             INSERT INTO service_sessions VALUES('n-test');
             INSERT INTO service_about_layout VALUES('a person',0,'','{}');",
        )?)
    })?;
    let p = Push::open(db.clone(), &cfg, "scope")?;
    let left: String = db.read_with(|tx| {
        Ok(tx.query_row(
            "SELECT group_concat(owner) FROM (SELECT owner FROM service_about_layout ORDER BY owner)",
            [],
            |r| r.get(0),
        )?)
    })?;
    assert_eq!(left, "a person,push-limit:waits");
    assert_eq!(p.take()?.unwrap().notice.session.as_str(), "n-test");
    assert!(p.take()?.is_none());
    Ok(())
}
