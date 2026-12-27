use super::*;
use service::http::Backend;

fn person() -> Caller {
    Caller::Person {
        subject: "reader".into(),
    }
}
fn stop(op: &str) -> Value {
    json!({"tag":"stop","session":SESSION,"operation":op,"prompt":"one"})
}
fn end(op: &str, id: &str) -> Value {
    json!({"tag":"end_worker","operation":op,"session":SESSION,"attempt_id":id})
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn bh_lost_stop_only_a_new_person_command_repeats_the_same_turn() -> Result<()> {
    lost_control(true, false, false).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn bh_end_worker_after_lost_stop() -> Result<()> {
    lost_control(true, true, false).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn bh_lost_end_only_a_new_person_command_repeats_the_same_worker() -> Result<()> {
    lost_control(false, true, false).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn bh_late_prompt_evidence_does_not_cancel_the_worker_end_request() -> Result<()> {
    lost_control(false, true, true).await
}

async fn lost_control(running: bool, ending: bool, late: bool) -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
    Joined::install_events(&db)?;
    let s = fixture_service(db.clone(), catalog().await?, "fixture".into());
    let store = Store::default();
    let link = Link::new(
        "node".into(),
        account::adapter(db.clone(), s.clone(), store.clone()),
        store.clone(),
    );
    let peer = Machine::new(&store, None);
    link.enroll(enrollment()).unwrap();
    link.bind(session(SESSION, None)).unwrap();
    let c = open(&link, &peer, "one", vec![]);
    call(&s,json!({"tag":"create","provider":"fixture","session":SESSION,"operation":"one","first":"first"})).await?;
    unknown(s.reserve(SESSION)?.unwrap().send(&link).await?);
    link.bind(session(SESSION, Some("w"))).unwrap();
    peer.deliver(&link, c, &snap("w", 0, "running"), 3).unwrap();
    peer.deliver(
        &link,
        c,
        &event(0, json!({"event":"status","state":"running"})),
        4,
    )
    .unwrap();
    s.recover(5).await?;
    let p = s.reserve(SESSION)?.unwrap();
    let id = p.request().attempt.attempt_id.clone();
    unknown(p.send(&link).await?);
    if running {
        peer.deliver(&link, c, &started(1, &id), 5).unwrap();
    }
    s.recover(6).await?;
    let first = if running {
        stop("first")
    } else {
        end("first", &id)
    };
    call(&s, first.clone()).await?;
    let claim = s.reserve(SESSION)?.unwrap();
    let prior = claim.request().attempt.attempt_id.clone();
    unknown(claim.send(&link).await?);
    link.disconnect(c).unwrap();
    let c = open(&link, &peer, "again", vec![worker(u64::from(running))]);
    if late {
        peer.deliver(&link, c, &started(1, &id), 7).unwrap();
    }
    s.recover(8).await?;
    call(&s, first).await?;
    assert!(s.reserve(SESSION)?.is_none());
    assert_eq!(peer.commands().len(), 3);
    let again = if ending {
        end("second", &id)
    } else {
        stop("second")
    };
    assert!(
        s.execute(
            Caller::AgentSession {
                session: "creator".into()
            },
            serde_json::from_value(again.clone())?
        )
        .await
        .is_err()
    );
    call(&s, again.clone()).await?;
    let next = s.reserve(SESSION)?.unwrap();
    assert_ne!(next.request().attempt.attempt_id, prior);
    assert_eq!(next.request().attempt.epoch, 1);
    unknown(next.send(&link).await?);
    s.recover(9).await?;
    call(&s, again).await?;
    assert!(s.reserve(SESSION)?.is_none());
    let commands = peer.commands();
    assert_eq!(commands.len(), 4, "{commands:?}");
    if ending {
        assert_eq!(
            commands[3]["command"],
            if running || late {
                "cancel_turn"
            } else {
                "hibernate_session"
            }
        );
    } else {
        assert_eq!(commands[3]["command"], "cancel_turn");
        assert_eq!(commands[3]["target"], commands[2]["target"]);
        assert_eq!(commands[3]["cmid"], id);
    }
    let resume = json!({"tag":"resume","operation":"resume","session":SESSION});
    assert!(
        s.execute(person(), serde_json::from_value(resume)?)
            .await
            .is_err()
    );
    assert!(s.reserve(SESSION)?.is_none());
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn bh_refuse_protected_create_even_when_installed() -> Result<()> {
    for id in [
        "anthropic",
        "claude-code",
        "claude",
        "claude-deepseek",
        "matrix-pi-anthropic",
    ] {
        let root = tempfile::tempdir()?;
        let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
        Joined::install_events(&db)?;
        let cat = catalog_for(id).await?;
        let digest = cat.pin(id)?.digest().to_owned();
        let s = fixture_service(db.clone(), cat, "fixture".into())
            .with_provider_kinds([(digest, service::join::ProviderKind::Codex)]);
        let create = json!({"tag":"create","provider":id,"session":SESSION,"operation":"one","first":"first"});
        let error = s
            .execute(person(), serde_json::from_value(create)?)
            .await
            .unwrap_err();
        assert_eq!(error.rule, "not accepted: provider not admitted");
        assert!(db.read(ACTOR, None)?.is_none());
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn bh_protected_restored_session_refuses_all_work() -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
    Joined::install_events(&db)?;
    let cat = catalog().await?;
    let s = fixture_service(db.clone(), cat.clone(), "fixture".into());
    call(&s,json!({"tag":"create","provider":"fixture","session":SESSION,"operation":"one","first":"first"})).await?;
    assert!(s.reserve(SESSION)?.is_some());
    let digest = cat.pin("fixture")?.digest().to_owned();
    let restored = fixture_service(db.clone(), cat, "fixture".into())
        .with_provider_kinds([(digest, service::join::ProviderKind::Claude)]);
    assert!(restored.reserve(SESSION)?.is_none());
    assert!(
        restored
            .clone()
            .with_provider_kinds([])
            .reserve(SESSION)?
            .is_none()
    );
    for body in [
        json!({"tag":"create","provider":"fixture","session":"n-b","operation":"another"}),
        json!({"tag":"prompt","operation":"two","session":SESSION,"text":"second"}),
        json!({"tag":"resume","operation":"resume","session":SESSION}),
        json!({"tag":"approve","operation":"approve","session":SESSION,"request":"r","epoch":1,"sequence":1,"option":"yes"}),
    ] {
        let error = restored
            .execute(person(), serde_json::from_value(body.clone())?)
            .await
            .unwrap_err();
        assert_eq!(error.rule, "not accepted: provider not admitted", "{body}");
    }
    assert!(restored.reserve(SESSION)?.is_none());
    Ok(())
}
