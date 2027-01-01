//! Scripted frames with real SQLite reservations, transcript and account authority.
mod cf2;
mod login;
mod worker_events;
use super::*;
use a::Attempt;
use machine_link::{Action, Connection, Error, Ledger as _, Link};
type Line = Link<account::Adapter>;
pub(super) const SESSION: &str = "n-a";
const ACTOR: &str = "session:n-a";

fn run<T>(f: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(f)
}
struct Lab {
    root: tempfile::TempDir,
    db: Journal,
    service: Joined,
    cat: Arc<Catalog>,
    store: Store,
}
impl Lab {
    fn line(&self) -> Line {
        Link::new(
            "node".into(),
            account::adapter(self.db.clone(), self.service.clone(), self.store.clone()),
            self.store.clone(),
        )
    }
    fn reopen(self) -> Self {
        let Self {
            root,
            db,
            service,
            cat,
            store,
        } = self;
        drop(service);
        drop(db);
        // The idle timer can briefly upgrade its weak link while we drop it.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let db = loop {
            match Journal::open(&root.path().join("db"), &root.path().join("stamp")) {
                Ok(db) => break db,
                Err(e)
                    if matches!(
                        e.downcast_ref::<std::fs::TryLockError>(),
                        Some(std::fs::TryLockError::WouldBlock)
                    ) && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(1))
                }
                Err(e) => panic!("cannot reopen journal: {e}"),
            }
        };
        let service = fixture_service(db.clone(), cat.clone(), "fixture".into());
        Self {
            root,
            db,
            service,
            cat,
            store,
        }
    }
    fn peer(&self) -> Machine {
        Machine::new(&self.store, None)
    }
    fn state(&self) -> account_authority::State {
        account::state(&self.db).unwrap()
    }
    fn receipt(&self, id: &str) -> Option<Outcome> {
        self.db.attempt(id).unwrap().and_then(|r| r.2)
    }
    // Feed the same native checks as a Pack proposal, with deterministic IDs.
    fn effect(&self, id: &str, action: Action) -> Attempt {
        self.effect_as(id, action, false)
    }
    fn effect_as(&self, id: &str, action: Action, agent: bool) -> Attempt {
        let epoch = self
            .db
            .read_with(|tx| {
                Ok(tx.query_row(
                    "SELECT body FROM link_views WHERE session=?",
                    [SESSION],
                    |r| r.get::<_, Vec<u8>>(0),
                )?)
            })
            .unwrap();
        let epoch = serde_json::from_slice::<machine_link::View>(&epoch)
            .unwrap()
            .binding
            .epoch;
        let mut payload = json!({"session":SESSION,"epoch":epoch,"attempt_id":id});
        let digest = self.cat.pin("fixture").unwrap().digest().to_string();
        let (kind, class, input) = match &action {
            Action::Start => {
                payload["provider"] = json!({"id":"fixture","enabled":true,"digest":digest});
                (
                    "start_worker",
                    "lookup",
                    json!({"tag":"create","provider":payload["provider"],"admission":{"held":false,"spaced":true,"brake":false}}),
                )
            }
            Action::Prompt(text) => {
                payload["prompt"] = json!({"prompt":id,"text_id":id});
                (
                    "write_prompt",
                    "lookup",
                    json!({"tag":"submit","prompt":{"id":id,"by":if agent {"agent"} else {"person"},"text":text}}),
                )
            }
            Action::Cancel => {
                let target = id.split('-').nth(1).unwrap();
                payload["running"] = json!(target);
                (
                    "stop",
                    "never_repeat",
                    json!({"tag":"stop","prompt":target}),
                )
            }
            _ => unreachable!(),
        };
        let mut db = self.db.clone();
        let input_id = format!("command:{id}");
        let revision = db
            .read(ACTOR, None)
            .unwrap()
            .map_or(0, |t| t.expected_rev + 1);
        let turn:a::Turn=serde_json::from_value(json!({"actor":ACTOR,"expected_rev":revision,"source_pos":revision+1,"input_id":input_id,
 "proposal":{"state":"{}","log":[],"messages":[],"timers":[],"effects":[{"effect_id":id,"kind":kind,"class":class,"payload":payload.to_string()}]}})).unwrap();
        db.accept(
            ACTOR,
            &input_id,
            &a::Input::Message(a::Message {
                tag: a::MessageTag::Message,
                payload: input.to_string(),
            }),
        )
        .unwrap();
        let owner = if agent {
            json!({"Agent":"n-parent"})
        } else {
            json!({"Person":"reader"})
        };
        assert_eq!(
            db.commit_with(turn, |tx| {
                if action == Action::Start {
                    tx.execute(
                        "INSERT OR REPLACE INTO service_runs(session,revision,epoch) VALUES(?,?,?)",
                        (SESSION, revision + 1, epoch),
                    )?;
                    let reg =
                        json!({"owner":owner,"provider":"fixture","digest":digest,"creation":id});
                    tx.execute(
                        "INSERT OR REPLACE INTO service_sessions VALUES(?,?)",
                        (SESSION, serde_json::to_vec(&reg)?),
                    )?;
                }
                // As in actor intake, every command has a stored sender.
                // Only a prompt links to its delivery attempt here.
                tx.execute(
                    "INSERT INTO service_ops(session,id,principal,attempt) VALUES(?,?,?,?)",
                    (
                        SESSION,
                        input_id,
                        serde_json::to_vec(&owner)?,
                        matches!(action, Action::Prompt(_)).then_some(id),
                    ),
                )?;
                Ok(())
            })
            .unwrap(),
            a::Commit::Committed
        );
        let candidate = self.service.reserve(SESSION).unwrap().unwrap();
        assert!(candidate.request().action == action);
        candidate.request().attempt.clone()
    }
}
pub(super) fn open(link: &Line, peer: &Machine, id: &str, workers: Vec<Value>) -> Connection {
    let c = link.connect(peer.clone(), challenge(id), 0).unwrap();
    peer.deliver(link, c, &hello(id).to_string(), 1).unwrap();
    peer.deliver(link, c, &inventory(workers), 2).unwrap();
    c
}
fn setup(ready: bool) -> (Lab, Line) {
    setup_as(ready, false)
}
fn setup_as(ready: bool, agent: bool) -> (Lab, Line) {
    let root = tempfile::tempdir().unwrap();
    let db = Journal::create(&root.path().join("db"), &root.path().join("stamp")).unwrap();
    Joined::install_events(&db).unwrap();
    let cat = run(catalog()).unwrap();
    let service = fixture_service(db.clone(), cat.clone(), "fixture".into());
    let lab = Lab {
        root,
        db,
        service,
        cat,
        store: Store::default(),
    };
    let link = if agent {
        Link::new(
            "node".into(),
            account::adapter_by(
                lab.db.clone(),
                lab.service.clone(),
                lab.store.clone(),
                account_authority::By::Program,
            ),
            lab.store.clone(),
        )
    } else {
        lab.line()
    };
    link.enroll(enrollment()).unwrap();
    link.bind(session(SESSION, None)).unwrap();
    if ready {
        let peer = lab.peer();
        let c = open(&link, &peer, "setup", vec![]);
        let start = lab.effect_as("initial", Action::Start, agent);
        unknown(run(link.start(&start)));
        assert_eq!(peer.commands().len(), 1);
        link.bind(session(SESSION, Some("w"))).unwrap();
        peer.deliver(&link, c, &snap("w", 1, "running"), 3).unwrap();
        peer.deliver(
            &link,
            c,
            &event(0, json!({"event":"status","state":"running"})),
            4,
        )
        .unwrap();
        link.disconnect(c).unwrap();
    }
    (lab, link)
}
fn unknown(o: Outcome) {
    assert!(matches!(o, Outcome::Unknown(_)), "{o:?}");
}
fn written(o: Outcome) {
    assert!(matches!(o, Outcome::Written(_)), "{o:?}");
}
fn ended(n: u64, id: &str) -> String {
    event(
        n,
        json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
    )
}
pub(super) fn snap(epoch: &str, seq: u64, state: &str) -> String {
    let mut w = worker(0);
    w["worker_epoch"] = json!(epoch);
    w["last_runtime_seq"] = json!(seq);
    w["state"] = json!(state);
    frame(json!({"type":"snapshot","worker":w}))
}
fn ack(id: &str, accepted: bool) -> String {
    frame(
        json!({"type":"command_ack","session_id":SESSION,"command_id":id,"accepted":accepted,"reason":if accepted{None}else{Some("provider package missing")}}),
    )
}
const MISSING: &str = "session Provider auth replica is missing";
fn named(store: &Store) -> Session {
    let mut s = session(SESSION, None);
    s.launch.provider = "codex".into();
    s.launch.provider_account_id = "00000000-0000-0000-0000-000000000001"
        .to_string()
        .try_into()
        .unwrap();
    s.launch.provider_auth_generation = Some(1);
    s.launch.generation = "fixture".into();
    store.route(&s.launch);
    s
}
fn next_epoch() -> Session {
    let mut v = session(SESSION, None);
    v.epoch += 1;
    v
}

