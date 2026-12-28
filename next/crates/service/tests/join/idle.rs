use super::*;
use service::{http::Backend, join::StartGate};

enum Exit {
    Planned,
    Concurrent,
    Unexpected,
    UnknownWrite,
    NoGrant,
}
use Exit::*;

async fn scenario(
    provider: &str,
    exit: Exit,
    held: bool,
    agent: bool,
    restarts: bool,
) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Journal::create(&dir.path().join("db"), &dir.path().join("witness"))?;
    Joined::install_events(&db)?;
    let catalog = catalog_for(provider).await?;
    let digest = catalog.pin(provider)?.digest().to_string();
    let s = fixture_service(db.clone(), catalog.clone(), "fixture".into())
        .with_idle_plugins([digest.clone()]);
    let caller = if agent {
        Caller::AgentSession {
            session: "creator".into(),
        }
    } else {
        Caller::Person {
            subject: "reader".into(),
        }
    };
    let mut create = json!({"tag":"create","provider":provider,"session":"n-a","operation":"one"});
    if matches!(exit, UnknownWrite) {
        create["first"] = json!("earlier");
    }
    s.execute(caller.clone(), serde_json::from_value(create)?)
        .await
        .unwrap();
    let start = fixture_claim(&db, &s, "n-a")?;
    let outcome = Outcome::Written(a::Written {
        tag: a::WrittenTag::Written,
    });
    s.record_result(&start.request().attempt, &outcome)?;
    drop(start);
    s.step("n-a", 1).await?;
    let ready = event(0, json!({"event":"status","state":"running"}));
    Joined::receive(
        &db,
        &machine_link::Source {
            session: "n-a",
            epoch: "w",
            position: 1,
            raw: &ready,
            event: None,
        },
    )?;
    s.follow("n-a", "w", 2).await?;
    if matches!(exit, UnknownWrite) {
        let write = fixture_claim(&db, &s, "n-a")?;
        s.record_result(
            &write.request().attempt,
            &Outcome::Unknown(a::Unknown {
                tag: a::UnknownTag::Unknown,
            }),
        )?;
        s.step("n-a", 2).await?;
    }
    let raw = event(
        1,
        json!({"event":"status","state":"exited","detail":"idle"}),
    );
    let source = machine_link::Source {
        session: "n-a",
        epoch: "w",
        position: 2,
        raw: &raw,
        event: None,
    };
    assert!(Joined::receive_idle_exit(&db, &source, 2).is_err());
    if !matches!(exit, Unexpected) {
        Joined::receive_idle_exit(&db, &source, 1)?;
    } else {
        Joined::receive(&db, &source)?;
    }
    drop(s);
    drop(db);
    let db = Journal::open(&dir.path().join("db"), &dir.path().join("witness"))?;
    let grant = (!matches!(exit, NoGrant)).then_some(digest);
    let s = fixture_service(db.clone(), catalog, "fixture".into())
        .with_idle_plugins(grant)
        .with_admission(move |_| {
            if held {
                StartGate::Held
            } else {
                StartGate::Open
            }
        });
    assert!(s.recover(3).await?.is_empty());
    assert!(s.reserve("n-a")?.is_none());
    let prompt = json!({"tag":"prompt","operation":"two","session":"n-a","text":"next"});
    if matches!(exit, Concurrent) {
        return concurrent(s, caller, prompt).await;
    }
    for _ in 0..2 {
        s.execute(caller.clone(), serde_json::from_value(prompt.clone())?)
            .await
            .unwrap();
    }
    let c = if restarts {
        Some(fixture_claim(&db, &s, "n-a")?)
    } else {
        s.reserve("n-a")?
    };
    if restarts {
        let c = c.expect("missing fresh worker");
        assert!(
            matches!(c.request().action, machine_link::Action::Start),
            "old worker used"
        );
        assert_eq!(c.request().attempt.epoch, 2);
        assert_eq!(
            c.by(),
            if agent {
                account_authority::By::Program
            } else {
                account_authority::By::Person
            }
        );
        s.record_result(&c.request().attempt, &outcome)?;
        s.step("n-a", 4).await?;
        let write = fixture_claim(&db, &s, "n-a")?;
        assert!(
            matches!(&write.request().action,machine_link::Action::Prompt(text) if text=="next")
        );
        assert_eq!(write.request().attempt.epoch, 2);
    } else {
        assert!(c.is_none(), "unapproved restart for {provider}");
        let h = history(&s).await?;
        let items = h["items"].as_array().unwrap();
        assert_eq!(items.last().unwrap()["text"], "next");
        if matches!(exit, UnknownWrite) {
            assert_eq!(items[0]["state"]["tag"], "unknown");
        }
    }
    assert!(s.reserve("n-a")?.is_none());
    Ok(())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn approved_normal_exit() -> Result<()> {
    scenario("codex", Planned, false, true, true).await?;
    scenario("antigravity", Planned, false, false, true).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn no_inferred_restart() -> Result<()> {
    scenario("codex", NoGrant, false, true, false).await?;
    scenario("codex", UnknownWrite, false, true, false).await?;
    scenario("codex", Unexpected, false, true, false).await?;
    scenario("codex", Planned, true, true, false).await?;
    scenario("other", Planned, false, true, false).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn overlap_idle_prompt_with_changed_admission_and_lookup() -> Result<()> {
    scenario("codex", Concurrent, false, false, false).await
}

async fn concurrent(s: Joined, caller: Caller, prompt: Value) -> Result<()> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let calls = std::sync::Arc::new(AtomicUsize::new(0));
    let gate = calls.clone();
    let s = s.with_admission(move |_| {
        if gate.fetch_add(1, Ordering::SeqCst) == 0 {
            StartGate::Spacing
        } else {
            StartGate::Open
        }
    });
    let lookup = json!({"tag":"lookup","operation":"two","session":"n-a"});
    let (first, second, read) = tokio::join!(biased;
        s.execute(caller.clone(), serde_json::from_value(prompt.clone())?),
        s.execute(caller.clone(), serde_json::from_value(prompt.clone())?),
        s.execute(caller, serde_json::from_value(lookup.clone())?));
    assert!(matches!(first, Ok(Response::Accepted(_))));
    assert!(
        matches!(&second, Err(e) if e.rule == "still in progress")
            && matches!(&read, Err(e) if e.rule == "still in progress"),
        "repeat {second:?}, lookup {read:?}"
    );
    assert_eq!(call(&s, prompt).await?["tag"], "accepted");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let page = call(&s, lookup).await?;
    assert_eq!(page["record"]["items"].as_array().unwrap().len(), 1);
    Ok(())
}

/// A held account or usage group. The prompt waits in the queue, no command
/// is claimed for it, and it runs once after the release.
#[tokio::test]
#[ignore = "staged Pack"]
async fn held_prompt_waits_in_the_queue_and_runs_after_the_release() -> Result<()> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let dir = tempfile::tempdir()?;
    let db = Journal::create(&dir.path().join("db"), &dir.path().join("witness"))?;
    Joined::install_events(&db)?;
    let catalog = catalog_for("antigravity").await?;
    let digest = catalog.pin("antigravity")?.digest().to_string();
    let hold = std::sync::Arc::new(AtomicBool::new(false));
    let gate = hold.clone();
    let s = fixture_service(db.clone(), catalog, "fixture".into())
        .with_idle_plugins([digest])
        .with_admission(move |_| {
            if gate.load(Ordering::SeqCst) {
                StartGate::AccountHold
            } else {
                StartGate::Open
            }
        });
    s.recover(1).await?;
    let caller = Caller::Person {
        subject: "reader".into(),
    };
    let create =
        json!({"tag":"create","provider":"antigravity","session":"n-a","operation":"one"});
    s.execute(caller.clone(), serde_json::from_value(create)?)
        .await
        .unwrap();
    let start = fixture_claim(&db, &s, "n-a")?;
    s.record_result(
        &start.request().attempt,
        &Outcome::Written(a::Written {
            tag: a::WrittenTag::Written,
        }),
    )?;
    drop(start);
    s.step("n-a", 1).await?;
    let ready = event(0, json!({"event":"status","state":"running"}));
    Joined::receive(
        &db,
        &machine_link::Source {
            session: "n-a",
            epoch: "w",
            position: 1,
            raw: &ready,
            event: None,
        },
    )?;
    s.follow("n-a", "w", 2).await?;
    hold.store(true, Ordering::SeqCst);
    let prompt = json!({"tag":"prompt","operation":"two","session":"n-a","text":"next"});
    for _ in 0..2 {
        s.execute(caller.clone(), serde_json::from_value(prompt.clone())?)
            .await
            .unwrap();
    }
    s.recover(3).await?;
    assert!(s.reserve("n-a")?.is_none(), "handed out during the hold");
    let items = history(&s).await?["items"].clone();
    assert_eq!(items.as_array().unwrap().len(), 1, "{items}");
    assert_eq!(items[0]["state"]["tag"], "waiting", "{items}");
    hold.store(false, Ordering::SeqCst);
    s.recover(4).await?;
    let write = fixture_claim(&db, &s, "n-a")?;
    assert!(matches!(&write.request().action,machine_link::Action::Prompt(text) if text=="next"));
    assert_eq!(write.request().attempt.epoch, 1);
    Ok(())
}
