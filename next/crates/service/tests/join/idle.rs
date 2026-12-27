use super::*;
use service::{http::Backend, join::StartGate};

enum Exit {
    Planned,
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
