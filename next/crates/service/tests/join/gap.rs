//! What a person or the service does between the claim of a prompt and its
//! first byte, with the real requests, the real Pack and a scripted Machine.
use super::*;
use a::Attempt;
use account_authority::{Login, Step};
use machine_link::{Connection, Ledger as _};

type Line = machine_link::Link<account::Adapter>;
type Accounts = Arc<
    account_authority::Authority<
        <account::Adapter as machine_link::Ledger>::Accounts,
        <account::Adapter as machine_link::Ledger>::Time,
    >,
>;

struct Rig {
    _root: tempfile::TempDir,
    db: Journal,
    service: Joined,
    accounts: Accounts,
    link: Line,
    peer: Machine,
    conn: Connection,
    frames: std::cell::Cell<u64>,
    /// The worker reports its state before the prompt leaves.
    reports: bool,
}

fn order(tag: &str, more: Value) -> Value {
    let mut body = json!({"tag":tag,"session":"n-a","operation":tag});
    body.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    body
}

impl Rig {
    /// A new session whose first prompt waits behind its ready worker.
    async fn new(reports: bool) -> Result<Self> {
        let root = tempfile::tempdir()?;
        let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
        Joined::install_events(&db)?;
        let service = fixture_service(db.clone(), catalog().await?, "fixture".into());
        call(&service, order("create", json!({"provider":"fixture"}))).await?;
        call(&service, order("prompt", json!({"text":"hello"}))).await?;
        let store = Store::default();
        let adapter = account::adapter(db.clone(), service.clone(), store.clone());
        let accounts = adapter.authority();
        let link = Line::new("node".into(), adapter, store.clone());
        let peer = Machine::new(&store, None);
        link.enroll(enrollment()).unwrap();
        link.bind(session("n-a", None)).unwrap();
        let conn = link.connect(peer.clone(), challenge("first"), 0).unwrap();
        link.receive(conn, &hello("first").to_string(), 1).unwrap();
        link.receive(conn, &inventory(vec![]), 1).unwrap();
        let start = service.reserve("n-a")?.unwrap();
        let first = start.request().attempt.clone();
        start.send(&link).await?;
        link.bind(session("n-a", Some("w"))).unwrap();
        let ready = frame(json!({"type":"snapshot","worker":worker(0)}));
        link.receive(conn, &ready, 1).unwrap();
        let rig = Self {
            _root: root,
            db,
            service,
            accounts,
            link,
            peer,
            conn,
            frames: 0.into(),
            reports,
        };
        rig.link
            .receive(
                conn,
                &event(0, json!({"event":"status","state":"running"})),
                1,
            )
            .unwrap();
        rig.service.record_result(
            &first,
            &Outcome::Written(a::Written {
                tag: a::WrittenTag::Written,
            }),
        )?;
        rig.service.step("n-a", 1).await?;
        rig.service.step("n-a", 1).await?;
        Ok(rig)
    }
    /// A frame that only reports the state of the worker.
    fn report(&self) {
        self.tell(json!({"event":"context_usage","used":1,"size":9}));
    }
    fn tell(&self, body: Value) {
        let n = self.frames.get() + 1;
        self.frames.set(n);
        self.link.receive(self.conn, &event(n, body), 2).unwrap();
    }
    /// Claims the prompt and stops before its first byte. Then `act` runs, the
    /// worker may report its state and the socket takes the prompt.
    async fn gap(&self, act: impl AsyncFnOnce(&Self, &Attempt) -> Result<()>) -> Result<Outcome> {
        let prompt = self.service.reserve("n-a")?.unwrap();
        let attempt = prompt.request().attempt.clone();
        self.peer.stall_after(self.peer.bytes());
        let mut sending = Box::pin(prompt.send(&self.link));
        std::future::poll_fn(|cx| {
            assert!(sending.as_mut().poll(cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        act(self, &attempt).await?;
        if self.reports {
            self.report();
        }
        self.peer.resume();
        sending.await
    }
    fn prompts(&self) -> usize {
        let commands = self.peer.commands();
        commands.iter().filter(|c| c["command"] == "prompt").count()
    }
    /// The state of the session says that a Stop waits for this prompt.
    fn stopped(&self, attempt: &Attempt) -> Result<()> {
        let mut db = self.db.clone();
        let last = db.read("session:n-a", None)?.unwrap();
        let mut state: Value = serde_json::from_str(&last.proposal.state)?;
        assert_eq!(state["cursor"]["attempt_id"], attempt.attempt_id);
        state["cursor"]["stop_id"] = json!("halt");
        let input = "command:halt";
        let message = a::Input::Message(a::Message {
            tag: a::MessageTag::Message,
            payload: json!({"tag":"stop","prompt":"prompt"}).to_string(),
        });
        db.accept("session:n-a", input, &message)?;
        let turn = json!({"actor":"session:n-a","expected_rev":last.expected_rev + 1,
            "source_pos":last.source_pos + 1,"input_id":input,"proposal":{"state":state.to_string(),
            "log":[],"messages":[],"timers":[],"effects":[]}});
        let done = db.commit_with(serde_json::from_value(turn)?, |_| Ok(()))?;
        assert_eq!(done, a::Commit::Committed);
        Ok(())
    }
    /// Refused at the last look: no byte left and the person has the text back.
    async fn kept(&self, out: &Outcome, name: &str) -> Result<()> {
        assert!(matches!(out, Outcome::NotWritten(_)), "{name}: {out:?}");
        assert_eq!(self.prompts(), 0, "{name}");
        self.service.step("n-a", 2).await?;
        let item = &history(&self.service).await?["items"][0];
        assert_eq!(item["state"]["tag"], "kept", "{name}: {item}");
        assert_eq!(item["text"], "hello", "{name}");
        Ok(())
    }
    fn sent(&self, out: &Outcome, name: &str) {
        assert!(matches!(out, Outcome::Unknown(_)), "{name}: {out:?}");
        assert_eq!(self.prompts(), 1, "{name}");
    }
}

/// With a frame of the worker in between, and without any.
fn twice<T: Clone, const N: usize>(cases: [T; N]) -> impl Iterator<Item = (T, bool)> {
    cases
        .into_iter()
        .flat_map(|case| [(case.clone(), true), (case, false)])
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn requests_before_the_first_byte() -> Result<()> {
    let prompt = json!({"prompt":"prompt"});
    for ((tag, more, code, leaves), reports) in twice([
        // None of these may touch a prompt that is on its way.
        ("stop", prompt.clone(), 409, true),
        ("withdraw", prompt, 409, true),
        (
            "replace",
            json!({"prompt":"prompt","text":"other"}),
            409,
            true,
        ),
        // It waits behind the first one.
        (
            "prompt",
            json!({"operation":"second","text":"more"}),
            200,
            true,
        ),
        // The worker is to end. The prompt must not start a turn before.
        ("end_worker", json!({}), 200, false),
    ]) {
        let rig = Rig::new(reports).await?;
        let out = rig
            .gap(async |rig, attempt| {
                let mut body = order(tag, more);
                if tag == "end_worker" {
                    body["attempt_id"] = json!(attempt.attempt_id);
                }
                let (status, answer) = post(&rig.service, body).await?;
                assert_eq!(status.as_u16(), code, "{tag}: {answer:?}");
                Ok(())
            })
            .await?;
        if leaves {
            rig.sent(&out, tag);
        } else {
            rig.kept(&out, tag).await?;
            let next = rig.service.reserve("n-a")?.unwrap();
            assert!(next.request().action == machine_link::Action::Hibernate);
        }
    }
    Ok(())
}

/// The account leaves, is held or gets another sign-in.
#[tokio::test]
#[ignore = "staged Pack"]
async fn account_changes_before_the_first_byte() -> Result<()> {
    for (name, reports) in twice(["given back", "signed out", "signed in again", "held"]) {
        let rig = Rig::new(reports).await?;
        let out = rig
            .gap(async |rig, _| {
                let accounts = &rig.accounts;
                let done = match name {
                    "given back" => accounts.handover("fixture", 1, Step::GivenBack),
                    "signed out" => accounts.logged_out("fixture", "node"),
                    "held" => accounts.hold("fixture", "test"),
                    _ => accounts.logged_in(
                        "fixture",
                        Login {
                            machine: "node".into(),
                            generation: 2,
                        },
                    ),
                };
                // Nobody hands an account over while a prompt of it leaves.
                assert_eq!(done.is_ok(), name != "given back", "{name}: {done:?}");
                Ok(())
            })
            .await?;
        if name == "given back" {
            rig.sent(&out, name);
        } else {
            rig.kept(&out, name).await?;
        }
    }
    Ok(())
}

/// What the claim would refuse. No request can write the first two while a
/// prompt is on its way, but the last look does not count on that.
#[tokio::test]
#[ignore = "staged Pack"]
async fn the_last_look_asks_what_the_claim_asks() -> Result<()> {
    for ((name, sql), reports) in twice([
        ("trash", "INSERT INTO service_trash VALUES('n-a',1)"),
        ("stop", ""),
        (
            "review",
            "INSERT INTO service_unbound(session,worker,position) VALUES('n-a','w',1)",
        ),
        (
            "answer",
            "INSERT INTO service_answer_refusals(session,worker,position) VALUES('n-a','w',1)",
        ),
        ("settled", "UPDATE link_targets SET reviewed=1"),
    ]) {
        let rig = Rig::new(reports).await?;
        let out = rig
            .gap(async |rig, attempt| {
                if name == "stop" {
                    return rig.stopped(attempt);
                }
                rig.db.write_with(|tx| {
                    assert!(tx.execute(sql, [])? > 0);
                    Ok(())
                })
            })
            .await?;
        assert_eq!(rig.prompts(), 0, "{name}: {out:?}");
        if name != "settled" {
            assert!(matches!(out, Outcome::NotWritten(_)), "{name}: {out:?}");
        }
    }
    Ok(())
}

/// Nearly every session has saved options. A report that is not applied yet
/// must not look like an option that the worker did not confirm.
#[tokio::test]
#[ignore = "staged Pack"]
async fn saved_options_before_the_first_byte() -> Result<()> {
    for (changed, reports) in twice([false, true]) {
        let rig = Rig::new(reports).await?;
        let list = json!([{"value":"small","name":"small"},{"value":"large","name":"large"}]);
        rig.tell(json!({"event":"config_options","options":[
            {"id":"model","currentValue":"small","options":list}]}));
        rig.db.write_with(|tx| {
            tx.execute(
                "INSERT INTO service_options(session,name,desired,revision) VALUES('n-a','model','\"small\"',1)",
                [],
            )?;
            Ok(())
        })?;
        rig.service.follow("n-a", "w", 2).await?;
        let out = rig
            .gap(async |rig, _| {
                if changed {
                    rig.db.write_with(|tx| {
                        tx.execute(
                            "UPDATE service_options SET desired='\"large\"',revision=2",
                            [],
                        )?;
                        Ok(())
                    })?;
                }
                Ok(())
            })
            .await?;
        if changed {
            rig.kept(&out, "changed option").await?;
        } else {
            rig.sent(&out, "saved option");
        }
    }
    Ok(())
}

impl Rig {
    /// What a long session leaves behind, all of it done: attempts, problems
    /// that a person has reviewed and changes of one option.
    fn history(&self) -> Result<()> {
        let db = rusqlite::Connection::open(self._root.path().join("db/ledger.sqlite"))?;
        db.execute_batch(
            r#"PRAGMA foreign_keys=OFF;
            BEGIN;
            CREATE TEMP TABLE k AS WITH RECURSIVE k(i) AS
                (VALUES(1) UNION ALL SELECT i+1 FROM k WHERE i<30000) SELECT i FROM k;
            INSERT INTO attempts(attempt_id,scope,number,destination,epoch,item,outcome)
                SELECT 'old-'||i,scope,1000000+i,destination,epoch,1000000+i,
                CAST('{"tag":"written"}' AS BLOB) FROM k,(SELECT * FROM attempts LIMIT 1);
            INSERT INTO link_targets(id,worker,action) SELECT 'old-'||i,worker,action
                FROM k,(SELECT * FROM link_targets LIMIT 1);
            INSERT INTO service_unbound(session,worker,position)
                SELECT 'n-a','old',i FROM k WHERE i<=300;
            INSERT INTO service_answer_refusals(session,worker,position)
                SELECT 'n-a','old',i FROM k WHERE i<=300;
            INSERT INTO service_reviews SELECT 'n-a','u'||id,'unbound:'||id,x'' FROM service_unbound;
            INSERT INTO service_reviews SELECT 'n-a','r'||id,'refusal:'||id,x''
                FROM service_answer_refusals;
            INSERT INTO service_changes(session,worker,name,value,after_seq,repeated)
                SELECT 'n-a','w','model',CASE i WHEN 300 THEN '"small"' ELSE '"v'||i||'"' END,0,0
                FROM k WHERE i<=300;
            COMMIT;"#,
        )?;
        Ok(())
    }
}

/// Everybody else waits for the ledger during the claim of a prompt and its
/// looks before the first byte. What these read must not grow with the session.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_claim_and_its_looks_read_no_history() -> Result<()> {
    let mut claims = [std::time::Duration::MAX; 2];
    let mut looks = claims;
    for long in [false, true, false, true, false, true] {
        let rig = Rig::new(true).await?;
        if long {
            rig.history()?;
        }
        let list = json!([{"value":"small","name":"small"}]);
        rig.tell(json!({"event":"config_options","options":[
            {"id":"model","currentValue":"small","options":list}]}));
        rig.db.write_with(|tx| {
            tx.execute(
                "INSERT INTO service_options(session,name,desired,revision) VALUES('n-a','model','\"small\"',1)",
                [],
            )?;
            Ok(())
        })?;
        rig.service.follow("n-a", "w", 2).await?;
        let prompt = rig.service.reserve("n-a")?.unwrap();
        rig.peer.stall_after(rig.peer.bytes());
        let mut sending = Box::pin(prompt.send(&rig.link));
        let mut look = async || {
            std::future::poll_fn(|cx| {
                let begun = std::time::Instant::now();
                assert!(sending.as_mut().poll(cx).is_pending());
                std::task::Poll::Ready(begun.elapsed())
            })
            .await
        };
        // The best of many is the work itself, without the load of this host.
        let claim = &mut claims[usize::from(long)];
        *claim = look().await.min(*claim);
        let best = &mut looks[usize::from(long)];
        for _ in 0..40 {
            rig.report();
            *best = look().await.min(*best);
        }
        rig.peer.resume();
        let out = sending.await?;
        rig.sent(&out, "after the looks");
    }
    eprintln!("claim: {claims:?}, last look: {looks:?}");
    assert!(claims[1] < claims[0] * 2, "{claims:?}");
    assert!(looks[1] < looks[0] * 2, "{looks:?}");
    Ok(())
}
