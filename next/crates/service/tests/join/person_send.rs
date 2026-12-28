//! Only a build with the opened gate runs these. The real dispatcher works
//! against a scripted Machine, with the same rules as an installed service.
use super::line::{SESSION, open, snap};
use super::*;
use service::{http::Backend, join::StartGate};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

struct Lab {
    root: tempfile::TempDir,
    catalog: Arc<Catalog>,
    closed: Arc<AtomicBool>,
    db: Journal,
    s: Joined,
    link: Arc<machine_link::Link<account::Adapter>>,
    peer: Machine,
    line: machine_link::Connection,
}

fn protected(db: &Journal, cat: &Arc<Catalog>, closed: &Arc<AtomicBool>) -> Joined {
    let digest = cat.pin("fixture").unwrap().digest().to_owned();
    let gate = closed.clone();
    fixture_service(db.clone(), cat.clone(), "fixture".into())
        .with_provider_kinds([(digest, service::join::ProviderKind::Claude)])
        .with_admission(move |_| {
            if gate.load(Ordering::SeqCst) {
                StartGate::AccountHold
            } else {
                StartGate::Open
            }
        })
}
fn connect(
    db: &Journal,
    s: &Joined,
) -> (
    Arc<machine_link::Link<account::Adapter>>,
    Machine,
    machine_link::Connection,
) {
    let store = Store::default();
    let link = machine_link::Link::new(
        "node".into(),
        account::adapter(db.clone(), s.clone(), store.clone()),
        store.clone(),
    );
    let peer = Machine::new(&store, None);
    link.enroll(enrollment()).unwrap();
    let line = open(&link, &peer, "one", vec![]);
    peer.allow_anthropic();
    (Arc::new(link), peer, line)
}

