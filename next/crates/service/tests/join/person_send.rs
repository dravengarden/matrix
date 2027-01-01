//! Only a build with the opened gate runs these. The real dispatcher works
//! against a scripted Machine, with the same rules as an installed service.
use super::line::{SESSION, open, snap};
use super::*;
use service::{http::Backend, join::StartGate};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

struct Lab {
    root: tempfile::TempDir,
    provider: &'static str,
    /// The settings that are on, by their configuration names.
    switches: &'static [&'static str],
    catalog: Arc<Catalog>,
    closed: Arc<AtomicBool>,
    db: Journal,
    s: Joined,
    link: Arc<machine_link::Link<account::Adapter>>,
    peer: Machine,
    line: machine_link::Connection,
}

fn protected(db: &Journal, cat: &Arc<Catalog>, provider: &str, closed: &Arc<AtomicBool>) -> Joined {
    let digest = cat.pin(provider).unwrap().digest().to_owned();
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
/// Only a debug build of the service has the setter. The release builds that run
/// these tests leave the settings to the ordinary ones.
fn settings_on(s: Joined, on: &[&str]) -> Joined {
    #[cfg(debug_assertions)]
    return s.with_switches(on);
    #[cfg(not(debug_assertions))]
    {
        assert!(on.is_empty(), "a release has no such setter");
        s
    }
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
        Self::with("fixture").await
    }
    async fn with(provider: &'static str) -> Result<Self> {
        Self::switched(provider, &[], |_| ()).await
    }
    /// `change` may alter the service before its line opens.
    async fn switched(
        provider: &'static str,
        switches: &'static [&'static str],
        change: impl FnOnce(&mut Joined),
    ) -> Result<Self> {
        let root = tempfile::tempdir()?;
        let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
        Joined::install_events(&db)?;
        let catalog = catalog_for(provider).await?;
        let closed = Arc::new(AtomicBool::new(false));
        let mut s = settings_on(protected(&db, &catalog, provider, &closed), switches);
        change(&mut s);
        let (link, peer, line) = connect(&db, &s);
        Ok(Self {
            root,
            provider,
            switches,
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
    async fn restart(self) -> Result<Self> {
        let Self {
            root,
            provider,
            switches,
            catalog,
            closed,
            db,
            s,
            link,
            peer,
            line,
        } = self;
        drop((s, link, db, peer, line));
        // A background reader may still have the journal open. Let it finish.
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let db = loop {
            match Journal::open(&root.path().join("db"), &root.path().join("stamp")) {
                Ok(db) => break db,
                Err(e)
                    if matches!(
                        e.downcast_ref::<std::fs::TryLockError>(),
                        Some(std::fs::TryLockError::WouldBlock)
                    ) && std::time::Instant::now() < deadline =>
                {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
                Err(e) => return Err(e),
            }
        };
        let s = settings_on(protected(&db, &catalog, provider, &closed), switches);
        let (link, peer, line) = connect(&db, &s);
        Ok(Self {
            root,
            provider,
            switches,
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
            binding.launch.provider = self.provider.into();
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
        claude_safety_tests::signed(self, body).await.unwrap()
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
    // Keep the original observation window, then allow a busy host to finish
    // the same dispatch. Never restart it or replay the person's request.
    async fn wait_for_commands(&self, minimum_ms: u64, count: usize) {
        tokio::select! {
            () = self.work(2000) => {}
            () = async {
                tokio::time::sleep(Duration::from_millis(minimum_ms)).await;
                while self.peer.commands().len() < count {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            } => {}
        }
    }
    /// The worker is up and has the first prompt.
    async fn running(&self) -> Result<String> {
        self.person(create()).await.unwrap();
        self.wait_for_commands(150, 1).await;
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
        self.wait_for_commands(300, 2).await;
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

fn split_target() -> service::execution::Target {
    service::execution::Target {
        service: "service".into(),
        worker: "node".into(),
        code: CODE.into(),
        workspace: "project".into(),
        source_path: "/source".into(),
        executor_digest: format!("sha256:{}", "a".repeat(64)),
        worker_service: None,
    }
}

type Relay = Arc<dyn machine_link::Execution>;
/// The code Machine speaks to the relay alone. The worker's line is the Link.
const CODE: &str = "code";
fn code_line(generation: u64) -> machine_link::Line {
    machine_link::Line {
        machine: CODE.into(),
        generation,
    }
}
impl Lab {
    /// The two Machines that every such session of an installed service has.
    async fn split() -> Result<(Self, Relay)> {
        Self::with("claude-code").await?.with_code_machine()
    }
    fn with_code_machine(self) -> Result<(Self, Relay)> {
        use machine_link::Ledger;
        let mut lab = self;
        lab.s = lab.s.clone().with_execution(split_target())?;
        let store = Store::default();
        let adapter = account::adapter(lab.db.clone(), lab.s.clone(), store.clone());
        let relay = adapter.execution().unwrap();
        let link = machine_link::Link::new("node".into(), adapter, store.clone());
        lab.peer = Machine::new(&store, None);
        link.enroll(enrollment()).unwrap();
        lab.line = open(&link, &lab.peer, "one", vec![]);
        lab.peer.allow_anthropic();
        lab.link = Arc::new(link);
        let mut launch = session(SESSION, None).launch;
        launch.provider = lab.provider.into();
        store.route(&launch);
        code_back(&relay, 1);
        Ok((lab, relay))
    }
    /// The worker Machine answers what the relay asked it, if anything.
    fn worker_answers(&self) {
        let asked: Vec<Value> = self
            .peer
            .sent()
            .into_iter()
            .filter(|f| f["command"]["command"] == "execution")
            .collect();
        for request in asked {
            let id = &request["command"]["request_id"];
            let reply = json!({"type":"event","event":{"event":"execution_response","request_id":id,
                "response":{"kind":"runtime_prepared","runtime":{"machine_id":"node","cwd":"/runtime"}}}});
            let _ = self
                .peer
                .deliver(&self.link, self.line, &reply.to_string(), 3);
        }
    }
    /// Every pass of both Machines and of the dispatcher that a start needs.
    async fn settle(&self, relay: &Relay, generation: u64) {
        for _ in 0..6 {
            self.work(150).await;
            self.worker_answers();
            code_answers(relay, generation);
        }
        self.work(1200).await;
    }
    /// The worker of the prepared workspace is up. Its prompt still waits.
    fn worker_up(&self) {
        let start = self.peer.commands()[0]["session"].clone();
        let mut up: Value = serde_json::from_str(&snap("w", 0, "running")).unwrap();
        up["frame"]["worker"]["launch"] = start;
        self.peer
            .deliver(&self.link, self.line, &up.to_string(), 4)
            .unwrap();
        let running = event(0, json!({"event":"status","state":"running"}));
        self.peer
            .deliver(&self.link, self.line, &running, 5)
            .unwrap();
    }
}
fn code_back(relay: &Relay, generation: u64) {
    let (wake, woken) = std::sync::mpsc::sync_channel(8);
    // Nobody reads it here, but a closed one would refuse every frame.
    Box::leak(Box::new(woken));
    relay.online(code_line(generation), wake).unwrap();
}
/// The code Machine prepares and verifies whatever it is asked to.
fn code_answers(relay: &Relay, generation: u64) {
    use machine_wire::execution::{self as ex, protocol as p};
    let line = code_line(generation);
    let mut asked = Vec::new();
    let _ = relay.flush(&line, &mut |text| {
        asked.push(ex::Frame::decode(machine_wire::FromPeer::Controller, text).unwrap());
        Ok(())
    });
    for frame in asked {
        let ex::Frame::Command {
            command:
                ex::Control::Execution {
                    request_id,
                    request,
                },
        } = frame
        else {
            continue;
        };
        let response = match request.action {
            ex::Action::Prepare { runtime, .. } => ex::Response::Prepared {
                binding: Box::new(ex::BindingV1 {
                    schema: 1,
                    id: "binding".into(),
                    revision: 1,
                    runtime,
                    environment: ex::EnvironmentLocation {
                        machine_id: CODE.into(),
                        id: "env".into(),
                        incarnation: "inc".into(),
                        executor_digest: format!("sha256:{}", "a".repeat(64)),
                        protocol: 1,
                    },
                    workspace: ex::WorkspaceLocation {
                        id: "project".into(),
                        worktree_id: SESSION.into(),
                        source_path: "/source".into(),
                        cwd: "/work".into(),
                    },
                    access: ex::ExecutionAccess::Project,
                }),
            },
            ex::Action::Call { binding, .. } => ex::Response::Call {
                response: p::Response::Ready {
                    scope: p::Scope::from_binding(&binding),
                    initialization: json!({}),
                    event_cursor: 0,
                },
            },
            _ => continue,
        };
        let event = ex::Event::ExecutionResponse {
            request_id,
            response: Box::new(response),
        };
        relay.accept(&line, ex::Frame::Event { event }).unwrap();
    }
}

/// A split session has the one provider that a relay places as protected.
fn create_split() -> Value {
    let mut body = create();
    body["provider"] = json!("claude-code");
    body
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
    let lab = lab.restart().await?;
    assert!(lab.s.reserve(SESSION)?.is_none());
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

/// Which line goes, and at which moment of the start.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_lost_line_of_either_machine_ends_a_waiting_start() -> Result<()> {
    for lost in ["none", CODE, "node"] {
        for prepared in [false, true] {
            let (lab, relay) = Lab::split().await?;
            lab.person(create_split()).await.unwrap();
            // The relay asks for the workspace. The start waits for it.
            lab.work(20).await;
            if prepared {
                lab.worker_answers();
            }
            assert!(lab.sent().is_empty(), "{lost} {prepared}");
            match lost {
                CODE => {
                    relay.offline(&code_line(1));
                    lab.work(20).await;
                    code_back(&relay, 2);
                }
                "node" => {
                    // As the host does for the account's own Machine.
                    lab.link.disconnect(lab.line).unwrap();
                    lab.s.disconnected();
                }
                _ => {}
            }
            let mut lab = lab;
            if lost == "node" {
                lab.line = open(&lab.link, &lab.peer, "two", vec![]);
                lab.peer.allow_anthropic();
            }
            let generation = if lost == CODE { 2 } else { 1 };
            lab.settle(&relay, generation).await;
            if lost == "none" {
                assert_eq!(lab.sent(), ["ensure_session"]);
                continue;
            }
            assert!(lab.sent().is_empty(), "{lost} {prepared}: {:?}", lab.sent());
            assert_eq!(lab.issue().await?["input_id"], "unsent:command:one");
            lab.person(retry("again", "unsent:command:one"))
                .await
                .unwrap();
            lab.settle(&relay, generation).await;
            assert_eq!(lab.sent(), ["ensure_session"], "{lost} {prepared}");
        }
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn a_lost_code_line_ends_a_waiting_prompt() -> Result<()> {
    for lost in [false, true] {
        let (lab, relay) = Lab::split().await?;
        lab.person(create_split()).await.unwrap();
        lab.settle(&relay, 1).await;
        assert_eq!(lab.sent(), ["ensure_session"]);
        lab.worker_up();
        if lost {
            relay.offline(&code_line(1));
            code_back(&relay, 2);
        }
        let generation = if lost { 2 } else { 1 };
        lab.settle(&relay, generation).await;
        if !lost {
            assert_eq!(lab.sent(), ["ensure_session", "prompt"]);
            continue;
        }
        assert_eq!(lab.sent(), ["ensure_session"]);
        assert_eq!(lab.issue().await?["input_id"], "unsent:command:one");
        lab.person(retry("again", "unsent:command:one"))
            .await
            .unwrap();
        lab.settle(&relay, generation).await;
        assert_eq!(lab.sent(), ["ensure_session", "prompt"]);
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn nothing_is_taken_while_a_machine_is_away() -> Result<()> {
    let (lab, relay) = Lab::split().await?;
    relay.offline(&code_line(1));
    let error = lab.person(create_split()).await.unwrap_err();
    assert!(error.rule.contains("Machine offline"), "{error:?}");
    assert!(lab.db.item("session:n-a", "command:one")?.is_none());
    code_back(&relay, 2);
    lab.settle(&relay, 2).await;
    assert!(lab.sent().is_empty());
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn a_sign_out_ends_the_send() -> Result<()> {
    let lab = Lab::new().await?;
    lab.person(create()).await.unwrap();
    lab.s.person_left();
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
    // Model a dispatcher that has one last reference at the cut. On this
    // current-thread runtime it cannot release the lock until restart yields.
    let last_reader = lab.db.clone();
    let release = tokio::spawn(async move { drop(last_reader) });
    let lab = lab.restart().await?;
    release.await?;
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
            Ok(())
        })
    };
    exited(&lab)?;
    // Simulate an exit snapshot arriving before the turn is settled.
    // Isolate the Pack check from the independent live-worker check below.
    lab.db.write_with(|tx| {
        let bytes: Vec<u8> = tx.query_row(
            "SELECT body FROM link_views WHERE session=?",
            [SESSION],
            |r| r.get(0),
        )?;
        let mut view: machine_link::View = serde_json::from_slice(&bytes)?;
        assert!(!view.exited);
        view.exited = true;
        tx.execute(
            "UPDATE link_views SET body=? WHERE session=?",
            (serde_json::to_vec(&view)?, SESSION),
        )?;
        Ok(())
    })?;
    assert!(
        lab.s.unproven_work()?,
        "a worker exit cannot settle its turn"
    );
    let lab = Lab::new().await?;
    drop(first);
    let first = lab.running().await?;
    lab.finish(2, &first).await;
    lab.work(300).await;
    exited(&lab)?;
    assert!(
        lab.s.unproven_work()?,
        "a flag alone cannot end a live process"
    );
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
    lab.work(400).await;
    assert!(!lab.s.unproven_work()?, "a known end is no doubt");
    claude_safety_tests::workspace_close(&lab)?;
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

#[path = "claude_safety_tests.rs"]
mod claude_safety_tests;
#[path = "../claude_safety_tests/hop.rs"]
mod claude_safety_tests_hop;
#[cfg(debug_assertions)]
#[path = "../claude_safety_tests/settings.rs"]
mod claude_safety_tests_settings;
pub(crate) use claude_safety_tests::browser_command;
