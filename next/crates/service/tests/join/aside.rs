use super::*;
use service::http::Backend;
const ACTOR: &str = "session:n-a";
async fn fixture() -> Result<(tempfile::TempDir, Journal, Arc<Catalog>, Joined)> {
    let dir = tempfile::tempdir()?;
    let (db, plugins, s) = fixture_at(dir.path()).await?;
    Ok((dir, db, plugins, s))
}
async fn fixture_at(path: &Path) -> Result<(Journal, Arc<Catalog>, Joined)> {
    let db = Journal::create(&path.join("db"), &path.join("witness"))?;
    Joined::install_events(&db)?;
    let plugins = catalog().await?;
    let s = Joined::new(db.clone(), plugins.clone(), "fixture".into());
    let request = json!({"tag":"create","session":"n-a","operation":"one","provider":"fixture","first":"hello"});
    s.execute(
        Caller::AgentSession {
            session: "creator".into(),
        },
        serde_json::from_value(request)?,
    )
    .await
    .unwrap();
    Ok((db, plugins, s))
}
fn written(db: &Journal, s: &Joined) -> Result<String> {
    let c = fixture_claim(db, s, "n-a")?;
    let attempt = &c.request().attempt;
    s.record_result(
        attempt,
        &Outcome::Written(a::Written {
            tag: a::WrittenTag::Written,
        }),
    )?;
    Ok(attempt.attempt_id.clone())
}
fn receive(db: &Journal, position: u64, raw: &str) -> Result<()> {
    Joined::receive(
        db,
        &machine_link::Source {
            session: "n-a",
            epoch: "w",
            position,
            raw,
            event: None,
        },
    )
}
async fn running(db: &Journal, s: &Joined) -> Result<()> {
    written(db, s)?;
    s.step("n-a", 1).await?;
    let id = written(db, s)?;
    s.step("n-a", 2).await?;
    receive(db, 1, &started(0, &id))?;
    s.follow("n-a", "w", 3).await?;
    receive(
        db,
        2,
        &event(
            1,
            json!({"event":"turn_ended","turn_id":id,"stop_reason":"end_turn"}),
        ),
    )
}
fn remove(plugins: &Catalog) -> Result<()> {
    let hash = plugins.pin("session")?.digest().to_owned();
    plugins.remove("session", &hash)
}
async fn broken(plugins: &Catalog, returned: &str) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    fs::write(tmp.path().join("manifest.json"),json!({"id":"session","version":"broken","actors":["session"],"requested_rights":[],"settings_schema":"{}","contract_version":"1"}).to_string())?;
    let answer = r#"{"state":"ok","log":[],"messages":[],"timers":[],"effects":[]}"#;
    fs::write(
        tmp.path().join("index.js"),
        format!(
            "export function turn(input){{return input.input_id==='create'?{answer}:{returned}}}"
        ),
    )?;
    let plugin = Directory::read(tmp.path())?;
    let hash = plugin.digest().to_owned();
    let prior = plugins.pin("session")?.digest().to_owned();
    plugins
        .install(
            plugin,
            &hash,
            Some(&prior),
            Runtime::pinned().await?,
            Limits::default(),
            &[Sample {
                input: include_str!("replay.jsonl")
                    .lines()
                    .next()
                    .unwrap()
                    .as_bytes()
                    .to_vec(),
                answer: answer.as_bytes().to_vec(),
            }],
        )
        .await?;
    Ok(())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn removal_retries_then_holds_result() -> Result<()> {
    let (_dir, db, plugins, s) = fixture().await?;
    written(&db, &s)?;
    let input = db.next(ACTOR, 1)?.unwrap();
    remove(&plugins)?;
    for n in 1..=3 {
        assert!(s.step("n-a", 1).await.is_err());
        let row = db
            .items(ACTOR, 0, 16)?
            .into_iter()
            .find(|r| r.input_id == input.0)
            .unwrap();
        assert_eq!(row.tries, n);
        assert_eq!(row.item.input, input.1);
        assert_eq!(row.blocks, n == 3);
        let page = history(&s).await?;
        assert_eq!(
            page["summary"]["issue"]["state"],
            if n == 3 { "held" } else { "waiting" }
        );
        assert_eq!(db.next(ACTOR, 1)?.is_none(), n == 3);
    }
    let good = Joined::new(db.clone(), catalog().await?, "fixture".into());
    assert!(good.reserve("n-a")?.is_none());
    let retry = json!({"tag":"reevaluate","session":"n-a","operation":"review","input_id":input.0});
    call(&good, retry).await?;
    assert!(db.next(ACTOR, 1)?.is_none());
    assert!(history(&good).await?["summary"]["issue"].is_null());
    Ok(())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn rejected_end_survives_and_requires_person() -> Result<()> {
    let (dir, db, plugins, s) = fixture().await?;
    running(&db, &s).await?;
    broken(&plugins, "{unexpected:'private-answer'}").await?;
    assert!(s.follow("n-a", "w", 4).await.is_err());
    let rows = db.items(ACTOR, 0, 16)?;
    let held = rows.iter().find(|r| r.blocks).unwrap();
    assert_eq!(
        held.raw.as_deref(),
        Some(br#"{"unexpected":"private-answer"}"#.as_slice())
    );
    assert!(db.next(ACTOR, 4)?.is_none());
    let h = history(&s).await?;
    assert_eq!(h["summary"]["issue"]["state"], "held");
    assert_eq!(h["items"][0]["state"]["tag"], "held");
    let review =
        json!({"tag":"reevaluate","session":"n-a","operation":"retry","input_id":held.input_id});
    drop(s);
    drop(db);
    let db = Journal::open(&dir.path().join("db"), &dir.path().join("witness"))?;
    let s = Joined::new(db.clone(), catalog().await?, "fixture".into());
    let blocked = json!({"tag":"prompt","session":"n-a","operation":"later","text":"another"});
    assert!(
        s.execute(
            Caller::AgentSession {
                session: "creator".into()
            },
            serde_json::from_value(blocked)?
        )
        .await
        .is_err()
    );
    assert!(
        s.execute(
            Caller::AgentSession {
                session: "creator".into()
            },
            serde_json::from_value(review.clone())?
        )
        .await
        .is_err()
    );
    assert!(s.reserve("n-a")?.is_none());
    call(&s, review.clone()).await?;
    call(&s, review).await?;
    assert_eq!(history(&s).await?["items"][0]["state"]["tag"], "ended");
    assert!(s.reserve("n-a")?.is_none());
    assert_eq!(db.read(ACTOR, None)?.unwrap().input_id, held.input_id);
    Ok(())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn diagnostic_private_and_bounded() -> Result<()> {
    let (_dir, db, _plugins, s) = fixture().await?;
    written(&db, &s)?;
    let (id, _) = db.next(ACTOR, 1)?.unwrap();
    assert!(
        db.set_aside(ACTOR, &id, 0, ledger::Cause::Failed, "stale", None)
            .is_err()
    );
    assert_eq!(db.next(ACTOR, 1)?.unwrap().0, id);
    db.set_aside(
        ACTOR,
        &id,
        1,
        ledger::Cause::Failed,
        &"secret".repeat(500),
        Some(b"private bytes"),
    )?;
    let request = json!({"tag":"history","session":"n-a"});
    let agent = s
        .execute(
            Caller::AgentSession {
                session: "creator".into(),
            },
            serde_json::from_value(request)?,
        )
        .await
        .unwrap();
    assert!(!serde_json::to_string(&agent)?.contains("secret"));
    let h = history(&s).await?;
    let reason = h["summary"]["issue"]["reason"].as_str().unwrap();
    assert!(reason.starts_with("secret") && reason.chars().count() <= 512);
    assert!(!h.to_string().contains("private bytes"));
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn open_input_found_without_link() -> Result<()> {
    let (dir, db, plugins, s) = fixture().await?;
    running(&db, &s).await?;
    remove(&plugins)?;
    assert!(s.follow("n-a", "w", 4).await.is_err());
    let prior = db.next(ACTOR, 4)?.unwrap();
    assert!(matches!(prior.1, a::Input::WorkerEvent(_)));
    drop(s);
    drop(db);
    let db = Journal::open(&dir.path().join("db"), &dir.path().join("witness"))?;
    let restored = Joined::new(db.clone(), catalog().await?, "fixture".into());
    assert!(restored.recover(5).await?.is_empty());
    assert_eq!(db.read(ACTOR, None)?.unwrap().input_id, prior.0);
    assert!(restored.recover(6).await?.is_empty());
    assert_eq!(
        history(&restored).await?["items"][0]["state"]["tag"],
        "ended"
    );
    assert!(restored.reserve("n-a")?.is_none());
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn rejected_valid_proposal_does_not_loop() -> Result<()> {
    let (_dir, db, plugins, s) = fixture().await?;
    written(&db, &s)?;
    broken(&plugins,r#"{answer:{tag:"not_accepted",reason:"declined"},state:"bad",log:[],messages:[],timers:[],effects:[]}"#).await?;
    assert!(s.step("n-a", 1).await.is_err());
    assert!(db.next(ACTOR, 1)?.is_none());
    let row = db
        .items(ACTOR, 0, 16)?
        .into_iter()
        .find(|r| r.blocks)
        .unwrap();
    assert!(row.reason.unwrap().contains("declined"));
    let raw: Value = serde_json::from_slice(&row.raw.unwrap())?;
    assert_eq!(raw["answer"]["reason"], "declined");
    Ok(())
}

#[tokio::test]
#[ignore = "killed by test-kills.py"]
async fn recovery_interrupt() -> Result<()> {
    let path = std::path::PathBuf::from(std::env::var_os("JOIN_TEST_ROOT").unwrap());
    let (db, plugins, s) = fixture_at(&path).await?;
    running(&db, &s).await?;
    broken(&plugins, "{unexpected:'private-answer'}").await?;
    let _ = s.follow("n-a", "w", 4).await;
    anyhow::bail!("did not reach the cut")
}

#[tokio::test]
#[ignore = "reopens the journal from test-kills.py"]
async fn recovery_check() -> Result<()> {
    let path = std::path::PathBuf::from(std::env::var_os("JOIN_TEST_ROOT").unwrap());
    let db = Journal::open(&path.join("db"), &path.join("witness"))?;
    let service = Joined::new(db.clone(), catalog().await?, "fixture".into());
    let row = db
        .items(ACTOR, 0, 16)?
        .into_iter()
        .find(|r| r.input_id == "event:1")
        .unwrap();
    assert!(matches!(row.item.input, a::Input::WorkerEvent(_)));
    if path.ends_with("before") {
        assert!(!row.blocks && row.reason.is_none() && row.raw.is_none());
        assert_eq!(db.next(ACTOR, 4)?.unwrap().0, row.input_id);
        assert!(service.recover(5).await?.is_empty());
        assert_eq!(
            history(&service).await?["items"][0]["state"]["tag"],
            "ended"
        );
    } else {
        assert!(row.blocks && row.reason.is_some());
        assert_eq!(
            row.raw.as_deref(),
            Some(br#"{"unexpected":"private-answer"}"#.as_slice())
        );
        assert!(db.next(ACTOR, 4)?.is_none());
        assert_eq!(service.recover(5).await?, ["n-a"]);
        assert_eq!(history(&service).await?["items"][0]["state"]["tag"], "held");
    }
    assert!(service.reserve("n-a")?.is_none());
    Ok(())
}
