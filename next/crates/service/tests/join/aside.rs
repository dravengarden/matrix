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
    let s = fixture_service(db.clone(), plugins.clone(), "fixture".into());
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
pub(super) async fn broken(plugins: &Catalog, returned: &str) -> Result<()> {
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
    let good = fixture_service(db.clone(), catalog().await?, "fixture".into());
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
    let s = fixture_service(db.clone(), catalog().await?, "fixture".into());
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
    let restored = fixture_service(db.clone(), catalog().await?, "fixture".into());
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
    let service = fixture_service(db.clone(), catalog().await?, "fixture".into());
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

#[tokio::test]
#[ignore = "staged Pack"]
async fn dismissal_keeps_evidence_and_only_skips_the_reviewed_question() -> Result<()> {
    let (dir, db, plugins, s) = fixture().await?;
    written(&db, &s)?;
    s.step("n-a", 1).await?;
    let id = written(&db, &s)?;
    s.step("n-a", 2).await?;
    receive(&db, 1, &started(0, &id))?;
    s.follow("n-a", "w", 3).await?;
    for n in 1..=2 {
        receive(
            &db,
            n + 1,
            &event(
                n,
                json!({"event":"permission_request","request_id":format!("rq{n}"),"tool_call":{"title":"Continue?"},"options":[{"option_id":"yes"}]}),
            ),
        )?;
    }
    broken(&plugins, "{unexpected:'private-answer'}").await?;
    assert!(s.follow("n-a", "w", 4).await.is_err());
    let held = db
        .items(ACTOR, 0, 16)?
        .into_iter()
        .find(|r| r.blocks)
        .unwrap();
    let review =
        json!({"tag":"dismiss","session":"n-a","operation":"dismiss-one","input_id":held.input_id});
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
    let mut conflict = review.clone();
    conflict["operation"] = json!("one");
    assert!(
        s.execute(
            Caller::Person {
                subject: "reader".into()
            },
            serde_json::from_value(conflict)?
        )
        .await
        .is_err()
    );
    assert_eq!(db.item(ACTOR, &held.input_id)?.unwrap(), held.item);
    let receipt = call(&s, review.clone()).await?;
    drop(s);
    drop(db);
    let db = Journal::open(&dir.path().join("db"), &dir.path().join("witness"))?;
    let s = fixture_service(db.clone(), catalog().await?, "fixture".into());
    assert_eq!(call(&s, review.clone()).await?, receipt);
    let mut changed = review;
    changed["tag"] = json!("reevaluate");
    assert!(
        s.execute(
            Caller::Person {
                subject: "reader".into()
            },
            serde_json::from_value(changed)?
        )
        .await
        .is_err()
    );
    let kept = db
        .items(ACTOR, 0, 16)?
        .into_iter()
        .find(|r| r.input_id == held.input_id)
        .unwrap();
    assert!(!kept.blocks);
    assert_eq!(kept.raw, held.raw);
    assert_eq!(kept.item.input, held.item.input);
    assert_eq!(kept.reason, held.reason);
    assert!(s.reserve("n-a")?.is_none());
    s.follow("n-a", "w", 5).await?;
    let page = history(&s).await?;
    assert!(page["summary"]["issue"].is_null());
    let q = &page["items"][0]["state"]["approval"];
    assert_eq!(q["request"], "rq2");
    assert_eq!(q["sequence"], 1);
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn dismissing_an_end_preserves_the_terminal_evidence() -> Result<()> {
    let (_dir, db, plugins, s) = fixture().await?;
    running(&db, &s).await?;
    broken(&plugins, "{unexpected:'private-answer'}").await?;
    assert!(s.follow("n-a", "w", 4).await.is_err());
    let held = history(&s).await?["summary"]["issue"]["input_id"].clone();
    call(
        &s,
        json!({"tag":"dismiss","session":"n-a","operation":"dismiss-end","input_id":held}),
    )
    .await?;
    let page = history(&s).await?;
    assert!(page["summary"]["issue"].is_null());
    assert_eq!(page["items"][0]["state"]["tag"], "ended");
    assert!(s.reserve("n-a")?.is_none());
    assert!(s.recover(5).await?.is_empty());
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn dismissing_an_idle_exit_never_grants_a_restart() -> Result<()> {
    let (_dir, db, plugins, s) = fixture().await?;
    running(&db, &s).await?;
    s.follow("n-a", "w", 4).await?;
    receive(
        &db,
        3,
        &event(
            2,
            json!({"event":"status","state":"exited","detail":"idle"}),
        ),
    )?;
    broken(&plugins, "{unexpected:'private-answer'}").await?;
    assert!(s.follow("n-a", "w", 5).await.is_err());
    let held = history(&s).await?["summary"]["issue"]["input_id"].clone();
    call(
        &s,
        json!({"tag":"dismiss","session":"n-a","operation":"dismiss-exit","input_id":held}),
    )
    .await?;
    assert!(s.recover(6).await?.is_empty());
    let s = fixture_service(db.clone(), catalog().await?, "fixture".into());
    let next = json!({"tag":"prompt","session":"n-a","operation":"after","text":"after exit"});
    assert!(
        s.execute(
            Caller::AgentSession {
                session: "creator".into()
            },
            serde_json::from_value(next)?
        )
        .await
        .is_err()
    );
    assert!(s.reserve("n-a")?.is_none());
    assert!(db.read_with(|tx| Ok(tx.query_row(
        "SELECT exited AND NOT restart FROM service_runs WHERE session='n-a'",
        [],
        |r| r.get::<_, bool>(0)
    )?))?);
    Ok(())
}

// Use real link commands with a scripted peer. The fixture approves the
// service's selected attempts and the person's worker control in wire order.
struct Wire {
    store: Store,
    link: machine_link::Link<Store>,
    peer: Machine,
    connection: machine_link::Connection,
}
impl Wire {
    fn open() -> Self {
        let store = Store::default();
        let link = store.link();
        let peer = Machine::new(&store, None);
        link.enroll(enrollment()).unwrap();
        link.bind(session("n-a", None)).unwrap();
        let connection = link.connect(peer.clone(), challenge("resume"), 0).unwrap();
        let wire = Self {
            store,
            link,
            peer,
            connection,
        };
        wire.feed(&hello("resume").to_string());
        wire.feed(&inventory(vec![]));
        wire
    }
    fn feed(&self, raw: &str) {
        self.peer
            .deliver(&self.link, self.connection, raw, 1)
            .unwrap();
    }
    fn event(&self, db: &Journal, seq: u64, raw: &str) -> Result<()> {
        self.feed(raw);
        assert_eq!(self.store.positions("n-a").last(), Some(&seq));
        receive(db, seq, raw)
    }
    async fn start(&self, db: &Journal, s: &Joined, epoch: u64, worker_id: &str) -> Result<()> {
        let mut binding = session("n-a", None);
        binding.epoch = epoch;
        self.link.bind(binding.clone()).unwrap();
        let start = fixture_claim(db, s, "n-a")?;
        assert_eq!(start.request().attempt.epoch, epoch);
        if epoch > 1 {
            assert_eq!(start.by(), account_authority::By::Person);
        }
        let id = self.store.approve(start.request().clone());
        assert!(matches!(self.link.start(&id).await, Outcome::Unknown(_)));
        binding.worker = Some(worker_id.into());
        self.link.bind(binding).unwrap();
        let mut snapshot = worker(0);
        let sent = self.peer.commands().last().unwrap()["session"].clone();
        if epoch > 1 {
            assert_eq!(sent["agent_session_id"], "native");
        }
        snapshot["launch"] = sent;
        snapshot["worker_epoch"] = json!(worker_id);
        self.feed(&frame(json!({"type":"snapshot","worker":snapshot})));
        self.feed(
            &event(0, json!({"event":"status","state":"running"}))
                .replace("\"w\"", &format!("\"{worker_id}\"")),
        );
        let result = self.link.lookup(&id.attempt_id).await;
        assert!(matches!(result, Outcome::Written(_)), "{result:?}");
        s.record_result(&start.request().attempt, &result)?;
        s.step("n-a", epoch * 4).await?;
        Ok(())
    }
    async fn prompt(&self, db: &Journal, s: &Joined) -> Result<a::Attempt> {
        let claim = fixture_claim(db, s, "n-a")?;
        let machine_link::Action::Prompt(text) = &claim.request().action else {
            panic!("expected prompt")
        };
        let id = self.store.approve(claim.request().clone());
        assert!(matches!(
            self.link.write(&id, text).await,
            Outcome::Unknown(_)
        ));
        Ok(claim.request().attempt.clone())
    }
    fn end(&self) {
        let stop = self.store.approve(machine_link::Request {
            attempt: a::Attempt {
                session: "n-a".into(),
                epoch: 1,
                attempt_id: "end".into(),
                number: 0,
            },
            action: machine_link::Action::Hibernate,
        });
        assert!(matches!(self.link.hibernate(&stop), Outcome::Unknown(_)));
        assert_eq!(
            self.peer.commands().last().unwrap()["command"],
            "hibernate_session"
        );
        self.feed(&frame(
            json!({"type":"command_ack","command_id":"end","session_id":"n-a","accepted":true}),
        ));
    }
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn exit_then_resume_after_dismissed_end_runs_only_the_later_prompt() -> Result<()> {
    for provider in ["codex", "antigravity"] {
        let dir = tempfile::tempdir()?;
        let db = Journal::create(&dir.path().join("db"), &dir.path().join("stamp"))?;
        Joined::install_events(&db)?;
        let plugins = catalog_for(provider).await?;
        let s = fixture_service(db.clone(), plugins.clone(), "fixture".into());
        s.execute(Caller::AgentSession{session:"creator".into()},serde_json::from_value(json!({"tag":"create","provider":provider,"session":"n-a","operation":"one","first":"hello"}))?).await.unwrap();
        let wire = Wire::open();
        wire.start(&db, &s, 1, "w").await?;
        let first = wire.prompt(&db, &s).await?;
        receive(
            &db,
            1,
            &event(0, json!({"event":"status","state":"running"})),
        )?;
        wire.event(&db, 2, &started(1, &first.attempt_id))?;
        let proof = wire.link.lookup(&first.attempt_id).await;
        assert!(matches!(proof, Outcome::Written(_)));
        s.record_result(&first, &proof)?;
        s.step("n-a", 2).await?;
        s.follow("n-a", "w", 3).await?;
        wire.event(
            &db,
            3,
            &event(
                2,
                json!({"event":"turn_ended","turn_id":first.attempt_id,"stop_reason":"end_turn"}),
            ),
        )?;
        broken(&plugins, "{unexpected:'private-answer'}").await?;
        assert!(s.follow("n-a", "w", 4).await.is_err());
        let held = history(&s).await?["summary"]["issue"]["input_id"].clone();
        call(
            &s,
            json!({"tag":"dismiss","session":"n-a","operation":"dismiss-end","input_id":held}),
        )
        .await?;

        let s = fixture_service(db.clone(), catalog_for(provider).await?, "fixture".into());
        let cursor = || -> Result<Value> {
            let state: Value =
                serde_json::from_str(&db.read(ACTOR, None)?.unwrap().proposal.state)?;
            Ok(state["cursor"].clone())
        };
        s.execute(
            Caller::AgentSession {
                session: "creator".into(),
            },
            serde_json::from_value(
                json!({"tag":"prompt","session":"n-a","operation":"two","text":"later"}),
            )?,
        )
        .await
        .unwrap();
        assert_eq!(cursor()?["current"], "one");
        assert_eq!(cursor()?["queue"], json!(["two"]));
        assert!(s.reserve("n-a")?.is_none());

        wire.end();
        assert_eq!(cursor()?["current"], "one");
        assert!(s.reserve("n-a")?.is_none());
        wire.event(
            &db,
            4,
            &event(
                3,
                json!({"event":"status","state":"exited","detail":"gone"}),
            ),
        )?;
        s.follow("n-a", "w", 6).await?;
        assert!(cursor()?["current"].is_null());
        assert_eq!(cursor()?["stopped"], true);
        assert!(s.reserve("n-a")?.is_none());
        let held = s.clone().with_admission(|_| service::join::StartGate::Held);
        let resume = json!({"tag":"resume","session":"n-a","operation":"resume"});
        assert!(
            held.execute(
                Caller::Person {
                    subject: "reader".into()
                },
                serde_json::from_value(resume.clone())?
            )
            .await
            .is_err()
        );
        assert!(s.reserve("n-a")?.is_none());
        assert_eq!(cursor()?["stopped"], true);
        call(
            &s,
            json!({"tag":"resume","session":"n-a","operation":"resume"}),
        )
        .await?;
        call(&held, resume).await?;
        s.recover(7).await?;
        let state = cursor()?;
        assert_eq!(state["stopped"], false);
        assert_eq!(state["queue"], json!(["two"]));
        wire.start(&db, &s, 2, "replacement").await?;
        let second = wire.prompt(&db, &s).await?;
        assert_ne!(second.attempt_id, first.attempt_id);
        s.recover(9).await?;
        assert!(s.reserve("n-a")?.is_none());
        let commands = wire.peer.commands();
        let prompts: Vec<_> = commands
            .iter()
            .filter(|v| v["command"] == "prompt")
            .map(|v| (&v["content"][0]["text"], &v["expected_worker_epoch"]))
            .collect();
        assert_eq!(
            json!(prompts),
            json!([["hello", "w"], ["later", "replacement"]])
        );
        assert_eq!(db.attempt(&first.attempt_id)?.unwrap().2, Some(proof));
        assert_eq!(history(&s).await?["items"][0]["state"]["tag"], "ended");
    }
    Ok(())
}
