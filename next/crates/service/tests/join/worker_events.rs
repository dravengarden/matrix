//! Worker frames through the real reservation, transcript and session Pack.
use super::*;

async fn prompt() -> Result<(Lab, Line, Machine, Connection, String)> {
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
    peer.deliver(&link, c, &event(0, json!({"event":"ready"})), 4)
        .unwrap();
    assert!(lab.service.recover(1).await?.is_empty());
    let next = lab.service.reserve(SESSION)?.unwrap();
    let id = next.request().attempt.attempt_id.clone();
    unknown(next.send(&link).await?);
    Ok((lab, link, peer, c, id))
}

fn through(lab: &Lab) -> Result<u64> {
    lab.db
        .read_with(|tx| Ok(transcript::Stream::new(SESSION, "w")?.position(tx)?.through))
}

fn returned(id: &str) -> Value {
    json!({"event":"undelivered_prompt","command_id":id,"cmid":null,"content":[],"error":"e"})
}

#[tokio::test]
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
    let (lab, link, peer, c, id) = prompt().await?;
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

#[tokio::test]
#[ignore = "staged Pack"]
async fn wakeup_does_not_start_work() -> Result<()> {
    with_end(json!({"event":"schedule_wakeup","delay_seconds":1,"prompt":"p"})).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn rejection_does_not_hide_the_end() -> Result<()> {
    with_end(json!({"event":"command_rejected","command_id":"known","message":"m"})).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn diagnostic_does_not_hide_the_end() -> Result<()> {
    with_end(json!({"event":"error","message":"m"})).await
}

#[tokio::test]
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
        assert!(history(&lab.service).await?["summary"]["issue"].is_null());
        assert_eq!(peer.commands().len(), 2);
    }
    Ok(())
}

#[tokio::test]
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

#[tokio::test]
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
