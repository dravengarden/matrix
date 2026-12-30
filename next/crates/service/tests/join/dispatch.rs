use super::*;

async fn wake(s: &Joined) -> Result<Vec<String>> {
    tokio::time::timeout(std::time::Duration::from_secs(2), s.wait_pending()).await?
}
async fn create(s: &Joined, session: &str) -> Result<()> {
    call(s,json!({"tag":"create","provider":"fixture","session":session,"operation":"one","first":"first"})).await?;
    Ok(())
}
fn written() -> Outcome {
    Outcome::Written(a::Written {
        tag: a::WrittenTag::Written,
    })
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn oldest_first_without_claiming() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("journal");
    let witness = root.path().join("generation");
    let db = Journal::create(&path, &witness)?;
    Joined::install_events(&db)?;
    let cat = catalog().await?;
    let s = fixture_service(db.clone(), cat.clone(), "fixture".into());
    create(&s, "n-b").await?;
    create(&s, "n-a").await?;
    call(
        &s,
        json!({"tag":"prompt","session":"n-b","operation":"two","text":"later"}),
    )
    .await?;
    assert_eq!(wake(&s).await?, ["n-b", "n-a"]);
    assert!(db.unresolved(0, 1)?.is_empty());
    drop(s);
    drop(db);
    let db = Journal::open(&path, &witness)?;
    let s = fixture_service(db.clone(), cat, "fixture".into());
    assert_eq!(wake(&s).await?, ["n-b", "n-a"]);
    let c = fixture_claim(&db, &s, "n-b")?;
    assert_eq!(s.pending_sessions()?, ["n-a"]);
    let attempt = &c.request().attempt;
    s.record_result(attempt, &written())?;
    s.record_result(attempt, &written())?;
    let inputs = db.items("session:n-b", 0, 32)?;
    assert_eq!(inputs.iter().filter(|r|matches!(&r.item.input,a::Input::EffectResult(x) if x.attempt_id==attempt.attempt_id)).count(),1);
    s.step("n-b", 1).await?;
    assert_eq!(wake(&s).await?, ["n-a", "n-b"]);
    assert!(db.unresolved(0, 1)?.is_empty());
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn start_is_not_prompt_evidence() -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("journal"), &root.path().join("stamp"))?;
    Joined::install_events(&db)?;
    let s = fixture_service(db.clone(), catalog().await?, "fixture".into());
    create(&s, "n-a").await?;
    let c = fixture_claim(&db, &s, "n-a")?;
    let attempt = &c.request().attempt;
    s.record_result(attempt, &written())?;
    s.step("n-a", 1).await?;
    let raw = started(0, &attempt.attempt_id);
    Joined::receive(
        &db,
        &machine_link::Source {
            session: "n-a",
            epoch: "w",
            position: 1,
            raw: &raw,
            event: None,
        },
    )?;
    assert!(s.follow("n-a", "w", 2).await.is_err());
    let position = db.read_with(|tx| Ok(transcript::Stream::new("n-a", "w")?.position(tx)?))?;
    assert_eq!(position.through, 0);
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn restored_directory_waits_for_person() -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path().join("journal");
    let copy = root.path().join("copy");
    let outside = root.path().join("witness");
    fs::create_dir(&outside)?;
    let stamp = outside.join("generation");
    let db = Journal::create(&dir, &stamp)?;
    Joined::install_events(&db)?;
    let cat = catalog().await?;
    let s = fixture_service(db.clone(), cat.clone(), "fixture".into());
    create(&s, "n-a").await?;
    drop(s);
    drop(db);
    fs::create_dir(&copy)?;
    for f in fs::read_dir(&dir)? {
        let f = f?;
        fs::copy(f.path(), copy.join(f.file_name()))?;
    }
    let db = Journal::open(&dir, &stamp)?;
    let s = fixture_service(db.clone(), cat.clone(), "fixture".into());
    let c = fixture_claim(&db, &s, "n-a")?;
    let number = c.request().attempt.number;
    drop(c);
    drop(s);
    drop(db);
    fs::rename(&dir, root.path().join("later"))?;
    fs::rename(copy, &dir)?;
    let db = Journal::open(&dir, &stamp)?;
    assert!(db.needs_review());
    let s = fixture_service(db.clone(), cat, "fixture".into());
    assert!(s.pending_sessions().is_err());
    assert!(
        s.release_after_review(
            &Caller::AgentSession {
                session: "agent".into()
            },
            number
        )
        .is_err()
    );
    assert!(db.needs_review());
    s.release_after_review(
        &Caller::Person {
            subject: "reviewer".into(),
        },
        number,
    )?;
    assert!(!db.needs_review());
    assert!(s.pending_sessions()?.is_empty());
    assert!(s.reserve("n-a")?.is_none());
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn one_wake_drains_more_than_one_page() -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = Journal::create(
        &root.path().join("journal"),
        &root.path().join("generation"),
    )?;
    Joined::install_events(&db)?;
    let s = fixture_service(db.clone(), catalog().await?, "fixture".into());
    create(&s, "n-a").await?;
    create(&s, "n-b").await?;
    let stream = transcript::Stream::new("n-a", "w")?;
    // A whole burst can be present before a single recovery notification.
    db.write_with(|tx| {
        stream.receive(tx, event(0, json!({"event":"future_event","extra":true})))?;
        stream.receive(tx, event(1, json!({"event":"config_options","options":[]})))?;
        for n in 2..131 {
            stream.receive(
                tx,
                event(
                    n,
                    json!({"event":"update","update":{"sessionUpdate":"progress","progress":n}}),
                ),
            )?;
        }
        Ok(())
    })?;
    s.follow("n-a", "w", 1).await?;
    let pos = db.read_with(|tx| Ok(stream.position(tx)?))?;
    let first = db.read_with(|tx| Ok(stream.page(tx, 0, 1)?))?;
    assert!(first.events[0].is_opaque());
    assert!(first.events[0].session_sequence().is_none());
    assert_eq!(pos.received, 131);
    assert_eq!(pos.through, pos.received);
    assert_eq!(s.pending_sessions()?, ["n-a", "n-b"]);
    assert!(db.unresolved(0, 1)?.is_empty());
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn reopen_drains_every_page_without_a_link() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("db");
    let stamp = root.path().join("generation");
    let db = Journal::create(&path, &stamp)?;
    Joined::install_events(&db)?;
    let cat = catalog().await?;
    let s = fixture_service(db.clone(), cat.clone(), "fixture".into());
    create(&s, "n-a").await?;
    create(&s, "n-b").await?;
    let sources: Vec<_> = (0..35)
        .map(|n| {
            (
                if n % 2 == 0 { "n-a" } else { "n-b" },
                format!("worker-{n}"),
            )
        })
        .collect();
    db.write_with(|tx|{
        for (session,worker) in &sources {
            let stream=transcript::Stream::new(session,worker)?;
            for n in 1..=2 {
                let raw=frame(json!({"type":"worker_event","session_id":session,"worker_epoch":worker,"runtime_seq":n,"event":{"event":"update","update":{"sessionUpdate":"progress","progress":n}}}));
                stream.receive(tx,raw)?;
            }
        }
        Ok(())
    })?;
    drop(s);
    drop(db);
    let db = Journal::open(&path, &stamp)?;
    let reopened = fixture_service(db.clone(), cat, "fixture".into());
    assert!(reopened.recover(5).await?.is_empty());
    db.read_with(|tx| {
        for (session, worker) in &sources {
            let position = transcript::Stream::new(session, worker)?.position(tx)?;
            assert_eq!(position.through, 2, "undrained stream {worker}");
        }
        assert!(transcript::streams(tx, transcript::Streams::Pending, 0, 1)?.is_empty());
        Ok(())
    })?;
    assert!(reopened.recover(6).await?.is_empty());
    assert!(db.unresolved(0, 1)?.is_empty());
    Ok(())
}