impl Lab {
    async fn new() -> Result<Self> {
        let root = tempfile::tempdir()?;
        let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
        Joined::install_events(&db)?;
        let catalog = catalog().await?;
        let closed = Arc::new(AtomicBool::new(false));
        let s = protected(&db, &catalog, &closed);
        let (link, peer, line) = connect(&db, &s);
        Ok(Self {
            root,
            catalog,
            closed,
            db,
            s,
            link,
            peer,
            line,
        })
    }
    /// Only the journal survives, like after a cut of the service.
    fn restart(self) -> Result<Self> {
        let Self {
            root,
            catalog,
            closed,
            db,
            s,
            link,
            ..
        } = self;
        drop((s, link, db));
        let db = Journal::open(&root.path().join("db"), &root.path().join("stamp"))?;
        let s = protected(&db, &catalog, &closed);
        let (link, peer, line) = connect(&db, &s);
        Ok(Self {
            root,
            catalog,
            closed,
            db,
            s,
            link,
            peer,
            line,
        })
    }
    /// The installed dispatcher, long enough for several of its own passes.
    async fn work(&self, ms: u64) {
        let (_stop, seen) = tokio::sync::watch::channel(false);
        let link = self.link.clone();
        let bind = |r: &machine_link::Request| {
            let mut binding = session(&r.attempt.session, None);
            binding.epoch = r.attempt.epoch;
            r.action != machine_link::Action::Start || link.bind(binding).is_ok()
        };
        let _ = tokio::time::timeout(
            Duration::from_millis(ms),
            self.s.dispatch_with(&self.link, seen, bind),
        )
        .await;
    }
    async fn person(&self, body: Value) -> Result<Response, service::generated::Problem> {
        self.s
            .execute(
                Caller::Person {
                    subject: "reader".into(),
                },
                serde_json::from_value(body).unwrap(),
            )
            .await
    }
    async fn agent(&self, body: Value) -> String {
        let caller = Caller::AgentSession {
            session: "n-source".into(),
        };
        self.s
            .execute(caller, serde_json::from_value(body).unwrap())
            .await
            .unwrap_err()
            .rule
    }
    async fn issue(&self) -> Result<Value> {
        Ok(history(&self.s).await?["summary"]["issue"].clone())
    }
    fn sent(&self) -> Vec<String> {
        self.peer
            .commands()
            .iter()
            .map(|c| c["command"].as_str().unwrap().to_owned())
            .collect()
    }
    /// The worker is up and has the first prompt.
    async fn running(&self) -> Result<String> {
        self.person(create()).await.unwrap();
        self.work(150).await;
        assert_eq!(self.sent(), ["ensure_session"]);
        self.link.bind(session(SESSION, Some("w"))).unwrap();
        self.peer
            .deliver(&self.link, self.line, &snap("w", 0, "running"), 3)
            .unwrap();
        self.peer
            .deliver(
                &self.link,
                self.line,
                &event(0, json!({"event":"status","state":"running"})),
                4,
            )
            .unwrap();
        self.work(300).await;
        assert_eq!(
            self.sent(),
            ["ensure_session", "prompt"],
            "{}",
            history(&self.s).await?
        );
        let id = self.peer.commands()[1]["cmid"].as_str().unwrap().to_owned();
        self.peer
            .deliver(&self.link, self.line, &started(1, &id), 5)
            .unwrap();
        self.work(150).await;
        Ok(id)
    }
    async fn finish(&self, seq: u64, id: &str) {
        let end = json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"});
        self.peer
            .deliver(&self.link, self.line, &event(seq, end), 6)
            .unwrap();
        self.work(300).await;
    }
}
fn create() -> Value {
    json!({"tag":"create","provider":"fixture","session":SESSION,"operation":"one","first":"first"})
}
fn prompt(op: &str) -> Value {
    json!({"tag":"prompt","session":SESSION,"operation":op,"text":op})
}
fn retry(op: &str, input: &str) -> Value {
    json!({"tag":"reevaluate","session":SESSION,"operation":op,"input_id":input})
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn one_send_is_one_turn_and_nothing_queues() -> Result<()> {
    let lab = Lab::new().await?;
    let first = lab.running().await?;
    let error = lab.person(prompt("two")).await.unwrap_err();
    assert!(error.rule.contains("nothing is queued here"), "{error:?}");
    assert!(lab.db.item("session:n-a", "command:two")?.is_none());
    lab.finish(2, &first).await;
    lab.work(1200).await;
    assert_eq!(lab.sent().len(), 2, "a finished turn starts nothing");
    // The refused command was never accepted, so a person may send it now.
    lab.person(prompt("two")).await.unwrap();
    lab.work(300).await;
    assert_eq!(lab.sent(), ["ensure_session", "prompt", "prompt"]);
    // The receipt can be read again. It does not send again.
    lab.person(prompt("two")).await.unwrap();
    lab.work(1200).await;
    assert_eq!(lab.sent().len(), 3);
    lab.agent(prompt("three")).await;
    lab.work(300).await;
    assert_eq!(lab.sent().len(), 3);
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn a_restart_before_the_start_sends_nothing_until_a_person_retries() -> Result<()> {
    let lab = Lab::new().await?;
    lab.person(create()).await.unwrap();
    let lab = lab.restart()?;
    lab.work(1300).await;
    assert!(lab.sent().is_empty(), "{:?}", lab.sent());
    let issue = lab.issue().await?;
    assert_eq!(issue["input_id"], "unsent:command:one", "{issue}");
    assert_eq!(issue["state"], "held");
    // Neither the old receipt, nor an agent, nor another name opens it.
    lab.person(create()).await.unwrap();
    assert!(
        lab.agent(retry("agent", "unsent:command:one"))
            .await
            .contains("person required")
    );
    assert!(
        lab.person(retry("wrong", "unsent:command:two"))
            .await
            .is_err()
    );
    lab.work(300).await;
    assert!(lab.sent().is_empty());
    let again = retry("again", "unsent:command:one");
    lab.person(again.clone()).await.unwrap();
    lab.work(300).await;
    assert_eq!(lab.sent(), ["ensure_session"]);
    // The same request again is only its receipt.
    lab.person(again).await.unwrap();
    lab.work(1200).await;
    assert_eq!(lab.sent().len(), 1);
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn a_lost_line_ends_the_send() -> Result<()> {
    let lab = Lab::new().await?;
    lab.person(create()).await.unwrap();
    lab.s.disconnected();
    lab.work(1300).await;
    assert!(lab.sent().is_empty());
    assert_eq!(lab.issue().await?["input_id"], "unsent:command:one");
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn an_opened_gate_starts_nothing_by_itself() -> Result<()> {
    let lab = Lab::new().await?;
    lab.closed.store(true, Ordering::SeqCst);
    let error = lab.person(create()).await.unwrap_err();
    assert!(error.rule.contains("waiting for admission"), "{error:?}");
    assert!(lab.db.item("session:n-a", "command:one")?.is_none());
    lab.closed.store(false, Ordering::SeqCst);
    lab.person(create()).await.unwrap();
    lab.closed.store(true, Ordering::SeqCst);
    lab.work(150).await;
    lab.closed.store(false, Ordering::SeqCst);
    lab.work(1300).await;
    assert!(lab.sent().is_empty());
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn an_old_send_expires() -> Result<()> {
    let mut lab = Lab::new().await?;
    lab.s = lab.s.with_person_window(Duration::from_millis(50));
    lab.person(create()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(60)).await;
    lab.work(1300).await;
    assert!(lab.sent().is_empty());
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn a_cut_during_the_turn_is_never_sent_again() -> Result<()> {
    let lab = Lab::new().await?;
    lab.running().await?;
    let lab = lab.restart()?;
    lab.work(1300).await;
    assert!(lab.sent().is_empty(), "{:?}", lab.sent());
    lab.person(create()).await.unwrap();
    lab.work(1200).await;
    assert!(lab.sent().is_empty());
    let error = lab.person(prompt("two")).await.unwrap_err();
    assert!(error.rule.contains("nothing is queued here"), "{error:?}");
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn unclear_work_is_never_given_back() -> Result<()> {
    let lab = Lab::new().await?;
    assert!(!lab.s.unproven_work()?);
    let first = lab.running().await?;
    assert!(lab.s.unproven_work()?);
    // The worker is gone, but nobody knows what became of its turn.
    let exited = |lab: &Lab| {
        lab.db.write_with(|tx| {
            tx.execute("UPDATE service_runs SET exited=1", [])?;
            tx.execute(
                "UPDATE attempts SET outcome=x'00' WHERE outcome IS NULL",
                [],
            )?;
            Ok(())
        })
    };
    exited(&lab)?;
    assert!(lab.s.unproven_work()?);
    let lab = Lab::new().await?;
    drop(first);
    let first = lab.running().await?;
    lab.finish(2, &first).await;
    lab.work(300).await;
    exited(&lab)?;
    assert!(!lab.s.unproven_work()?, "a known end is no doubt");
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn a_second_session_waits_for_a_person_not_for_a_free_place() -> Result<()> {
    let lab = Lab::new().await?;
    lab.running().await?;
    let mut second = create();
    second["session"] = json!("n-b");
    let error = lab.person(second).await.unwrap_err();
    assert!(error.rule.contains("another session"), "{error:?}");
    assert!(lab.db.item("session:n-b", "command:one")?.is_none());
    lab.work(1200).await;
    assert_eq!(lab.sent().len(), 2);
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn an_exited_worker_waits_for_the_person() -> Result<()> {
    let lab = Lab::new().await?;
    let first = lab.running().await?;
    lab.finish(2, &first).await;
    lab.peer
        .deliver(
            &lab.link,
            lab.line,
            &event(3, json!({"event":"status","state":"exited"})),
            7,
        )
        .unwrap();
    lab.work(1300).await;
    assert_eq!(lab.sent().len(), 2);
    let error = lab.person(prompt("two")).await.unwrap_err();
    assert!(error.rule.contains("nothing is queued here"), "{error:?}");
    let resume = json!({"tag":"resume","session":SESSION,"operation":"resume"});
    lab.agent(resume.clone()).await;
    lab.person(resume).await.unwrap();
    lab.work(300).await;
    assert_eq!(lab.sent(), ["ensure_session", "prompt", "ensure_session"]);
    lab.work(1200).await;
    assert_eq!(lab.sent().len(), 3, "a resume writes no prompt");
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn only_a_person_ends_the_worker() -> Result<()> {
    let lab = Lab::new().await?;
    let first = lab.running().await?;
    lab.finish(2, &first).await;
    let summary = history(&lab.s).await?["summary"].clone();
    let target = summary["worker"]["attempt_id"].clone();
    assert!(target.is_string(), "{summary}");
    let end =
        |op: &str| json!({"tag":"end_worker","session":SESSION,"operation":op,"attempt_id":target});
    lab.agent(end("agent")).await;
    lab.person(end("end")).await.unwrap();
    lab.work(300).await;
    assert_eq!(lab.sent()[2..], ["hibernate_session"], "{:?}", lab.sent());
    Ok(())
}
