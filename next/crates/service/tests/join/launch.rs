use super::*;
async fn codex_line() -> Result<(Lab, Line, Machine, Connection, String)> {
    let (lab, link, peer, _, id) = prompt().await?;
    drop(link);
    let mut adapter = account::adapter(lab.db.clone(), lab.service.clone(), lab.store.clone());
    let old = adapter.view(SESSION).unwrap().unwrap();
    let mut v = old.clone();
    v.binding.launch.provider = "codex".into();
    adapter.bind(&v, Some(&old), None).unwrap();
    let link = Link::new("node".into(), adapter, lab.store.clone());
    let c = open(&link, &peer, "again", {
        let mut w = worker(0);
        w["launch"]["provider"] = json!("codex");
        vec![w]
    });
    Ok((lab, link, peer, c, id))
}
fn failed(n: u64, id: &str) -> String {
    event(
        n,
        json!({"event":"turn_ended","turn_id":id,"stop_reason":"error: Internal error: {\"codexErrorInfo\":\"usageLimitExceeded\"}"}),
    )
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn foreign_turn_failure_holds_the_account() -> Result<()> {
    for kind in ["foreign", "two-ids", "returned"] {
        let (lab, link, peer, c, id) = codex_line().await?;
        let mut n = 1;
        let turn = if kind == "returned" { id.as_str() } else { "x" };
        if kind == "returned" {
            peer.deliver(&link, c, &event(n, returned(&id)), 4).unwrap();
            n += 1;
        }
        let cmd = if kind == "two-ids" { id.as_str() } else { turn };
        let r = peer.deliver(
            &link,
            c,
            &event(
                n,
                json!({"event":"turn_started","turn_id":turn,"command_id":cmd}),
            ),
            5,
        );
        let e = peer.deliver(&link, c, &failed(n + 1, turn), 6);
        r.unwrap();
        e.unwrap();
        assert_eq!(lab.state().holds.len(), 1, "{kind}");
    }
    Ok(())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn foreign_turn_question_then_exit() -> Result<()> {
    for q in [false, true] {
        let (lab, link, peer, c, _) = prompt().await?;
        let mut n = 1;
        let mut put = |b: Value| {
            peer.deliver(&link, c, &event(n, b), 5).unwrap();
            n += 1;
        };
        put(json!({"event":"turn_started","turn_id":"x","command_id":"x"}));
        if q {
            put(
                json!({"event":"permission_request","request_id":"r","tool_call":{"title":"t"},"options":[{"optionId":"y"}]}),
            );
        }
        put(json!({"event":"turn_ended","turn_id":"x","stop_reason":"EndTurn"}));
        put(json!({"event":"status","state":"exited"}));
        lab.service.recover(6).await?;
        assert_eq!(through(&lab)?, if q { 5 } else { 4 });
        for i in 0..if q { 3 } else { 2 } {
            let h = history(&lab.service).await?;
            let issue = h["summary"]["issue"]["input_id"].as_str().unwrap();
            call(&lab.service,json!({"tag":"dismiss","session":SESSION,"operation":format!("rev{i}"),"input_id":issue})).await?;
            lab.service.recover(9).await?;
        }
        assert!(history(&lab.service).await?["summary"]["issue"].is_null());
        call(
            &lab.service,
            json!({"tag":"resume","operation":"res","session":SESSION}),
        )
        .await?;
        assert_eq!(peer.commands().len(), 2);
    }
    Ok(())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn faulted_worker_refusal() -> Result<()> {
    let (lab, link, peer, c, id) = codex_line().await?;
    let codex = |s: String| s.replace("\"provider\":\"fixture\"", "\"provider\":\"codex\"");
    peer.deliver(&link, c, &started(1, &id), 5).unwrap();
    let bad = codex(snap("w", 1, "running")).replace("\"cwd\":\"/\"", "\"cwd\":\"/other\"");
    peer.deliver(&link, c, &bad, 6).unwrap();
    let fault = lab.db.read_with(|tx| {
        let raw: Vec<u8> = tx.query_row(
            "SELECT body FROM link_views WHERE session=?",
            [SESSION],
            |r| r.get(0),
        )?;
        Ok(serde_json::from_slice::<machine_link::View>(&raw)?.worker_fault)
    })?;
    assert!(fault);
    peer.deliver(&link, c, &failed(2, &id), 7).unwrap();
    assert_eq!(lab.state().holds.len(), 1);
    Ok(())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn new_launch_after_refused_start() -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
    Joined::install_events(&db)?;
    let cat = catalog_for("codex").await?;
    let service = fixture_service(db.clone(), cat.clone(), "fixture".into())
        .with_login_generation(|| Some(1));
    let lab = Lab {
        root,
        db,
        cat,
        service,
        store: Store::default(),
    };
    let link = lab.line();
    link.enroll(enrollment()).unwrap();
    link.bind(named(&lab.store)).unwrap();
    let peer = lab.peer();
    let c = open(&link, &peer, "one", vec![]);
    call(&lab.service,json!({"tag":"create","provider":"codex","session":SESSION,"operation":"one","first":"first"})).await?;
    let s = lab.service.reserve(SESSION)?.unwrap();
    let id = s.request().attempt.attempt_id.clone();
    peer.refuse_start(MISSING, true);
    unknown(s.send(&link).await?);
    let frames = peer.replies();
    assert_eq!(frames.len(), 2);
    peer.deliver(&link, c, &frames[0], 3).unwrap();
    unknown(lab.receipt(&id).unwrap());
    assert!(
        history(&lab.service).await?["summary"]["issue"]["reason"]
            .as_str()
            .unwrap_or_default()
            .contains(MISSING)
    );
    peer.deliver(&link, c, &frames[1], 4).unwrap();
    assert!(matches!(lab.receipt(&id), Some(Outcome::NotWritten(_))));
    lab.service.recover(4).await?;
    assert_eq!(
        history(&lab.service).await?["summary"]["start"]["reason"],
        MISSING
    );
    assert!(lab.service.reserve(SESSION)?.is_none());
    call(
        &lab.service,
        json!({"tag":"resume","operation":"res","session":SESSION}),
    )
    .await?;
    let mut same = named(&lab.store);
    same.epoch = 2;
    let mut fresh = same.clone();
    fresh.launch.provider_version = "2".into();
    fresh.launch.generation = "build2".into();
    link.bind(fresh).unwrap();
    assert_eq!(link.bind(same), Err(Error::Conflict));
    Ok(())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn altered_launch_provider_holds_without_claiming() -> Result<()> {
    for provider in ["claude-code", "other"] {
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
        let mut route = session(SESSION, None);
        route.launch.provider = provider.into();
        let link = if provider == "claude-code" {
            assert_eq!(link.bind(route.clone()), Err(Error::Untrusted));
            // Declare the fixture with the authority, then simulate a
            // mismatched restored launch to exercise the separate write gate.
            link.bind(session(SESSION, None)).unwrap();
            drop(link);
            let mut adapter =
                account::adapter(lab.db.clone(), lab.service.clone(), lab.store.clone());
            let old = adapter.view(SESSION).unwrap().unwrap();
            let mut restored = old.clone();
            restored.binding = route;
            adapter.bind(&restored, Some(&old), None).unwrap();
            Link::new("node".into(), adapter, lab.store.clone())
        } else {
            link.bind(route).unwrap();
            link
        };
        let peer = lab.peer();
        let _c = open(&link, &peer, "one", vec![]);
        call(&lab.service,json!({"tag":"create","provider":"fixture","session":SESSION,"operation":"one","first":"first"})).await?;
        let start = lab.service.reserve(SESSION)?.unwrap();
        let id = start.request().attempt.attempt_id.clone();
        let outcome = start.send(&link).await?;
        assert!(peer.commands().is_empty(), "{provider}");
        assert!(lab.db.attempt(&id)?.is_none());
        assert!(matches!(outcome, Outcome::NotWritten(_)));
        let h = history(&lab.service).await?;
        assert_eq!(h["summary"]["issue"]["state"], "held");
        assert!(
            h["summary"]["issue"]["reason"]
                .as_str()
                .unwrap()
                .contains("provider")
        );
    }
    Ok(())
}

#[test]
#[ignore = "staged Pack"]
fn journal_refuses_altered_provider_before_claim() {
    for provider in ["claude-code", "other"] {
        let (lab, _link) = setup(false);
        lab.effect("start", Action::Start);
        let mut adapter = account::adapter(lab.db.clone(), lab.service.clone(), lab.store.clone());
        let old = adapter.view(SESSION).unwrap().unwrap();
        let mut v = old.clone();
        v.binding.launch.provider = provider.into();
        adapter.bind(&v, Some(&old), None).unwrap();
        let candidate = lab.service.reserve(SESSION).unwrap().unwrap();
        assert!(
            matches!(
                adapter.claim(candidate.request(), &v),
                Err(Error::Untrusted)
            ),
            "{provider}"
        );
        assert!(lab.db.attempt("start").unwrap().is_none());
    }
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn startup_exit_waits_for_ensure_reply_and_person() -> Result<()> {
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
    link.enroll(enrollment()).unwrap();
    link.bind(session(SESSION, None)).unwrap();
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "start", vec![]);
    call(&s,json!({"tag":"create","provider":"fixture","session":SESSION,"operation":"one","first":"first"})).await?;
    let start = s.reserve(SESSION)?.unwrap();
    let id = start.request().attempt.attempt_id.clone();
    unknown(start.send(&link).await?);
    peer.deliver(&link, c, &snap("w", 1, "starting"), 3)
        .unwrap();
    peer.deliver(
        &link,
        c,
        &event(0, json!({"event":"status","state":"exited"})),
        4,
    )
    .unwrap();
    s.recover(5).await?;
    let resume = json!({"tag":"resume","session":SESSION,"operation":"res"});
    use service::http::Backend;
    assert!(
        s.execute(
            Caller::Person {
                subject: "reader".into()
            },
            serde_json::from_value(resume.clone())?
        )
        .await
        .is_err()
    );
    let reason = "worker exited before readiness";
    peer.deliver(
        &link,
        c,
        &ack("ensure:n-a", false).replace("provider package missing", reason),
        6,
    )
    .unwrap();
    assert!(
        history(&s).await?["summary"]["issue"]["reason"]
            .as_str()
            .unwrap_or_default()
            .contains(reason)
    );
    assert_eq!(peer.commands().len(), 1);
    call(&s, resume).await?;
    link.bind(next_epoch()).unwrap();
    assert_eq!(s.reserve(SESSION)?.unwrap().request().attempt.epoch, 2);
    assert!(matches!(
        db.attempt(&id)?.unwrap().2,
        Some(Outcome::Unknown(_))
    ));
    Ok(())
}