#[test]
#[ignore = "staged Pack"]
fn offline_and_held_wait_without_claiming() {
    let (lab, link) = setup(false);
    let a = lab.effect("start", Action::Start);
    let send = || run(lab.service.reserve(SESSION).unwrap().unwrap().send(&link)).unwrap();
    assert!(matches!(send(),Outcome::NotWritten(n) if n.proof=="waiting-offline"));
    assert!(lab.db.attempt(&a.attempt_id).unwrap().is_none());
    let peer = lab.peer();
    open(&link, &peer, "live", vec![]);
    let b = account::adapter(lab.db.clone(), lab.service.clone(), lab.store.clone());
    b.authority().hold("fixture", "hold").unwrap();
    let held = Link::new("node".into(), b, lab.store.clone());
    open(&held, &peer, "hold", vec![]);
    let out = run(lab.service.reserve(SESSION).unwrap().unwrap().send(&held)).unwrap();
    assert!(matches!(out,Outcome::NotWritten(n) if n.proof=="waiting-admission"));
    assert!(lab.db.attempt("start").unwrap().is_none());
    assert!(peer.commands().is_empty());
}
#[test]
#[ignore = "staged Pack"]
fn t1_reopen_reports_committed_end() {
    let (lab, link) = setup(true);
    let peer = lab.peer();
    let c = open(&link, &peer, "first", vec![worker(0)]);
    let a = lab.effect("a", Action::Prompt("t".into()));
    unknown(run(link.write(&a, "t")));
    peer.deliver(&link, c, &started(1, "a"), 3).unwrap();
    // Invalidate the authority before the event so its report cannot commit.
    account_authority::Store::take(&lab.db, "fixture").unwrap();
    assert_eq!(
        peer.deliver(&link, c, &ended(2, "a"), 4),
        Err(Error::Account)
    );
    assert!(lab.state().sessions[SESSION].turn.is_some());
    drop(link);
    let lab = lab.reopen();
    let next = lab.line();
    let c = open(&next, &peer, "second", vec![worker(2)]);
    assert!(lab.state().sessions[SESSION].turn.is_none());
    peer.deliver(&next, c, &ended(2, "a"), 5).unwrap();
    let b = lab.effect("b", Action::Prompt("u".into()));
    unknown(run(next.write(&b, "u")));
    assert_eq!(peer.commands().len(), 2);
}
/// What arrives between the claim and the first byte decides whether the
/// prompt leaves. Never is it refused and sent, or sent after an outcome.
#[test]
#[ignore = "staged Pack"]
fn what_arrives_before_the_first_byte_decides() {
    let status = |s: &str| json!({"event":"status","state":s});
    let update = |u: Value| json!({"event":"update","update":u});
    let snapshot = |change: &dyn Fn(&mut Value)| {
        let mut w = worker(0);
        change(&mut w);
        frame(json!({"type":"snapshot","worker":w}))
    };
    let options = json!([{"id":"model","currentValue":"m"}]);
    let question = json!({"event":"permission_request","request_id":"q","tool_call":{"title":"x"},
        "options":[{"optionId":"yes","name":"yes","kind":"allow_once"}]});
    let unhanded = frame(
        json!({"type":"command_ack","session_id":SESSION,"command_id":"a","accepted":false,
        "reason":"unhanded: Machine is busy; retry shortly"}),
    );
    let usage = json!({"event":"context_usage","used":1,"size":2});
    for (name, sent, raws) in [
        // It only reports its state.
        ("status", true, vec![event(1, status("running"))]),
        (
            "thread",
            true,
            vec![event(
                1,
                json!({"event":"agent_session_id","agent_session_id":"t"}),
            )],
        ),
        ("usage", true, vec![event(1, usage.clone())]),
        (
            "error",
            true,
            vec![event(1, json!({"event":"error","message":"boom"}))],
        ),
        ("equal snapshot", true, vec![snap("w", 1, "running")]),
        (
            "background",
            true,
            vec![event(
                1,
                update(json!({"sessionUpdate":"cowboy_background_tasks","count":1})),
            )],
        ),
        (
            "cycle",
            true,
            vec![event(
                1,
                update(json!({"sessionUpdate":"cowboy_native_cycle","cycleId":"c"})),
            )],
        ),
        (
            "answered question",
            true,
            vec![
                event(1, question.clone()),
                event(2, json!({"event":"permission_resolved","request_id":"q"})),
            ],
        ),
        ("late end", true, vec![ended(1, "old")]),
        // It is not ready for a prompt any more.
        ("busy", false, vec![event(1, status("busy"))]),
        ("draining", false, vec![event(1, status("draining"))]),
        ("exited", false, vec![event(1, status("exited"))]),
        ("question", false, vec![event(1, question)]),
        (
            "options",
            false,
            vec![event(
                1,
                json!({"event":"config_options","options":options.clone()}),
            )],
        ),
        (
            "options in a snapshot",
            false,
            vec![snapshot(&|w| w["config_options"] = options.clone())],
        ),
        (
            "another worker",
            false,
            vec![snapshot(&|w| w["worker_epoch"] = json!("w2"))],
        ),
        // The session waits for a review.
        (
            "foreign refusal",
            false,
            vec![event(
                1,
                json!({"event":"command_rejected","command_id":"nobody","message":"x"}),
            )],
        ),
        (
            "own turn that ended",
            false,
            vec![started(1, "own"), ended(2, "own")],
        ),
        // This very attempt has an outcome.
        (
            "undelivered",
            false,
            vec![event(
                1,
                json!({"event":"undelivered_prompt","command_id":"a","content":[],"error":"e"}),
            )],
        ),
        ("its own turn", false, vec![started(1, "a"), ended(2, "a")]),
        (
            "refused before it was sent",
            false,
            vec![unhanded, event(1, usage.clone())],
        ),
        // Something is missing. It may be any of the above.
        ("gap", false, vec![event(3, usage)]),
    ] {
        let (lab, link) = setup(true);
        let peer = lab.peer();
        let c = open(&link, &peer, "first", vec![worker(0)]);
        let a = lab.effect("a", Action::Prompt("t".into()));
        peer.stall_after(0);
        let out = run(async {
            let mut write = std::pin::pin!(link.write(&a, "t"));
            std::future::poll_fn(|cx| {
                assert!(write.as_mut().poll(cx).is_pending());
                std::task::Poll::Ready(())
            })
            .await;
            for raw in &raws {
                // Some of these end the line of this session.
                let _ = peer.deliver(&link, c, raw, 3);
            }
            peer.resume();
            write.await
        });
        let prompts = peer.commands();
        let prompts = prompts.iter().filter(|c| c["command"] == "prompt").count();
        assert_eq!(prompts, usize::from(sent), "{name}: {out:?}");
        match lab.receipt("a") {
            None => assert!(sent, "{name}: {out:?}"),
            // The worker told of this turn itself, and that stays.
            Some(Outcome::Written(_)) => assert_eq!(name, "its own turn"),
            found => assert!(
                !sent && matches!(found, Some(Outcome::NotWritten(_))),
                "{name}: {found:?}"
            ),
        }
    }
}
#[test]
#[ignore = "staged Pack"]
fn t2_event_and_snapshot_before_first_byte() {
    // What only reports the state of the worker does not take the prompt back.
    for (raw, sent) in [
        (
            event(1, json!({"event":"context_usage","used":1,"size":2})),
            true,
        ),
        (snap("w", 1, "running"), true),
        (snap("w", 1, "crashed"), false),
        (started(1, "own"), false),
    ] {
        let (lab, link) = setup(true);
        let peer = lab.peer();
        let c = open(&link, &peer, "first", vec![worker(0)]);
        let a = lab.effect("a", Action::Prompt("t".into()));
        peer.stall_after(0);
        let out = run(async {
            let mut write = std::pin::pin!(link.write(&a, "t"));
            std::future::poll_fn(|cx| {
                assert!(write.as_mut().poll(cx).is_pending());
                std::task::Poll::Ready(())
            })
            .await;
            peer.deliver(&link, c, &raw, 3).unwrap();
            peer.resume();
            write.await
        });
        if sent {
            unknown(out);
        } else {
            assert!(matches!(out, Outcome::NotWritten(_)));
            assert_eq!(peer.bytes(), 0);
        }
        assert_eq!(peer.commands().len(), usize::from(sent), "{raw}");
        peer.deliver(&link, c, &frame(json!({"type":"heartbeat"})), 5)
            .unwrap();
    }
}
#[test]
#[ignore = "staged Pack"]
fn t3_t6_killed_worker_and_placeholder() {
    for via_event in [false, true] {
        let (lab, link) = setup(true);
        let peer = lab.peer();
        let c = open(&link, &peer, "first", vec![worker(0)]);
        let raw = if via_event {
            event(1, json!({"event":"status","state":"exited"}))
        } else {
            snap("w", 1, "exited")
        };
        peer.deliver(&link, c, &raw, 3).unwrap();
        if !via_event {
            assert!(link.bind(next_epoch()).is_err());
            link.confirm_gone(&session(SESSION, Some("w"))).unwrap();
        }
        assert!(lab.state().sessions[SESSION].start.is_none());
        link.disconnect(c).unwrap();
        link.bind(next_epoch()).unwrap();
        let mut w = worker(0);
        w["worker_epoch"] = json!("broker-n-a");
        w["last_runtime_seq"] = json!(0);
        w["state"] = json!("crashed");
        open(&link, &peer, "again", vec![w]);
        let a = lab.effect("again", Action::Start);
        unknown(run(link.start(&a)));
        assert_eq!(peer.commands().len(), 1);
    }
}
#[test]
#[ignore = "staged Pack"]
fn t4_u1_two_stops_even_if_ack_is_lost() {
    for lose in [false, true] {
        let (lab, link) = setup(true);
        let peer = lab.peer();
        let mut c = open(&link, &peer, "first", vec![worker(0)]);
        for (n, id) in [(1, "a"), (3, "b")] {
            let a = lab.effect(id, Action::Prompt("t".into()));
            unknown(run(link.write(&a, "t")));
            peer.deliver(&link, c, &started(n, id), 3).unwrap();
            let stop = lab.effect(&format!("stop-{id}"), Action::Cancel);
            unknown(run(link.stop(&stop)));
            if lose && n == 1 {
                link.disconnect(c).unwrap();
                c = open(&link, &peer, "again", vec![worker(2)]);
            } else {
                peer.deliver(&link, c, &ack(&stop.attempt_id, true), 4)
                    .unwrap();
                written(lab.receipt(&stop.attempt_id).unwrap());
            }
            peer.deliver(&link, c, &ended(n + 1, id), 5).unwrap();
        }
        assert_eq!(
            peer.commands()
                .iter()
                .filter(|v| v["command"] == "cancel_turn")
                .count(),
            2
        );
    }
}
#[test]
#[ignore = "staged Pack"]
fn t5_review_failed_launch() {
    let (lab, link) = setup(false);
    let peer = lab.peer();
    let c = open(&link, &peer, "first", vec![]);
    let a = lab.effect("s1", Action::Start);
    unknown(run(link.start(&a)));
    peer.deliver(&link, c, &ack("ensure:n-a", false), 3)
        .unwrap();
    link.confirm_review(&a).unwrap();
    let b = lab.effect("s2", Action::Start);
    unknown(run(link.start(&b)));
    assert_eq!(peer.commands().len(), 2);
}
#[test]
#[ignore = "staged Pack"]
fn u2_u3_replay_before_rebinding_even_after_restart() {
    for restart in [false, true] {
        let (lab, link) = setup(true);
        let peer = lab.peer();
        let c = open(&link, &peer, "first", vec![worker(0)]);
        let a = lab.effect("a", Action::Prompt("t".into()));
        unknown(run(link.write(&a, "t")));
        peer.deliver(&link, c, &snap("w", 3, "exited"), 3).unwrap();
        link.confirm_gone(&session(SESSION, Some("w"))).unwrap();
        let (lab, link, c) = if restart {
            drop(link);
            let lab = lab.reopen();
            let link = lab.line();
            assert!(link.bind(next_epoch()).is_err());
            let c = open(&link, &peer, "reopen", vec![worker(1)]);
            (lab, link, c)
        } else {
            (lab, link, c)
        };
        assert!(link.bind(next_epoch()).is_err());
        peer.deliver(&link, c, &started(1, "a"), 4).unwrap();
        assert!(link.bind(next_epoch()).is_err());
        peer.deliver(&link, c, &ended(2, "a"), 5).unwrap();
        written(run(link.lookup("a")));
        assert!(lab.state().sessions[SESSION].turn.is_none());
        link.bind(next_epoch()).unwrap();
    }
}
#[test]
#[ignore = "staged Pack"]
fn u4_u5_u6_review_before_or_after_rebinding_or_proven_turn() {
    for mode in 4..=6 {
        let (lab, link) = setup(true);
        let peer = lab.peer();
        let c = open(&link, &peer, "first", vec![worker(0)]);
        let a = lab.effect("a", Action::Prompt("t".into()));
        unknown(run(link.write(&a, "t")));
        if mode == 6 {
            peer.deliver(&link, c, &started(1, "a"), 3).unwrap();
            let stop = lab.effect("stop-a", Action::Cancel);
            unknown(run(link.stop(&stop)));
        }
        peer.deliver(
            &link,
            c,
            &snap("w", if mode == 6 { 2 } else { 1 }, "exited"),
            4,
        )
        .unwrap();
        link.confirm_gone(&session(SESSION, Some("w"))).unwrap();
        if mode == 4 {
            link.confirm_review(&a).unwrap();
        }
        link.bind(next_epoch()).unwrap();
        if mode == 5 {
            link.confirm_review(&a).unwrap();
        }
        assert!(lab.state().sessions[SESSION].turn.is_none());
        let s = lab.effect("again", Action::Start);
        unknown(run(link.start(&s)));
        assert_eq!(
            peer.commands()
                .iter()
                .filter(|v| v["command"] == "ensure_session")
                .count(),
            1
        );
    }
}