#[tokio::test]
#[ignore = "needs the staged session pack"]
async fn open_page_cannot_cross_signin_or_review() -> Result<()> {
    use tower::ServiceExt;
    let root = tempfile::tempdir()?;
    let dir = root.path().join("journal");
    let copy = root.path().join("copy");
    let stamp = root.path().join("generation");
    let db = Journal::create(&dir, &stamp)?;
    Joined::install_events(&db)?;
    let cat = catalog_for("codex").await?;
    let s = fixture_service(db.clone(), cat.clone(), "fixture".into());
    call(&s,json!({"tag":"create","provider":"codex","session":"n-a","operation":"one","first":"first"})).await?;
    let app = |s: &Joined| {
        router(s.clone()).layer(axum::Extension(Caller::Person {
            subject: "reader".into(),
        }))
    };
    let ask = |cookie: &str, mark: Option<&str>| {
        let mut http = axum::http::Request::post(if mark.is_some() {
            "/v1/commands/retry"
        } else {
            service::PATH
        })
        .header("content-type", "application/json")
        .header("cookie", format!("__Host-session={cookie}"));
        let body = if let Some(mark) = mark {
            http = http.header("matrix-prompt-fence", mark);
            json!({"tag":"prompt","session":"n-a","operation":"two","text":"second"})
        } else {
            json!({"tag":"history","session":"n-a"})
        };
        http.body(axum::body::Body::from(body.to_string()))
    };
    let response = app(&s).oneshot(ask("first", None)?).await?;
    let mark = response.headers()["matrix-prompt-fence"].to_str()?;
    assert_eq!(
        app(&s).oneshot(ask("second", Some(mark))?).await?.status(),
        412
    );
    drop(s);
    drop(db);
    fs::create_dir(&copy)?;
    for f in fs::read_dir(&dir)? {
        let f = f?;
        fs::copy(f.path(), copy.join(f.file_name()))?;
    }
    let db = Journal::open(&dir, &stamp)?;
    let s = fixture_service(db.clone(), cat.clone(), "fixture".into());
    // Ordinary restart, including a late copy, accepts exactly one input.
    for _ in 0..2 {
        assert_eq!(
            app(&s).oneshot(ask("first", Some(mark))?).await?.status(),
            200
        );
    }
    assert_eq!(db.read_with(|tx|Ok(tx.query_row("SELECT count(*) FROM deliveries WHERE recipient='session:n-a' AND input_id='command:two'",[],|r|r.get::<_,u64>(0))?))?,1);
    drop(s);
    drop(db);
    fs::rename(&dir, root.path().join("later"))?;
    fs::rename(copy, &dir)?;
    let db = Journal::open(&dir, &stamp)?;
    assert!(db.needs_review());
    let s = fixture_service(db.clone(), cat, "fixture".into());
    assert_eq!(
        app(&s).oneshot(ask("first", Some(mark))?).await?.status(),
        412
    );
    s.release_after_review(
        &Caller::Person {
            subject: "reviewer".into(),
        },
        10,
    )?;
    assert_eq!(
        app(&s).oneshot(ask("first", Some(mark))?).await?.status(),
        412
    );
    Ok(())
}