#[test]
#[ignore = "staged Pack"]
fn stored_start_proves_the_prompt_after_reopening() {
    let (lab, link) = setup(true);
    let a = lab.effect("a", Action::Prompt("t".into()));
    let peer = lab.peer();
    open(&link, &peer, "online", vec![worker(0)]);
    unknown(run(link.write(&a, "t")));
    let raw = started(1, "a");
    Joined::receive(
        &lab.db,
        &machine_link::Source {
            session: SESSION,
            epoch: "w",
            position: 2,
            raw: &raw,
            event: None,
        },
    )
    .unwrap();
    drop(link);
    let lab = lab.reopen();
    unknown(lab.receipt("a").unwrap());
    for n in 1..=2 {
        run(lab.service.follow(SESSION, "w", n)).unwrap();
        written(lab.receipt("a").unwrap());
    }
    let count=lab.db.items(ACTOR,0,32).unwrap().iter().filter(|row|matches!(&row.item.input,a::Input::EffectResult(r) if r.attempt_id=="a" && matches!(r.outcome,Outcome::Written(_)))).count();
    assert_eq!(count, 1);
    assert_eq!(peer.commands().len(), 1);
}

#[test]
#[ignore = "staged Pack"]
fn missing_worker_leaves_a_prompt_unclaimed() {
    let (lab, link) = setup(true);
    let peer = lab.peer();
    open(&link, &peer, "empty", vec![]);
    let a = lab.effect("a", Action::Prompt("t".into()));
    let out = run(lab.service.reserve(SESSION).unwrap().unwrap().send(&link)).unwrap();
    assert!(matches!(&out,Outcome::NotWritten(n) if n.proof=="waiting-worker"));
    lab.service.record_result(&a, &out).unwrap();
    assert!(lab.db.attempt("a").unwrap().is_none());
    assert!(peer.commands().is_empty());
}

#[test]
#[ignore = "staged Pack"]
fn explicit_disconnect_before_first_byte_is_not_a_possible_write() {
    let (lab, link) = setup(true);
    let peer = lab.peer();
    let c = open(&link, &peer, "first", vec![worker(0)]);
    let a = lab.effect("a", Action::Prompt("t".into()));
    peer.stall_after(0);
    let out = run(async {
        let mut write = std::pin::pin!(link.write(&a, "t"));
        std::future::poll_fn(|cx| {
            assert!(write.as_mut().poll(cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        link.disconnect(c).unwrap();
        write.await
    });
    assert!(matches!(out, Outcome::NotWritten(_)));
    assert_eq!(peer.bytes(), 0);
    assert!(matches!(lab.receipt("a"), Some(Outcome::NotWritten(_))));
}

#[test]
#[ignore = "staged Pack"]
fn lost_ack_still_blocks_a_second_stop_of_the_same_turn() {
    // Only an explicit person command can repeat a Stop. Exercise the
    // non-person path with a real agent principal on every command.
    let (lab, link) = setup_as(true, true);
    let peer = lab.peer();
    let c = open(&link, &peer, "first", vec![worker(0)]);
    let a = lab.effect_as("a", Action::Prompt("t".into()), true);
    unknown(run(link.write(&a, "t")));
    peer.deliver(&link, c, &started(1, "a"), 3).unwrap();
    let stop = lab.effect_as("stop-a", Action::Cancel, true);
    unknown(run(link.stop(&stop)));
    link.disconnect(c).unwrap();
    open(&link, &peer, "again", vec![worker(1)]);
    let second = lab.effect_as("stop-a-again", Action::Cancel, true);
    let outcome = run(link.stop(&second));
    assert!(
        matches!(&outcome,Outcome::NotWritten(n) if n.proof=="waiting-attempt"),
        "{outcome:?} commands {:?}",
        peer.commands()
    );
    assert!(lab.db.attempt(&second.attempt_id).unwrap().is_none());
    assert_eq!(peer.commands().len(), 2);
}

async fn until(mut test: impl FnMut() -> bool) {
    tokio::time::timeout(std::time::Duration::from_secs(4), async {
        while !test() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("dispatch did not progress");
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn continuous_dispatch_after_reconnect() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("journal");
    let witness = root.path().join("witness");
    let db = Journal::create(&path, &witness)?;
    Joined::install_events(&db)?;
    let cat = catalog().await?;
    let service = fixture_service(db.clone(), cat.clone(), "fixture".into());
    let store = Store::default();
    let link = Link::new(
        "node".into(),
        account::adapter(db.clone(), service.clone(), store.clone()),
        store.clone(),
    );
    let peer = Machine::new(&store, None);
    link.enroll(enrollment()).unwrap();
    link.bind(session(SESSION, None)).unwrap();
    let create = json!({"tag":"create","provider":"fixture","session":SESSION,"operation":"one","first":"first"});
    call(&service, create.clone()).await?;
    let first = service
        .reserve(SESSION)?
        .unwrap()
        .request()
        .attempt
        .attempt_id
        .clone();
    let (stop, rx) = tokio::sync::watch::channel(false);
    let drive = service.dispatch_until(&link, rx);
    let input = async {
        tokio::task::yield_now().await;
        assert!(service.reserve(SESSION)?.is_some());
        assert!(peer.commands().is_empty());
        assert!(db.attempt(&first)?.is_none());
        let c = open(&link, &peer, "one", vec![]);
        service.wake_dispatch();
        until(|| !peer.commands().is_empty()).await;
        link.bind(session(SESSION, Some("w"))).unwrap();
        peer.deliver(&link, c, &snap("w", 0, "running"), 3).unwrap();
        peer.deliver(
            &link,
            c,
            &event(0, json!({"event":"status","state":"running"})),
            4,
        )
        .unwrap();
        until(|| peer.commands().len() >= 2).await;
        assert_eq!(peer.commands().len(), 2);
        let id: String = db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT attempt FROM service_ops WHERE session=? AND id='command:one'",
                [SESSION],
                |r| r.get(0),
            )?)
        })?;
        link.disconnect(c).unwrap();
        stop.send(true)?;
        Ok::<_, anyhow::Error>(id)
    };
    let ((), id) = tokio::try_join!(drive, input)?;
    drop(link);
    drop(service);
    drop(db);
    let db = Journal::open(&path, &witness)?;
    let service = fixture_service(db.clone(), cat, "fixture".into());
    let link = Link::new(
        "node".into(),
        account::adapter(db.clone(), service.clone(), store.clone()),
        store.clone(),
    );
    let c = open(&link, &peer, "two", vec![worker(1)]);
    let (stop, rx) = tokio::sync::watch::channel(false);
    let input = async {
        peer.deliver(&link, c, &started(1, &id), 4).unwrap();
        peer.deliver(&link, c, &ended(2, &id), 5).unwrap();
        until(|| {
            db.read_with(|tx| Ok(transcript::Stream::new(SESSION, "w")?.position(tx)?.through == 3))
                .unwrap()
        })
        .await;
        call(&service, create).await?;
        assert_eq!(
            history(&service).await?["items"].as_array().unwrap().len(),
            1
        );
        assert_eq!(peer.commands().len(), 2);
        let replayed = peer.commands();
        call(
            &service,
            json!({"tag":"prompt","operation":"two","session":SESSION,"text":"second"}),
        )
        .await?;
        until(|| peer.commands().len() >= 3).await;
        assert_eq!(&peer.commands()[..2], replayed.as_slice());
        assert_eq!(peer.commands().len(), 3);
        assert!(peer.commands()[2].to_string().contains("second"));
        stop.send(true)?;
        Ok::<_, anyhow::Error>(())
    };
    tokio::try_join!(service.dispatch_until(&link, rx), input)?;
    Ok(())
}

fn report(a: &Attempt, what: account_authority::Reported) -> machine_link::PendingReport {
    (
        "fixture".into(),
        account_authority::Report {
            session: a.session.clone(),
            id: a.attempt_id.clone(),
            number: a.number,
            what,
        },
    )
}

#[test]
#[ignore = "staged Pack"]
fn repeated_refusal_does_not_report_again() {
    let (lab, link) = setup(true);
    let peer = lab.peer();
    let c = open(&link, &peer, "first", vec![worker(0)]);
    let a = lab.effect("a", Action::Prompt("t".into()));
    unknown(run(link.write(&a, "t")));
    let raw = ack("a", false).replace(
        "provider package missing",
        "unhanded: machine floor refused",
    );
    peer.deliver(&link, c, &raw, 3).unwrap();
    let outcome = lab.receipt("a").unwrap();
    assert!(matches!(outcome, Outcome::NotWritten(_)));
    drop(link);
    let mut adapter = account::adapter(lab.db.clone(), lab.service.clone(), lab.store.clone());
    assert!(adapter.pending_report().unwrap().is_none());
    adapter
        .settle(
            &a,
            &outcome,
            &raw,
            Some(report(&a, account_authority::Reported::NotWritten)),
        )
        .unwrap();
    assert!(adapter.pending_report().unwrap().is_none());
}

#[test]
#[ignore = "staged Pack"]
fn recovered_claim_waits_for_evidence_and_repeated_start_is_inert() {
    let (lab, link) = setup(true);
    let peer = lab.peer();
    open(&link, &peer, "first", vec![worker(0)]);
    let a = lab.effect("a", Action::Prompt("t".into()));
    unknown(run(link.write(&a, "t")));
    assert!(lab.receipt("a").is_none());
    drop(link);
    let lab = lab.reopen();
    unknown(lab.receipt("a").unwrap());
    let adapter = account::adapter(lab.db.clone(), lab.service.clone(), lab.store.clone());
    let prior = adapter.view(SESSION).unwrap().unwrap();
    unknown(adapter.receipt("a").unwrap().unwrap().outcome);
    let link = Link::new("node".into(), adapter, lab.store.clone());
    let c = open(&link, &peer, "again", vec![worker(0)]);
    unknown(run(link.write(&a, "t")));
    assert_eq!(peer.commands().len(), 1);
    let raw = started(1, "a");
    peer.deliver(&link, c, &raw, 3).unwrap();
    written(lab.receipt("a").unwrap());
    drop(link);
    let mut adapter = account::adapter(lab.db.clone(), lab.service.clone(), lab.store.clone());
    let next = adapter.view(SESSION).unwrap().unwrap();
    assert!(adapter.pending_report().unwrap().is_none());
    adapter
        .commit_with(
            machine_link::Source {
                session: SESSION,
                epoch: "w",
                position: 2,
                raw: &raw,
                event: Some(&machine_wire::RuntimeEvent::TurnStarted {
                    turn_id: "a".into(),
                    command_id: "a".into(),
                }),
            },
            &prior,
            &next,
            Some(&a),
            Some(report(&a, account_authority::Reported::Began)),
        )
        .unwrap();
    assert!(adapter.pending_report().unwrap().is_none());
    assert!(adapter.view(SESSION).unwrap().unwrap() == next);
}

fn claimed_start() -> (Lab, Attempt) {
    let (lab, link) = setup(false);
    let a = lab.effect("start", Action::Start);
    let mut adapter = account::adapter(lab.db.clone(), lab.service.clone(), lab.store.clone());
    let view = adapter.view(SESSION).unwrap().unwrap();
    let candidate = lab.service.reserve(SESSION).unwrap().unwrap();
    drop(adapter.claim(candidate.request(), &view).unwrap());
    drop(link);
    (lab, a)
}

#[test]
#[ignore = "staged Pack"]
fn repeated_settle_after_report_drain_does_not_enqueue_again() {
    let (lab, a) = claimed_start();
    let mut adapter = account::adapter(lab.db.clone(), lab.service.clone(), lab.store.clone());
    let result = Outcome::NotWritten(a::NotWritten {
        tag: a::NotWrittenTag::NotWritten,
        proof: "refused".into(),
    });
    let report = report(&a, account_authority::Reported::NotWritten);
    adapter
        .settle(&a, &result, "refused", Some(report.clone()))
        .unwrap();
    assert_eq!(adapter.pending_report().unwrap(), Some(report.clone()));
    adapter.reported(&report).unwrap();
    assert!(adapter.pending_report().unwrap().is_none());
    adapter
        .settle(&a, &result, "refused", Some(report.clone()))
        .unwrap();
    assert_eq!(adapter.pending_report().unwrap(), None);
    drop(adapter);
    let lab = lab.reopen();
    let mut adapter = account::adapter(lab.db.clone(), lab.service.clone(), lab.store.clone());
    adapter
        .settle(&a, &result, "refused", Some(report))
        .unwrap();
    assert_eq!(adapter.pending_report().unwrap(), None);
}

#[test]
#[ignore = "staged Pack"]
fn recovered_unknown_without_a_callback_still_blocks_a_second_start() {
    let (lab, a) = claimed_start();
    let lab = lab.reopen();
    let adapter = account::adapter(lab.db.clone(), lab.service.clone(), lab.store.clone());
    unknown(adapter.receipt(&a.attempt_id).unwrap().unwrap().outcome);
    assert!(adapter.pending_report().unwrap().is_none());
    assert!(lab.service.reserve(SESSION).unwrap().is_none());
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn bb_cold_resume_requires_fresh_admission() -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
    Joined::install_events(&db)?;
    let s = fixture_service(db.clone(), catalog_for("codex").await?, "fixture".into())
        .with_login_generation(|| Some(1));
    let held = s.clone().with_admission(|_| service::join::StartGate::Held);
    call(&held,json!({"tag":"create","provider":"codex","session":SESSION,"operation":"one","first":"first"})).await?;
    assert!(held.reserve(SESSION)?.is_none());
    let resume = json!({"tag":"resume","session":SESSION,"operation":"resume"});
    call(&s, resume.clone()).await?;
    call(&s, resume).await?;
    let store = Store::default();
    let link = Link::new(
        "node".into(),
        account::adapter(db.clone(), s.clone(), store.clone()),
        store.clone(),
    );
    let peer = Machine::new(&store, None);
    link.enroll(enrollment()).unwrap();
    link.bind(named(&store)).unwrap();
    let c = open(&link, &peer, "one", vec![]);
    let first = s.reserve(SESSION)?.unwrap();
    assert!(first.request().action == Action::Start);
    unknown(first.send(&link).await?);
    let refusal = ack("ensure:n-a", false).replace("provider package missing", MISSING);
    peer.deliver(&link, c, &refusal, 3).unwrap();
    s.recover(10).await?;
    call(
        &s,
        json!({"tag":"resume","session":SESSION,"operation":"again"}),
    )
    .await?;
    let second = s.reserve(SESSION)?.unwrap();
    assert!(second.request().action == Action::Start);
    assert_eq!(second.request().attempt.epoch, 2);
    let mut next = named(&store);
    next.epoch = 2;
    link.bind(next).unwrap();
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn bb_person_ends_one_unknown_worker() -> Result<()> {
    for (prompt, dismissed) in [(true, false), (false, false), (true, true)] {
        let root = tempfile::tempdir()?;
        let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
        Joined::install_events(&db)?;
        let plugins = catalog().await?;
        let mut s = fixture_service(db.clone(), plugins.clone(), "fixture".into());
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
        let start = s.reserve(SESSION)?.unwrap();
        let mut id = start.request().attempt.attempt_id.clone();
        unknown(start.send(&link).await?);
        link.bind(session(SESSION, Some("w"))).unwrap();
        peer.deliver(&link, c, &snap("w", 0, "running"), 3).unwrap();
        if prompt {
            peer.deliver(
                &link,
                c,
                &event(0, json!({"event":"status","state":"running"})),
                4,
            )
            .unwrap();
            s.recover(5).await?;
            let p = s.reserve(SESSION)?.unwrap();
            id = p.request().attempt.attempt_id.clone();
            unknown(p.send(&link).await?);
        }
        s.recover(10).await?;
        if dismissed {
            peer.deliver(&link, c, &started(1, &id), 5).unwrap();
            s.recover(11).await?;
            peer.deliver(&link, c, &ended(2, &id), 6).unwrap();
            super::aside::broken(&plugins, "{unexpected:'answer'}").await?;
            assert!(s.follow(SESSION, "w", 12).await.is_err());
            let held = history(&s).await?["summary"]["issue"]["input_id"].clone();
            call(
                &s,
                json!({"tag":"dismiss","session":SESSION,"operation":"dismiss","input_id":held}),
            )
            .await?;
            s = fixture_service(db.clone(), catalog().await?, "fixture".into());
        }
        let end = json!({"tag":"end_worker","operation":"end","session":SESSION,"attempt_id":id});
        assert!(
            s.execute(
                Caller::AgentSession {
                    session: "creator".into()
                },
                serde_json::from_value(end.clone())?
            )
            .await
            .is_err()
        );
        let mut wrong = end.clone();
        wrong["attempt_id"] = json!("another");
        assert!(
            s.execute(
                Caller::Person {
                    subject: "reader".into()
                },
                serde_json::from_value(wrong)?
            )
            .await
            .is_err()
        );
        call(&s, end.clone()).await?;
        call(&s, end.clone()).await?;
        let control = s.reserve(SESSION)?.unwrap();
        assert!(control.request().action == Action::Hibernate);
        unknown(control.send(&link).await?);
        assert_eq!(
            peer.commands().last().unwrap()["command"],
            "hibernate_session"
        );
        assert!(s.reserve(SESSION)?.is_none());
        let resume = json!({"tag":"resume","session":SESSION,"operation":"resume"});
        use service::http::Backend as _;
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
        peer.deliver(
            &link,
            c,
            &event(
                if dismissed { 3 } else { u64::from(prompt) },
                json!({"event":"status","state":"exited"}),
            ),
            6,
        )
        .unwrap();
        s.recover(20).await?;
        call(&s, resume).await?;
        let fresh = s.reserve(SESSION)?.unwrap();
        assert!(fresh.request().action == Action::Start);
        assert_eq!(fresh.request().attempt.epoch, 2);
        link.bind(next_epoch()).unwrap();
        call(&s, end).await?;
        assert!(s.reserve(SESSION)?.unwrap().request().action == Action::Start);
        let sent = peer.commands().len();
        let verdict = fresh.send(&link).await?;
        assert!(
            matches!(verdict, Outcome::Unknown(_)),
            "prompt={prompt} dismissed={dismissed} {verdict:?}"
        );
        assert_eq!(peer.commands().len(), sent + 1);
        assert_eq!(
            peer.commands()
                .iter()
                .filter(|v| v["command"] == "hibernate_session")
                .count(),
            1
        );
    }
    Ok(())
}

#[path = "obsolete.rs"]
mod obsolete;

#[path = "controls.rs"]
mod controls;

#[test]
#[ignore = "staged Pack"]
fn released_crash_survives_inventory_and_restart() {
    for (provider, detail) in [
        ("claude-code", "failed before readiness"),
        (
            "codex",
            r#"Internal error: {"codexErrorInfo":"usageLimitExceeded"}"#,
        ),
        (
            "antigravity",
            r#"antigravity_backend_refusal:verification_required: {"cowboy":{"antigravity_backend":{"class":"verification_required"}}}"#,
        ),
    ] {
        let (lab, _) = claimed_start();
        let mut adapter = account::adapter(lab.db.clone(), lab.service.clone(), lab.store.clone());
        let prior = adapter.view(SESSION).unwrap().unwrap();
        let mut v = prior.clone();
        v.binding.launch.provider = provider.into();
        adapter.bind(&v, Some(&prior), None).unwrap();
        let authority = adapter.authority();
        let link = Link::new("node".into(), adapter, lab.store.clone());
        let peer = lab.peer();
        let mut w = worker(0);
        w["launch"] = json!(v.binding.launch);
        w["worker_epoch"] = json!("broker-n-a");
        w["state"] = json!("crashed");
        w["last_runtime_seq"] = json!(0);
        w["exit_detail"] = json!(detail);
        let c = open(&link, &peer, "first", vec![w.clone()]);
        let release = || {
            let holds = lab.state().holds;
            assert_eq!(holds.len(), 1, "{provider}");
            authority
                .release("fixture", holds[0].id, account_authority::By::Person)
                .unwrap();
            assert!(lab.state().holds.is_empty());
        };
        release();
        link.disconnect(c).unwrap();
        let c = open(&link, &peer, "again", vec![w.clone()]);
        assert!(
            lab.state().holds.is_empty(),
            "old inventory held {provider} again"
        );
        link.disconnect(c).unwrap();
        drop(link);
        drop(authority);
        let lab = lab.reopen();
        let adapter = account::adapter(lab.db.clone(), lab.service.clone(), lab.store.clone());
        let authority = adapter.authority();
        let link = Link::new("node".into(), adapter, lab.store.clone());
        let c = open(&link, &peer, "restart", vec![w.clone()]);
        assert!(
            lab.state().holds.is_empty(),
            "old inventory held {provider} after restart"
        );
        w["exit_detail"] = json!(format!("acp connection: {detail}"));
        peer.deliver(&link, c, &frame(json!({"type":"snapshot","worker":w})), 3)
            .unwrap();
        let holds = lab.state().holds;
        assert_eq!(holds.len(), 1, "new crash {provider}");
        authority
            .release("fixture", holds[0].id, account_authority::By::Person)
            .unwrap();
        w["worker_epoch"] = json!("another-worker");
        peer.deliver(&link, c, &frame(json!({"type":"snapshot","worker":w})), 4)
            .unwrap();
        let holds = lab.state().holds;
        assert_eq!(holds.len(), 1, "new worker {provider}");
        authority
            .release("fixture", holds[0].id, account_authority::By::Person)
            .unwrap();
        // The broker repeats the words of a worker that is gone.
        w["exit_detail"] = json!(format!("{detail} "));
        peer.deliver(&link, c, &frame(json!({"type":"snapshot","worker":w})), 5)
            .unwrap();
        let holds = lab.state().holds;
        assert_eq!(holds.len(), 1, "other words {provider}");
        authority
            .release("fixture", holds[0].id, account_authority::By::Person)
            .unwrap();
        w["worker_epoch"] = json!("broker-n-a");
        peer.deliver(&link, c, &frame(json!({"type":"snapshot","worker":w})), 6)
            .unwrap();
        assert!(lab.state().holds.is_empty(), "same crash twice {provider}");
        link.disconnect(c).unwrap();
        drop(link);

        // A later start may fail with the same broker name and same text.
        let mut adapter = account::adapter(lab.db.clone(), lab.service.clone(), lab.store.clone());
        let prior = adapter.view(SESSION).unwrap().unwrap();
        let mut next = prior.clone();
        next.binding.epoch += 1;
        adapter.bind(&next, Some(&prior), None).unwrap();
        w["worker_epoch"] = json!("broker-n-a");
        w["exit_detail"] = json!(detail);
        let link = Link::new("node".into(), adapter, lab.store.clone());
        open(&link, &peer, "new-start", vec![w]);
        assert_eq!(lab.state().holds.len(), 1, "new start {provider}");
        assert!(peer.commands().is_empty());
    }
}
