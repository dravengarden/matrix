#![allow(clippy::disallowed_methods)]
use actor_contract::{AnswerPermission, AnswerPermissionTag, Attempt, Outcome, WorkerLink};
use machine_fake::{Edge, Machine, Store};
use machine_link::{Action, Challenge, Connection, Error, Ledger, Link, Request, Session};
use machine_wire::{MachineEnrollRequest, StartSession};
use serde_json::{Value, json};
fn run<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(future)
}
fn session(id: &str, worker: Option<&str>) -> Session {
    Session {
        account: "fixture".into(),
        epoch: 2,
        worker: worker.map(Into::into),
        launch: StartSession {
            session_id: id.into(),
            provider: "fixture".into(),
            provider_version: "1".into(),
            provider_generation_digest: "digest".into(),
            generation: "build".into(),
            cwd: "/".into(),
            ..Default::default()
        },
    }
}
fn commit(store: &Store, id: &str, action: Action) -> Attempt {
    let attempt = Attempt {
        number: 0,
        attempt_id: id.into(),
        session: "n-a".into(),
        epoch: 2,
    };
    store.approve(Request { attempt, action })
}
fn enrollment() -> MachineEnrollRequest {
    MachineEnrollRequest {
        token: "ticket".into(),
        public_key: "public".into(),
        encryption_public_key: "box".into(),
    }
}
fn setup(worker: Option<&str>) -> (Store, Link<Store>) {
    let store = Store::default();
    let link = store.link();
    link.enroll(enrollment()).unwrap();
    link.bind(session("n-a", None)).unwrap();
    if worker.is_some() {
        let peer = Machine::new(&store, None);
        let c = open(&link, &peer, "setup", vec![]).unwrap();
        let a = commit(&store, "setup", Action::Start);
        unknown(run(link.start(&a)));
        assert_eq!(peer.commands().len(), 1);
        link.bind(session("n-a", worker)).unwrap();
        peer.deliver(
            &link,
            c,
            &frame(json!({"type":"snapshot","worker":self::worker(0)})),
            3,
        )
        .unwrap();
        peer.deliver(
            &link,
            c,
            &event(0, json!({"event":"status","state":"running"})),
            4,
        )
        .unwrap();
        link.disconnect(c).unwrap();
    }
    (store, link)
}
fn challenge(id: &str) -> Challenge {
    Challenge {
        id: id.into(),
        nonce: id.into(),
        expires_at_ms: 100,
    }
}
fn hello(id: &str) -> Value {
    json!({"type":"hello","hello":{
        "machine_id":"node","display_name":"test","platform":"linux","arch":"fixture",
        "connection_mode":"outbound_tls","min_protocol":1,"max_protocol":81,
        "components":[],"plugins":[],"workspace_identities":[],"workspaces":[],
        "capacity":{"max_sessions":2,"draining":false},
        "min_runtime_protocol":1,"max_runtime_protocol":13,"host_build":"test",
        "challenge_id":id,"challenge_signature":format!("fake-{id}"),"encryption_public_key":"box"
    }})
}
fn worker(seq: u64) -> Value {
    json!({"session_id":"n-a","worker_epoch":"w","generation":"build","launch":session("n-a",None).launch,"state":"running","last_runtime_seq":seq+1,
        "delivery_controls":{"version":1,"next_checkpoint":false},"pending_permissions":[],
        "agent_session_id":"native","background_tasks":0,"pending_prompt_count":0,"supports_current_turn":true,"drain_requested":false})
}
fn frame(inner: Value) -> String {
    json!({"type":"runtime","frame":inner}).to_string()
}
fn inventory(workers: Vec<Value>) -> String {
    frame(json!({"type":"welcome","protocol":13,"controller_epoch":1,"workers":workers}))
}
fn displayed(raw: &str) -> String {
    let mut v: Value = serde_json::from_str(raw).unwrap();
    v["frame"]
        .as_object_mut()
        .unwrap()
        .remove("runtime_seq")
        .unwrap();
    v.to_string()
}
fn event(seq: u64, event: Value) -> String {
    frame(
        json!({"type":"worker_event","session_id":"n-a","worker_epoch":"w","runtime_seq":seq+1,"event":event}),
    )
}
fn started(seq: u64, id: &str) -> String {
    event(
        seq,
        json!({"event":"turn_started","turn_id":id,"command_id":id}),
    )
}
fn ack(id: &str, accepted: bool) -> String {
    frame(
        json!({"type":"command_ack","command_id":id,"session_id":"n-a","accepted":accepted,"reason":"unhanded: machine floor refused"}),
    )
}
fn open(
    link: &Link<Store>,
    peer: &Machine,
    id: &str,
    workers: Vec<Value>,
) -> Result<Connection, Error> {
    let conn = link.connect(peer.clone(), challenge(id), 0)?;
    peer.deliver(link, conn, &hello(id).to_string(), 1)?;
    peer.deliver(link, conn, &inventory(workers), 2)?;
    Ok(conn)
}
/// Polls a write until the stalled line has taken `bytes`. The account may be
/// busy with a report of another thread at the first look.
async fn stalled<F: Future<Output = Outcome>>(
    mut write: std::pin::Pin<&mut F>,
    peer: &Machine,
    bytes: usize,
) {
    std::future::poll_fn(|cx| {
        assert!(write.as_mut().poll(cx).is_pending());
        if peer.bytes() >= bytes {
            return std::task::Poll::Ready(());
        }
        cx.waker().wake_by_ref();
        std::task::Poll::Pending
    })
    .await;
}
fn waiting(outcome: Outcome, expected: &str) {
    let Outcome::NotWritten(reason) = outcome else {
        panic!("expected waiting")
    };
    assert_eq!(reason.proof, expected);
}
fn unknown(outcome: Outcome) {
    assert!(matches!(outcome, Outcome::Unknown(_)), "{outcome:?}");
}
fn written(outcome: Outcome) {
    assert!(matches!(outcome, Outcome::Written(_)), "{outcome:?}");
}

#[test]
fn handshake_requires_identity_version_freshness_and_inventory() {
    let (store, link) = setup(Some("w"));
    assert!(link.enroll(enrollment()).is_err());
    for (index, (field, value)) in [
        ("max_protocol", json!(80)),
        ("machine_id", json!("foreign")),
        ("challenge_signature", json!("bad")),
        ("challenge_id", json!("late")),
    ]
    .into_iter()
    .enumerate()
    {
        let peer = Machine::new(&store, None);
        let id = index.to_string();
        let c = link.connect(peer.clone(), challenge(&id), 0).unwrap();
        let mut bad = hello(&id);
        bad["hello"][field] = value;
        assert!(peer.deliver(&link, c, &bad.to_string(), 1).is_err());
        assert!(!peer.sent().iter().any(|v| v["type"] == "welcome"));
    }
    let peer = Machine::new(&store, None);
    let c = link.connect(peer.clone(), challenge("expired"), 0).unwrap();
    assert!(
        peer.deliver(&link, c, &hello("expired").to_string(), 100)
            .is_err()
    );
    let c = link.connect(peer.clone(), challenge("ok"), 0).unwrap();
    peer.deliver(&link, c, &hello("ok").to_string(), 1).unwrap();
    let a = commit(&store, "a", Action::Prompt("hello".into()));
    waiting(run(link.write(&a, "hello")), "waiting-offline");
    assert!(peer.commands().is_empty());
    let welcome = peer
        .sent()
        .into_iter()
        .find(|v| v["type"] == "welcome")
        .unwrap();
    assert_eq!(welcome["desired_components"], json!([]));
    peer.deliver(&link, c, &inventory(vec![worker(0)]), 2)
        .unwrap();
    link.disconnect(c).unwrap();
    assert!(open(&link, &peer, "ok", vec![]).is_err());
}

#[test]
fn duplicate_start_and_lost_start_stay_unknown() {
    let (store, link) = setup(None);
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "a", vec![]).unwrap();
    let a = commit(&store, "start", Action::Start);
    unknown(run(link.start(&a)));
    unknown(run(link.start(&a)));
    peer.deliver(
        &link,
        c,
        &frame(json!({"type":"snapshot","worker":worker(0)})),
        3,
    )
    .unwrap();
    unknown(run(link.lookup("start")));
    let restarted = store.link();
    open(&restarted, &peer, "b", vec![]).unwrap();
    unknown(run(restarted.start(&a)));
    waiting(
        run(restarted.start(&commit(&store, "second", Action::Start))),
        "waiting-worker",
    );
    assert_eq!(peer.commands().len(), 1);
    assert_eq!(peer.commands()[0]["command"], "ensure_session");
}

#[test]
fn attempts_require_exact_committed_content_and_durable_consumption() {
    for fail in [None, Some(Edge::Before), Some(Edge::After)] {
        let (store, link) = setup(Some("w"));
        let peer = Machine::new(&store, None);
        open(&link, &peer, "a", vec![worker(0)]).unwrap();
        let a = commit(&store, "a", Action::Prompt("text".into()));
        let text = if let Some(edge) = fail {
            store.fail_commit(edge);
            "text"
        } else {
            "changed"
        };
        let outcome = run(link.write(&a, text));
        match fail {
            None => waiting(outcome, "invalid-request"),
            Some(Edge::Before) => waiting(outcome, "waiting-storage"),
            Some(Edge::After) => waiting(outcome, "a"),
        }
        assert!(peer.commands().is_empty());
        assert!(!store.leased());
        if fail == Some(Edge::After) {
            let restarted = store.link();
            open(&restarted, &peer, "b", vec![worker(0)]).unwrap();
            waiting(run(restarted.write(&a, text)), "a");
            assert!(peer.commands().is_empty());
        }
    }
}

#[test]
fn late_proof_is_scoped_to_one_attempt_and_epoch() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let old = open(&link, &peer, "one", vec![worker(0)]).unwrap();
    let a = commit(&store, "a", Action::Prompt("one".into()));
    unknown(run(link.write(&a, "one")));
    peer.deliver(&link, old, &ack("a", true), 3).unwrap();
    unknown(run(link.lookup("a")));
    link.disconnect(old).unwrap();
    let c = open(&link, &peer, "two", vec![worker(0)]).unwrap();
    assert_eq!(link.receive(old, &started(1, "a"), 4), Err(Error::Stale));
    unknown(run(link.lookup("a")));
    peer.deliver(&link, c, &ack("a", false), 5).unwrap();
    assert!(matches!(run(link.lookup("a")), Outcome::NotWritten(_)));
    let b = commit(&store, "b", Action::Prompt("two".into()));
    unknown(run(link.write(&b, "two")));
    peer.deliver(&link, c, &ack("a", false), 6).unwrap();
    unknown(run(link.lookup("b")));
    assert!(
        peer.deliver(
            &link,
            c,
            &started(1, "b").replace("\"w\"", "\"retired\""),
            7
        )
        .is_ok()
    );
    unknown(run(link.lookup("b")));
    let c = open(&link, &peer, "three", vec![worker(1)]).unwrap();
    peer.play(&link, c, &[&started(1, "b")], &[0, 0], 8)
        .unwrap();
    written(run(link.lookup("b")));
    unknown(run(link.write(&b, "different")));
    written(run(link.write(&b, "two")));
    assert_eq!(peer.commands().len(), 2);
    assert_eq!(run(link.follow("n-a", "1")).unwrap().events.len(), 1);
}

#[test]
fn gap_replays_from_committed_cursor_and_ack_follows_commit() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "a", vec![worker(0)]).unwrap();
    let a = commit(&store, "a", Action::Prompt("hello".into()));
    unknown(run(link.write(&a, "hello")));
    let first = event(1, json!({"event":"status","state":"running"}));
    let second = started(2, "a");
    peer.play(&link, c, &[&first, &second], &[1, 0], 3).unwrap();
    let sent = peer.sent();
    assert_eq!(sent[sent.len() - 2]["frame"]["after_runtime_seq"], 1);
    assert_eq!(sent.last().unwrap()["frame"]["runtime_seq"], 2);
    unknown(run(link.lookup("a")));
    store.fail_commit(Edge::Before);
    assert!(peer.deliver(&link, c, &second, 4).is_err());
    assert!(
        !peer
            .sent()
            .iter()
            .any(|v| v["frame"]["type"] == "ack" && v["frame"]["runtime_seq"] == 3)
    );
    unknown(run(link.lookup("a")));
    let c = open(&link, &peer, "b", vec![worker(2)]).unwrap();
    assert_eq!(peer.sent().last().unwrap()["frame"]["after_runtime_seq"], 2);
    peer.deliver(&link, c, &second, 5).unwrap();
    written(run(link.lookup("a")));
    assert_eq!(
        run(link.follow("n-a", "2")).unwrap().events[0].payload,
        displayed(&second)
    );
    assert_eq!(run(link.follow("n-a", "4")), Err(Error::Cursor));
}

fn permission(store: &Store) -> AnswerPermission {
    let attempt = commit(
        store,
        "permit",
        Action::Permission {
            answer: "answer".into(),
            request: "request".into(),
            option: "yes".into(),
        },
    );
    AnswerPermission {
        tag: AnswerPermissionTag::AnswerPermission,
        attempt,
        answer_id: "answer".into(),
        request_id: "request".into(),
        option_id: "yes".into(),
        answer: None,
    }
}

fn scenario(link: &Link<Store>, peer: &Machine, store: &Store) -> Result<(), Error> {
    let c = open(link, peer, "first", vec![worker(0)])?;
    let send = |text: &str| peer.deliver(link, c, text, 3);
    send(&json!({"type":"heartbeat","sent_at_ms":3}).to_string())?;
    send(&frame(json!({"type":"snapshot","worker":worker(0)})))?;
    let a = commit(store, "prompt", Action::Prompt("text".into()));
    unknown(run(link.write(&a, "text")));
    send(&ack("prompt", true))?;
    send(&started(1, "prompt"))?;
    send(&started(1, "prompt"))?;
    send(&event(
        2,
        json!({"event":"permission_request","request_id":"request","tool_call":{},"options":[]}),
    ))?;
    let answer = permission(store);
    unknown(run(link.answer(&answer)));
    unknown(run(link.answer(&answer)));
    send(&event(
        3,
        json!({"event":"permission_resolved","request_id":"request","option_id":"yes"}),
    ))?;
    let cancel = commit(store, "cancel", Action::Cancel);
    unknown(run(link.stop(&cancel)));
    send(&event(
        4,
        json!({"event":"turn_ended","turn_id":"prompt","stop_reason":"Cancelled"}),
    ))?;
    let sleep = commit(store, "sleep", Action::Hibernate);
    unknown(link.hibernate(&sleep));
    send(&ack("sleep", false))?;
    let stop = commit(store, "stop", Action::Hibernate);
    unknown(link.hibernate(&stop));
    send(&ack("stop", true))?;
    Ok(())
}

#[test]
fn every_frame_cut_preserves_one_write_and_only_committed_positions() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    scenario(&link, &peer, &store).unwrap();
    let commands = peer.commands();
    assert_eq!(
        commands
            .iter()
            .map(|v| v["command"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "prompt",
            "permission",
            "cancel_turn",
            "hibernate_session",
            "hibernate_session"
        ]
    );
    assert_eq!(commands[0]["expected_worker_epoch"], "w");
    assert_eq!(
        commands[2]["target"],
        json!({"worker_epoch":"w","turn_id":"prompt"})
    );
    written(run(link.lookup("prompt")));
    assert_eq!(run(link.follow("n-a", "1")).unwrap().events.len(), 4);
    for index in 1..=peer.frames().len() {
        for edge in [Edge::Before, Edge::After] {
            let (store, link) = setup(Some("w"));
            let cut = Machine::new(&store, Some((index, edge)));
            let result = scenario(&link, &cut, &store);
            assert!(result.is_err(), "cut {index} {edge:?}");
            assert_eq!(
                cut.frames().len(),
                index - usize::from(edge == Edge::Before)
            );
            assert!(!store.leased());
            let restarted = store.link();
            let again = Machine::new(&store, None);
            let page = run(restarted.follow("n-a", "1")).unwrap();
            let count = page.events.len();
            let conn = open(&restarted, &again, "next", vec![worker(count as u64)]).unwrap();
            assert_eq!(
                again.sent().last().unwrap()["frame"]["after_runtime_seq"],
                count + 1
            );

            for command in cut.commands() {
                let id = command["command_id"].as_str().unwrap();
                assert_eq!(
                    cut.commands()
                        .iter()
                        .filter(|v| v["command_id"] == id)
                        .count(),
                    1
                );
                assert!(store.receipt(id).unwrap().is_some());
            }
            let result = run(restarted.lookup("prompt"));
            if count == 0 {
                unknown(result);
            } else {
                written(result);
            }
            for id in ["prompt", "permit", "cancel", "sleep", "stop"] {
                if let Some(row) = store.receipt(id).unwrap() {
                    let req = row.request;
                    let outcome = match &req.action {
                        Action::Prompt(s) => run(restarted.write(&req.attempt, s)),
                        Action::Permission { .. } => run(restarted.answer(&permission(&store))),
                        Action::Cancel => run(restarted.stop(&req.attempt)),
                        Action::Hibernate => restarted.hibernate(&req.attempt),
                        Action::Aside { .. }
                        | Action::Steer { .. }
                        | Action::Wrap { .. }
                        | Action::Start
                        | Action::StopSession => {
                            unreachable!()
                        }
                    };
                    assert_eq!(outcome, row.outcome);
                }
            }
            assert!(again.commands().is_empty());
            restarted.disconnect(conn).unwrap();
        }
    }
}

#[test]
fn start_cut_before_or_after_delivery_never_causes_another_create() {
    for edge in [Edge::Before, Edge::After] {
        let (store, link) = setup(None);
        let peer = Machine::new(&store, Some((6, edge)));
        open(&link, &peer, "one", vec![]).unwrap();
        let a = commit(&store, "start", Action::Start);
        unknown(run(link.start(&a)));
        assert_eq!(peer.commands().len(), usize::from(edge == Edge::After));
        let next = store.link();
        let connected = Machine::new(&store, None);
        open(&next, &connected, "two", vec![]).unwrap();
        unknown(run(next.start(&a)));
        assert!(connected.commands().is_empty());
    }
}

#[test]
fn a_missing_epoch_does_not_advance_the_cursor() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "a", vec![worker(0)]).unwrap();
    let a = commit(&store, "p", Action::Prompt("test".into()));
    unknown(run(link.write(&a, "test")));
    // A worker event without its epoch is still a broken frame.
    let text = frame(
        json!({"type":"worker_event","session_id":"n-a","runtime_seq":2,
        "event":{"event":"future","command_id":"p"}}),
    );
    assert_eq!(peer.deliver(&link, c, &text, 3), Err(Error::UnknownFrame));
    assert_eq!(store.kept(), ["invalid frame"]);
    unknown(run(link.lookup("p")));
    assert!(store.accepted("n-a").is_empty());
    let page = run(link.follow("n-a", "1")).unwrap();
    assert!(page.events.is_empty());
    assert_eq!(page.cursor, "1"); // A malformed frame consumes no position.
}

#[test]
fn a_load_reading_never_becomes_a_record() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "a", vec![worker(0)]).unwrap();
    let load = json!({"type":"event","event":{"event":"host_resources","observed_at_ms":1,
        "resources":{"memory_total_bytes":1,"memory_available_bytes":0,"swap_total_bytes":0,
        "swap_free_bytes":0,"load_1m_milli":0,"cpu_count":1,"disk_total_bytes":1,
        "disk_available_bytes":0,"uptime_seconds":3}}});
    for now in 0..3 {
        peer.deliver(&link, c, &load.to_string(), now).unwrap();
    }
    assert!(store.kept().is_empty());
    // Other events of the Machine stay a record.
    let other = json!({"type":"event","event":{"event":"background_command_capability",
        "capability":{"ready":false,"max_concurrent":0},"observed_at_ms":1}})
    .to_string();
    peer.deliver(&link, c, &other, 4).unwrap();
    assert_eq!(store.kept(), [other]);
}

#[test]
fn opaque_frames_are_kept_and_never_settle_commands() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "a", vec![worker(0)]).unwrap();
    let a = commit(&store, "p", Action::Prompt("test".into()));
    unknown(run(link.write(&a, "test")));
    let text = event(1, json!({"event":"future","command_id":"p"}));
    peer.deliver(&link, c, &text, 3).unwrap();
    assert_eq!(peer.sent().last().unwrap()["frame"]["type"], "ack");
    assert_eq!(peer.sent().last().unwrap()["frame"]["runtime_seq"], 2);
    assert_eq!(store.kept(), [text]);
    unknown(run(link.lookup("p")));
    assert!(store.accepted("n-a").is_empty());
    let page = run(link.follow("n-a", "1")).unwrap();
    assert!(page.events.is_empty());
    assert_eq!(page.cursor, "2");
    peer.deliver(&link, c, &started(2, "p"), 4).unwrap();
    written(run(link.lookup("p")));
}

#[test]
fn only_matching_explicit_refusal_proves_no_write() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "a", vec![worker(0)]).unwrap();
    let a = commit(&store, "a", Action::Prompt("test".into()));
    unknown(run(link.write(&a, "test")));
    peer.deliver(&link, c, &ack("a", false).replace("n-a", "n-b"), 4)
        .unwrap();
    peer.deliver(
        &link,
        c,
        &event(1, json!({"event":"error","message":"failed"})),
        5,
    )
    .unwrap();
    peer.deliver(
        &link,
        c,
        &event(
            2,
            json!({"event":"command_rejected","command_id":"other","message":"no"}),
        ),
        6,
    )
    .unwrap();
    unknown(run(link.lookup("a")));
    let proof = ack("a", false);
    peer.deliver(&link, c, &proof, 7).unwrap();
    let Outcome::NotWritten(found) = run(link.lookup("a")) else {
        panic!("missing proof")
    };
    assert_eq!(store.proof(&found.proof).as_deref(), Some(proof.as_str()));
    let receipt = Outcome::NotWritten(found);
    assert_eq!(
        actor_contract::decode::<Outcome>(&serde_json::to_vec(&receipt).unwrap()).unwrap(),
        receipt
    );
    assert_eq!(peer.commands().len(), 1);
}

#[test]
fn offline_work_is_not_dispatched_by_reconnect() {
    let (store, link) = setup(Some("w"));
    let a = commit(&store, "offline", Action::Prompt("content".into()));
    waiting(run(link.write(&a, "content")), "waiting-offline");
    let next = store.link();
    let peer = Machine::new(&store, None);
    open(&next, &peer, "c", vec![worker(0)]).unwrap();
    unknown(run(next.lookup(&a.attempt_id)));
    assert!(store.receipt(&a.attempt_id).unwrap().is_none());
    assert!(peer.commands().is_empty());
}

#[test]
fn recorded_turn_matches_the_command_and_survives_duplicate_delivery() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "c", vec![]).unwrap();
    let mut submitted = false;
    for line in include_str!("../../../fixtures/machine-wire/turn.tsv").lines() {
        let (direction, text) = line.split_once('\t').unwrap();
        let value: Value = serde_json::from_str(text).unwrap();
        let frame = &value["frame"];
        if frame["type"] == "snapshot" {
            let s: machine_wire::WorkerSnapshot =
                serde_json::from_value(frame["worker"].clone()).unwrap();
            let mut session = Session {
                account: "fixture".into(),
                epoch: 1,
                worker: None,
                launch: s.launch.unwrap(),
            };
            link.bind(session.clone()).unwrap();
            let a = store.approve(Request {
                attempt: Attempt {
                    number: 0,
                    attempt_id: "record".into(),
                    session: "n-1".into(),
                    epoch: 1,
                },
                action: Action::Start,
            });
            unknown(run(link.start(&a)));
            session.worker = Some(s.worker_epoch);
            link.bind(session).unwrap();
        }
        if frame["command"]["command"] == "prompt" {
            let a = Attempt {
                number: 0,
                attempt_id: "a".into(),
                session: "n-1".into(),
                epoch: 1,
            };
            let text = frame["command"]["content"][0]["text"].as_str().unwrap();
            let a = store.approve(Request {
                attempt: a,
                action: Action::Prompt(text.into()),
            });
            unknown(run(link.write(&a, text)));
            assert_eq!(peer.commands().last(), Some(&frame["command"]));
            submitted = true;
        }
        if direction == "machine"
            && matches!(
                frame["type"].as_str(),
                Some("snapshot" | "command_ack" | "worker_event")
            )
        {
            peer.deliver(&link, c, text, 4).unwrap();
            if frame["event"]["event"] == "turn_started" {
                peer.deliver(&link, c, text, 5).unwrap();
                break;
            }
        }
    }
    assert!(submitted);
    written(run(link.lookup("a")));
    assert_eq!(run(link.follow("n-1", "")).unwrap().events.len(), 4);
}

#[test]
fn a_reserved_start_receipt_cannot_refuse_a_prompt() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "c", vec![worker(0)]).unwrap();
    let a = commit(&store, "ensure:n-a", Action::Prompt("hello".into()));
    unknown(run(link.write(&a, "hello")));
    peer.deliver(&link, c, &ack("ensure:n-a", false), 4)
        .unwrap();
    unknown(run(link.lookup("ensure:n-a")));
    assert!(peer.commands().is_empty());
}

#[test]
fn replay_ignores_layout_but_never_overwrites_a_committed_event() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "c", vec![worker(0)]).unwrap();
    let text = event(1, json!({"event":"status","state":"running"}));
    peer.deliver(&link, c, &text, 3).unwrap();
    peer.deliver(&link, c, &format!("  {text}\n"), 4).unwrap();
    let other = event(1, json!({"event":"error","message":"other"}));
    peer.deliver(&link, c, &other, 5).unwrap();
    assert!(store.view("n-a").unwrap().unwrap().worker_fault);
    assert_eq!(store.kept(), [other]);
    let page = run(link.follow("n-a", "1")).unwrap();
    assert_eq!(page.events.len(), 1);
    assert_eq!(page.events[0].payload, displayed(&text));
}

#[test]
fn snapshot_behind_committed_events_cannot_authorize_another_prompt() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "c", vec![worker(0)]).unwrap();
    peer.deliver(
        &link,
        c,
        &event(1, json!({"event":"status","state":"running"})),
        3,
    )
    .unwrap();
    link.disconnect(c).unwrap();
    open(&link, &peer, "d", vec![worker(0)]).unwrap();
    let a = commit(&store, "a", Action::Prompt("hi".into()));
    waiting(run(link.write(&a, "hi")), "waiting-worker");
    assert!(peer.commands().is_empty());
}

#[test]
fn blocked_attempt_waits_for_explicit_dispatch_after_refusal() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "c", vec![worker(0)]).unwrap();
    let a = commit(&store, "a", Action::Prompt("first".into()));
    let b = commit(&store, "b", Action::Prompt("next".into()));
    unknown(run(link.write(&a, "first")));
    waiting(run(link.write(&b, "next")), "waiting-attempt");
    assert_eq!(peer.commands().len(), 1);
    peer.deliver(&link, c, &ack("a", false), 3).unwrap();
    assert_eq!(peer.commands().len(), 1);
    assert!(store.receipt("b").unwrap().is_none());
    unknown(run(link.write(&b, "next")));
    assert_eq!(peer.commands().len(), 2);
}

#[test]
fn running_snapshot_without_ready_never_allows_a_turn() {
    let (store, link) = setup(None);
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "wait", vec![]).unwrap();
    unknown(run(link.start(&commit(&store, "init", Action::Start))));
    link.bind(session("n-a", Some("w"))).unwrap();
    let mut snapshot = worker(0);
    snapshot["last_runtime_seq"] = json!(0);
    peer.deliver(
        &link,
        c,
        &frame(json!({"type":"snapshot","worker":snapshot})),
        3,
    )
    .unwrap();
    let a = commit(&store, "a", Action::Prompt("wait".into()));
    waiting(run(link.write(&a, "wait")), "waiting-worker");
    assert_eq!(peer.commands().len(), 1);
}

fn account(store: &Store) -> account_authority::State {
    store.authority().state("fixture").unwrap()
}

#[test]
fn leases_track_the_numbered_start_and_turn_through_end() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "active", vec![worker(0)]).unwrap();
    let start = account(&store).sessions["n-a"].start.clone().unwrap();
    assert_eq!(start.stage, account_authority::Stage::Began);
    assert_eq!(account(&store).handover, 1);
    let a = commit(&store, "a", Action::Prompt("hello".into()));
    unknown(run(link.write(&a, "hello")));
    let sent = account(&store).sessions["n-a"].turn.clone().unwrap();
    assert_eq!(sent.stage, account_authority::Stage::Sent);
    assert_eq!(sent.attempt.worker, Some(start.attempt.number));
    assert_eq!(sent.attempt.number, a.number);

    peer.deliver(&link, c, &started(1, "a"), 3).unwrap();
    assert_eq!(
        account(&store).sessions["n-a"].turn.as_ref().unwrap().stage,
        account_authority::Stage::Began
    );
    peer.deliver(
        &link,
        c,
        &event(
            2,
            json!({"event":"turn_ended","turn_id":"a","stop_reason":"EndTurn"}),
        ),
        4,
    )
    .unwrap();
    assert!(account(&store).sessions["n-a"].turn.is_none());
}

#[test]
fn account_recovers_on_authenticated_connection_and_loss() {
    let (store, link) = setup(None);
    let peer = Machine::new(&store, None);
    let before = account(&store).round.unwrap().wanted;
    let c = open(&link, &peer, "live", vec![]).unwrap();
    let connected = account(&store).round.unwrap().wanted;
    assert_ne!(connected, before);
    link.disconnect(c).unwrap();
    let lost = account(&store).round.unwrap().wanted;
    assert_ne!(lost, connected);
    store.fail_account_save();
    assert!(open(&link, &peer, "next", vec![]).is_err());
    assert_eq!(
        peer.sent()
            .iter()
            .filter(|v| v["type"] == "welcome")
            .count(),
        1
    );
}

#[test]
fn refusal_is_stored_before_position_ack_or_next_send() {
    for fail in [false, true] {
        let (store, link) = setup(Some("w"));
        let peer = Machine::new(&store, None);
        let c = open(&link, &peer, "live", vec![worker(0)]).unwrap();
        let refused = event(1, json!({"event":"update","update":{"signal":"hold"}}));
        if fail {
            store.fail_account_save();
        }
        let received = peer.deliver(&link, c, &refused, 3);
        assert!(!account(&store).holds.is_empty());
        if fail {
            assert_eq!(received, Err(Error::Account));
            assert!(run(link.follow("n-a", "1")).unwrap().events.is_empty());
            assert!(!peer.sent().iter().any(|v| v["frame"]["type"] == "ack"));
        } else {
            received.unwrap();
            let a = commit(&store, "a", Action::Prompt("text".into()));
            assert!(matches!(
                run(link.write(&a, "text")),
                Outcome::NotWritten(_)
            ));
            assert!(peer.commands().is_empty());
        }
    }
}

#[test]
fn final_look_can_still_refuse_without_a_byte() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    open(&link, &peer, "live", vec![worker(0)]).unwrap();
    let a = commit(&store, "a", Action::Prompt("hi".into()));
    store.pause();
    assert!(matches!(run(link.write(&a, "hi")), Outcome::NotWritten(_)));
    assert_eq!(peer.bytes(), 0);
    assert!(account(&store).sessions["n-a"].turn.is_none());
}

#[test]
fn silent_stream_is_timed_out_and_closed_even_after_a_partial_write() {
    for taken in [0, 1] {
        let (store, link) = setup(Some("w"));
        let peer = Machine::new(&store, None);
        let c = open(&link, &peer, "live", vec![worker(0)]).unwrap();
        let before = account(&store).round.unwrap().wanted;
        peer.stall_after(taken);
        let a = commit(&store, "a", Action::Prompt("hi".into()));
        run(async {
            let result =
                tokio::time::timeout(std::time::Duration::from_secs(2), link.write(&a, "hi")).await;
            let out = result.expect("the link must supply its own write deadline");
            // No byte left, so this is no doubt: the person has the text back.
            assert_eq!(matches!(out, Outcome::NotWritten(_)), taken == 0, "{out:?}");
        });
        assert_eq!(peer.bytes(), taken);
        assert!(!store.leased());
        assert_eq!(link.receive(c, "{}", 4), Err(Error::Closed));
        let state = account(&store);
        assert_ne!(state.round.unwrap().wanted, before);
        if taken > 0 {
            assert_eq!(
                state.sessions["n-a"].turn.as_ref().unwrap().stage,
                account_authority::Stage::Unknown
            );
        }
        let next = Machine::new(&store, None);
        open(&link, &next, "next", vec![worker(0)]).unwrap();
        let again = run(link.write(&a, "hi"));
        assert_eq!(matches!(again, Outcome::NotWritten(_)), taken == 0);
        assert!(next.commands().is_empty());
    }
}

#[test]
fn answers_waiting_behind_a_partial_write_are_bounded() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "live", vec![worker(0)]).unwrap();
    peer.stall_after(1);
    let a = commit(&store, "a", Action::Prompt("wait".into()));
    run(async {
        let mut pending = std::pin::pin!(link.write(&a, "wait"));
        stalled(pending.as_mut(), &peer, 1).await;
        let text = event(1, json!({"event":"status","state":"idle"}));
        let refused = (0..70_000).find_map(|_| link.receive(c, &text, 4).err());
        assert_eq!(refused, Some(Error::Limit));
        assert_eq!(link.receive(c, &text, 4), Err(Error::Closed));
        unknown(pending.await);
    });
    assert_eq!(peer.bytes(), 1);
}

#[test]
fn dropped_write_releases_the_guard_and_closes_the_connection() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "live", vec![worker(0)]).unwrap();
    peer.stall_after(1);
    let a = commit(&store, "a", Action::Prompt("wait".into()));
    run(async {
        let mut pending = std::pin::pin!(link.write(&a, "wait"));
        stalled(pending.as_mut(), &peer, 1).await;
        assert!(store.leased());
    });
    assert!(!store.leased());
    assert_eq!(link.receive(c, "{}", 4), Err(Error::Closed));
    unknown(run(link.lookup("a")));
}

#[test]
fn committed_admission_must_name_the_launch_account() {
    let store = Store::default();
    let link = store.link();
    link.enroll(enrollment()).unwrap();
    let mut launch = session("n-a", None);
    launch.launch.provider_account_id = "00000000-0000-0000-0000-000000000001"
        .to_string()
        .try_into()
        .unwrap();
    link.bind(launch).unwrap();
    let peer = Machine::new(&store, None);
    open(&link, &peer, "c", vec![]).unwrap();
    let a = commit(&store, "start", Action::Start);
    waiting(run(link.start(&a)), "waiting-admission");
    assert!(peer.commands().is_empty());
    assert!(!account(&store).sessions.contains_key("n-a"));
}

#[test]
fn stream_error_closes_a_possibly_written_turn() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, Some((7, Edge::After)));
    let c = open(&link, &peer, "live", vec![worker(0)]).unwrap();
    let a = commit(&store, "a", Action::Prompt("hi".into()));
    unknown(run(link.write(&a, "hi")));
    assert_eq!(peer.commands().len(), 1);
    assert_eq!(link.receive(c, &started(1, "a"), 4), Err(Error::Closed));
    assert_eq!(
        account(&store).sessions["n-a"].turn.as_ref().unwrap().stage,
        account_authority::Stage::Unknown
    );
    unknown(run(link.lookup("a")));
}

#[test]
fn unknown_event_preserves_the_frame_and_position_without_settling_the_command() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "a", vec![worker(0)]).unwrap();
    let a = commit(&store, "p", Action::Prompt("test".into()));
    unknown(run(link.write(&a, "test")));
    let text = event(1, json!({"event":"future","command_id":"p"}));
    peer.deliver(&link, c, &text, 3).unwrap();
    let page = run(link.follow("n-a", "1")).unwrap();
    assert_eq!(page.cursor, "2");
    assert!(page.events.is_empty());
    assert_eq!(store.kept(), [text]);
    let sent = peer.sent();
    let ack = &sent.last().unwrap()["frame"];
    assert_eq!(ack["type"], "ack");
    assert_eq!(ack["runtime_seq"], 2);
    unknown(run(link.lookup("p")));
    peer.deliver(&link, c, &started(2, "p"), 4).unwrap();
    written(run(link.lookup("p")));
}

#[test]
fn source_numbers_stay_in_the_link_across_two_turns() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "two", vec![worker(0)]).unwrap();
    for (offset, id) in [(0, "first"), (4, "second")] {
        let a = commit(&store, id, Action::Prompt("work".into()));
        unknown(run(link.write(&a, "work")));
        let inputs = [
            event(offset + 1, json!({"event":"status","state":"running"})),
            started(offset + 2, id),
            event(
                offset + 3,
                json!({"event":"update","update":{"text":"reply"}}),
            ),
            event(
                offset + 4,
                json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
            ),
        ];
        peer.play(
            &link,
            c,
            &inputs.iter().map(String::as_str).collect::<Vec<_>>(),
            &[0, 1, 1, 2, 3],
            5,
        )
        .unwrap();
        written(run(link.lookup(id)));
    }
    let page = run(link.follow("n-a", "")).unwrap();
    assert!(
        page.events
            .iter()
            .all(|e| !e.payload.contains("runtime_seq"))
    );
    assert_eq!(store.positions("n-a"), [3, 5, 7, 9]);
    assert_eq!(
        store
            .accepted("n-a")
            .iter()
            .map(|e| e.number)
            .collect::<Vec<_>>(),
        [1, 2, 3, 4]
    );
    assert_eq!(peer.sent().last().unwrap()["frame"]["runtime_seq"], 9);
}

#[test]
fn machine_observations_do_not_interrupt_inventory_or_a_turn() {
    for kind in [
        "host_resources",
        "background_command_capability",
        "inventory",
        "provider_usage_batch",
        "future",
    ] {
        let (store, link) = setup(Some("w"));
        let peer = Machine::new(&store, None);
        let c = link.connect(peer.clone(), challenge("observe"), 0).unwrap();
        peer.deliver(&link, c, &hello("observe").to_string(), 1)
            .unwrap();
        let text = match kind {
            "background_command_capability" => r#"{"type":"event","event":{"event":"background_command_capability","capability":{"ready":false,"max_concurrent":0},"observed_at_ms":1}}"#.to_string(),
            "host_resources" => r#"{"type":"event","event":{"event":"host_resources","observed_at_ms":1,"resources":{"memory_total_bytes":1,"memory_available_bytes":0,"swap_total_bytes":0,"swap_free_bytes":0,"load_1m_milli":0,"cpu_count":1,"disk_total_bytes":1,"disk_available_bytes":0,"uptime_seconds":3}}}"#.to_string(),
            "inventory"=>json!({"type":"event","event":{"event":kind,"components":[],"observed_at_ms":1}}).to_string(),
            "provider_usage_batch"=>json!({"type":"event","event":{"event":kind,"producer_id":"fixture","first_sequence":1,"last_sequence":1,"events":[]}}).to_string(),
            _=>json!({"type":"event","event":{"event":kind,"observation":{"value":7}}}).to_string(),
        };
        peer.deliver(&link, c, &text, 2).unwrap();
        peer.deliver(&link, c, &inventory(vec![worker(0)]), 3)
            .unwrap();
        peer.deliver(&link, c, &text, 4).unwrap();
        // A load reading is not kept, see `a_load_reading_never_becomes_a_record`.
        let kept = if kind == "host_resources" { 0 } else { 2 };
        assert_eq!(store.kept(), vec![text; kept]);
        let a = commit(&store, "a", Action::Prompt("hi".into()));
        unknown(run(link.write(&a, "hi")));
        assert_eq!(peer.commands().len(), 1);
    }
}

#[test]
fn context_and_unused_worker_events_commit_in_order_before_ack() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "observe", vec![worker(0)]).unwrap();
    let a = commit(&store, "p", Action::Prompt("hi".into()));
    unknown(run(link.write(&a, "hi")));
    let inputs = [
        event(1, json!({"event":"config_options","options":[]})),
        event(
            2,
            json!({"event":"context_usage","used":1,"size":2,"raw":{}}),
        ),
        event(
            3,
            json!({"event":"schedule_wakeup","delay_seconds":1,"prompt":"later"}),
        ),
        event(4, json!({"event":"future","command_id":"p","opaque":[1,2]})),
    ];
    peer.deliver(&link, c, &inputs[3], 3).unwrap();
    assert_eq!(peer.sent().last().unwrap()["frame"]["after_runtime_seq"], 1);
    for text in &inputs {
        peer.deliver(&link, c, text, 4).unwrap();
    }
    peer.deliver(&link, c, &inputs[3], 5).unwrap();
    assert_eq!(peer.sent().last().unwrap()["frame"]["runtime_seq"], 5);
    // Context usage is a typed ledger observation, not an opaque frame.
    // Replaying it verifies the original frame was committed at its cursor.
    peer.deliver(&link, c, &inputs[1], 5).unwrap();
    assert_eq!(
        store.kept(),
        [inputs[0].clone(), inputs[2].clone(), inputs[3].clone()]
    );
    unknown(run(link.lookup("p")));
    peer.deliver(&link, c, &started(5, "p"), 6).unwrap();
    written(run(link.lookup("p")));
    assert_eq!(peer.commands().len(), 1);
}

#[test]
fn early_and_unplaced_events_wait_for_binding_without_ack() {
    let (store, link) = setup(None);
    let peer = Machine::new(&store, None);
    let c = link.connect(peer.clone(), challenge("early"), 0).unwrap();
    peer.deliver(&link, c, &hello("early").to_string(), 1)
        .unwrap();
    let early = event(0, json!({"event":"status","state":"running"})).replace("n-a", "leftover");
    let before = peer.sent().len();
    peer.deliver(&link, c, &early, 2).unwrap();
    assert_eq!(peer.sent().len(), before);
    peer.deliver(&link, c, &inventory(vec![]), 3).unwrap();
    let ready = event(0, json!({"event":"status","state":"running"}));
    let other = ready.replace("n-a", "leftover");
    let sent = peer.sent().len();
    peer.deliver(&link, c, &ready, 4).unwrap();
    peer.deliver(&link, c, &other, 5).unwrap();
    assert_eq!(store.kept(), [early, ready.clone(), other]);
    assert_eq!(peer.sent().len(), sent);
    unknown(run(link.start(&commit(&store, "init", Action::Start))));
    peer.deliver(
        &link,
        c,
        &frame(json!({"type":"snapshot","worker":worker(0)})),
        5,
    )
    .unwrap();

    assert_eq!(peer.sent().last().unwrap()["frame"]["after_runtime_seq"], 0);
    peer.deliver(&link, c, &ready, 6).unwrap();
    assert_eq!(peer.sent().last().unwrap()["frame"]["runtime_seq"], 1);
}

#[test]
fn opaque_events_still_require_an_intact_frame_and_the_right_worker() {
    let future = event(1, json!({"event":"future","opaque":{"key":1}}));
    for bad in [
        future.replace("\"key\":1", "\"key\":1,\"key\":2"),
        future.replace("\"runtime_seq\":2", "\"runtime_seq\":0"),
        future.replace("\"worker_epoch\":\"w\"", "\"worker_epoch\":\"\""),
        json!({"type":"event","event":{"event":"host_resources"}}).to_string(),
    ] {
        let (store, link) = setup(Some("w"));
        let peer = Machine::new(&store, None);
        let c = open(&link, &peer, "check", vec![worker(0)]).unwrap();
        let sent = peer.sent().len();
        assert!(peer.deliver(&link, c, &bad, 4).is_err());
        assert_eq!(peer.sent().len(), sent);
        assert_eq!(link.receive(c, &future, 5), Err(Error::Closed));
        assert_eq!(store.kept(), ["invalid frame"]);
    }
}

#[test]
fn malformed_worker_body_keeps_its_position_without_proving_delivery() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "check", vec![worker(0)]).unwrap();
    let broken = event(1, json!({"event":"turn_started","command_id":"p"}));
    peer.deliver(&link, c, &broken, 4).unwrap();
    assert_eq!(store.kept(), [broken]);
    assert_eq!(peer.sent().last().unwrap()["frame"]["runtime_seq"], 2);
    assert!(store.view("n-a").unwrap().unwrap().turn().is_none());
    peer.deliver(
        &link,
        c,
        &event(2, json!({"event":"status","state":"busy"})),
        5,
    )
    .unwrap();
    assert_eq!(peer.sent().last().unwrap()["frame"]["runtime_seq"], 3);
}

/// An agent chooses how deep the arguments of its tool calls are. The worker
/// repeats an unacknowledged event, so closing the line would never end.
#[test]
fn a_worker_body_beyond_the_tree_limits_keeps_the_line_and_its_position() {
    let deep = format!("{}0{}", "[".repeat(80), "]".repeat(80));
    let wide = format!("[{}0]", "0,".repeat(262_144));
    for input in [deep, wide] {
        let (store, link) = setup(Some("w"));
        let peer = Machine::new(&store, None);
        let c = open(&link, &peer, "check", vec![worker(0)]).unwrap();
        let update = json!({"sessionUpdate":"tool_call","toolCallId":"t","rawInput":"HERE"});
        let text = event(1, json!({"event":"update","update":update})).replace("\"HERE\"", &input);
        peer.deliver(&link, c, &text, 4).unwrap();
        assert_eq!(store.kept(), [text]);
        assert_eq!(peer.sent().last().unwrap()["frame"]["runtime_seq"], 2);
        let next = event(2, json!({"event":"status","state":"busy"}));
        peer.deliver(&link, c, &next, 5).unwrap();
        assert_eq!(peer.sent().last().unwrap()["frame"]["runtime_seq"], 3);
        // Only the body may be beyond the limits, never the envelope.
        let foreign = next.replace(
            "\"worker_epoch\":\"w\"",
            &format!("\"worker_epoch\":{input}"),
        );
        assert_eq!(
            peer.deliver(&link, c, &foreign, 6),
            Err(Error::UnknownFrame)
        );
    }
}

#[test]
fn lost_opaque_commit_reply_never_acks_or_duplicates_the_event() {
    for edge in [Edge::Before, Edge::After] {
        let (store, link) = setup(Some("w"));
        let peer = Machine::new(&store, None);
        let c = open(&link, &peer, "lost", vec![worker(0)]).unwrap();
        let sent = peer.sent().len();
        let text = event(1, json!({"event":"future","opaque":1}));
        store.fail_commit(edge);
        assert_eq!(peer.deliver(&link, c, &text, 4), Err(Error::Storage));
        assert_eq!(peer.sent().len(), sent);
        let c = open(&link, &peer, "new", vec![worker(1)]).unwrap();
        assert_eq!(
            peer.sent().last().unwrap()["frame"]["after_runtime_seq"],
            if edge == Edge::Before { 1 } else { 2 }
        );
        peer.deliver(&link, c, &text, 6).unwrap();
        assert_eq!(store.kept(), [text]);
        assert_eq!(peer.sent().last().unwrap()["frame"]["runtime_seq"], 2);
        let changed = event(1, json!({"event":"future","opaque":2}));
        peer.deliver(&link, c, &changed, 7).unwrap();
        assert!(store.view("n-a").unwrap().unwrap().worker_fault);
    }
}

#[test]
fn explicit_machine_refusal_proves_non_delivery() {
    for reason in [
        Some("delivery_ambiguous: lost"),
        None,
        Some("fixture"),
        Some("unhanded: machine floor refused"),
    ] {
        let (store, link) = setup(Some("w"));
        let peer = Machine::new(&store, None);
        let c = open(&link, &peer, "proof", vec![worker(0)]).unwrap();
        let a = commit(&store, "p", Action::Prompt("test".into()));
        unknown(run(link.write(&a, "test")));
        let mut ack =
            json!({"type":"command_ack","command_id":"p","session_id":"n-a","accepted":false});
        if let Some(reason) = reason {
            ack["reason"] = json!(reason);
        }
        let raw = frame(ack);
        peer.deliver(&link, c, &raw, 3).unwrap();
        if reason == Some("unhanded: machine floor refused") {
            assert!(matches!(run(link.lookup("p")), Outcome::NotWritten(_)));
        } else {
            unknown(run(link.lookup("p")));
            peer.deliver(&link, c, &started(1, "p"), 4).unwrap();
            written(run(link.lookup("p")));
        }
        assert!(store.kept().contains(&raw));
        assert_eq!(peer.commands().len(), 1);
    }
}

#[test]
fn negative_worker_events_are_not_delivery_proof() {
    for negative in [
        json!({"event":"command_rejected","command_id":"p","message":"no"}),
        json!({"event":"undelivered_prompt","command_id":"p","content":[],"error":"lost"}),
    ] {
        let (store, link) = setup(Some("w"));
        let peer = Machine::new(&store, None);
        let c = open(&link, &peer, "proof", vec![worker(0)]).unwrap();
        let a = commit(&store, "p", Action::Prompt("test".into()));
        unknown(run(link.write(&a, "test")));
        peer.deliver(&link, c, &event(1, negative), 3).unwrap();
        unknown(run(link.lookup("p")));
        peer.deliver(&link, c, &started(2, "p"), 4).unwrap();
        written(run(link.lookup("p")));
    }
}

#[test]
fn offline_waits_before_claim() {
    let (store, link) = setup(Some("w"));
    let a = commit(&store, "offline", Action::Prompt("hello".into()));
    let Outcome::NotWritten(reason) = run(link.write(&a, "hello")) else {
        panic!("offline was never sent")
    };
    assert_eq!(reason.proof, "waiting-offline");
    let peer = Machine::new(&store, None);
    open(&link, &peer, "online", vec![worker(0)]).unwrap();
    unknown(run(link.write(&a, "hello")));
    unknown(run(link.write(&a, "hello")));
    assert_eq!(peer.commands().len(), 1);
}

#[test]
fn refused_ensure_matches_only_the_open_start() {
    let (store, link) = setup(None);
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "start", vec![]).unwrap();
    let a = commit(&store, "launch", Action::Start);
    unknown(run(link.start(&a)));
    let no = ack("ensure:n-a", false).replace(
        "unhanded: machine floor refused",
        "delivery_ambiguous: lost",
    );
    peer.deliver(&link, c, &no, 3).unwrap();
    unknown(run(link.lookup("launch")));
    let proof = ack("ensure:n-a", false);
    peer.deliver(&link, c, &proof, 4).unwrap();
    unknown(run(link.lookup("launch")));
    link.confirm_review(&a).unwrap();
    assert!(store.kept().contains(&proof));
    let b = commit(&store, "launch-again", Action::Start);
    unknown(run(link.start(&b)));
    assert_eq!(peer.commands().len(), 2);
}

#[test]
fn only_live_workers_of_the_account_are_counted() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "count", vec![worker(0)]).unwrap();
    let account = session("n-a", None).account;
    let count = |scope: &str, kept: bool| link.live_workers(scope, |_| kept).unwrap();
    assert_eq!(count(&account, true), 1);
    assert_eq!(count(&account, false), 0);
    assert_eq!(count("another", true), 0);
    let exit = event(1, json!({"event":"status","state":"exited"}));
    peer.deliver(&link, c, &exit, 3).unwrap();
    assert_eq!(count(&account, true), 0);
}

#[test]
fn worker_exit_allows_another_epoch() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "exit", vec![worker(0)]).unwrap();
    peer.deliver(
        &link,
        c,
        &event(1, json!({"event":"status","state":"exited"})),
        3,
    )
    .unwrap();
    let mut next = session("n-a", None);
    next.epoch += 1;
    link.bind(next.clone()).unwrap();
    let a = store.approve(Request {
        attempt: Attempt {
            session: "n-a".into(),
            epoch: 3,
            number: 0,
            attempt_id: "new".into(),
        },
        action: Action::Start,
    });
    unknown(run(link.start(&a)));
    assert_eq!(peer.commands().len(), 1);
    next.worker = Some("later".into());
    link.bind(next).unwrap();
    let mut snapshot = worker(0);
    snapshot["worker_epoch"] = json!("later");
    snapshot["launch"] = peer.commands()[0]["session"].clone();
    peer.deliver(
        &link,
        c,
        &frame(json!({"type":"snapshot","worker":snapshot})),
        4,
    )
    .unwrap();
    peer.deliver(
        &link,
        c,
        &event(0, json!({"event":"status","state":"running"})).replace("\"w\"", "\"later\""),
        5,
    )
    .unwrap();
    written(run(link.lookup("new")));
}

#[test]
fn only_the_owners_store_attempts_and_events() {
    let link = include_str!("../../machine-link/src/lib.rs");
    assert!(!link.contains("Result<History, Error>"));
    assert!(!link.contains("next: &History"));
}

#[test]
fn transcript_has_no_session_event_ceiling() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "many", vec![worker(0)]).unwrap();
    for seq in 1..=8200 {
        peer.deliver(
            &link,
            c,
            &event(seq, json!({"event":"update","update":{"text":"x"}})),
            3,
        )
        .unwrap();
    }
    assert_eq!(peer.sent().last().unwrap()["frame"]["runtime_seq"], 8201);
    assert_eq!(run(link.follow("n-a", "8192")).unwrap().events.len(), 9);
}

fn for_b(store: &Store, id: &str, action: Action) -> Attempt {
    store.approve(Request {
        attempt: Attempt {
            number: 0,
            session: "n-b".into(),
            epoch: 2,
            attempt_id: id.into(),
        },
        action,
    })
}
#[test]
fn b_streams_and_stops_behind_a_pending_write() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "both", vec![worker(0)]).unwrap();
    link.bind(session("n-b", None)).unwrap();
    unknown(run(link.start(&for_b(&store, "start-b", Action::Start))));
    link.bind(session("n-b", Some("w"))).unwrap();
    let send = |s: String| peer.deliver(&link, c, &s.replace("n-a", "n-b"), 3).unwrap();
    send(frame(json!({"type":"snapshot","worker":worker(0)})));
    send(event(0, json!({"event":"status","state":"running"})));
    unknown(run(
        link.write(&for_b(&store, "b", Action::Prompt("b".into())), "b")
    ));
    send(started(1, "b"));
    let a = commit(&store, "a", Action::Prompt("text".into()));
    let stop = for_b(&store, "cancel-b", Action::Cancel);
    let before = peer.sent().len();
    peer.stall_after(peer.bytes());
    run(async {
        let mut pending = std::pin::pin!(link.write(&a, "text"));
        std::future::poll_fn(|cx| {
            assert!(pending.as_mut().poll(cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        send(event(2, json!({"event":"update","update":{}})));
        unknown(link.stop(&stop).await);
        assert_eq!(peer.sent().len(), before);
        peer.resume();
        unknown(pending.await);
    });
    let sent = peer.sent();
    assert_eq!(sent[before]["frame"]["command"]["command_id"], "a");
    assert_eq!(sent[before + 1]["frame"]["runtime_seq"], 3);
    assert_eq!(
        sent[before + 2]["frame"]["command"]["command_id"],
        "cancel-b"
    );
    unknown(run(link.stop(&stop)));
    assert_eq!(peer.sent().len(), before + 3);
}

#[test]
fn review_releases_only_the_named_unknown_and_never_resends_it() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "look", vec![worker(0)]).unwrap();
    let a = commit(&store, "a", Action::Prompt("first".into()));
    let b = commit(&store, "b", Action::Prompt("next".into()));
    unknown(run(link.write(&a, "first")));
    peer.deliver(
        &link,
        c,
        &ack("a", false).replace(
            "unhanded: machine floor refused",
            "delivery_ambiguous: lost",
        ),
        3,
    )
    .unwrap();
    let mut wrong = a.clone();
    wrong.number += 1;
    assert!(link.confirm_review(&wrong).is_err());
    waiting(run(link.write(&b, "next")), "waiting-attempt");
    link.confirm_review(&a).unwrap();
    unknown(run(link.write(&a, "first")));
    unknown(run(link.write(&b, "next")));
    assert_eq!(peer.commands().len(), 2);
    assert_eq!(peer.commands()[1]["command_id"], "b");
    unknown(run(link.lookup("a")));
}

#[test]
fn outcome_inbox_and_transcript_are_one_commit() {
    for edge in [Edge::Before, Edge::After] {
        let (store, link) = setup(Some("w"));
        let peer = Machine::new(&store, None);
        let c = open(&link, &peer, "atomic", vec![worker(0)]).unwrap();
        let a = commit(&store, "a", Action::Prompt("text".into()));
        unknown(run(link.write(&a, "text")));
        store.fail_commit(edge);
        let raw = started(1, "a");
        assert_eq!(peer.deliver(&link, c, &raw, 4), Err(Error::Storage));
        let next = store.link();
        let count = usize::from(edge == Edge::After);
        assert_eq!(
            store.inbox().iter().filter(|(id, _)| id == "a").count(),
            count
        );
        assert_eq!(run(next.follow("n-a", "1")).unwrap().events.len(), count);
        assert_eq!(
            matches!(run(next.lookup("a")), Outcome::Written(_)),
            edge == Edge::After
        );
        let c = open(&next, &peer, "again", vec![worker(1)]).unwrap();
        peer.deliver(&next, c, &raw, 5).unwrap();
        assert_eq!(store.inbox().iter().filter(|(id, _)| id == "a").count(), 1);
        written(run(next.lookup("a")));
    }
}

#[test]
fn a_reader_wakes_the_waiting_lease_without_an_interrupted_write() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use std::task::{Context, Poll, Wake, Waker};
    struct Flag(AtomicBool);
    impl Wake for Flag {
        fn wake(self: Arc<Self>) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    open(&link, &peer, "read", vec![worker(0)]).unwrap();
    let a = commit(&store, "a", Action::Prompt("text".into()));
    peer.stall_after(0);
    run(async {
        let mut pending = std::pin::pin!(link.write(&a, "text"));
        std::future::poll_fn(|cx| {
            assert!(pending.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
        peer.resume();
        let barrier = store.hold_one_page();
        let flag = Arc::new(Flag(AtomicBool::new(false)));
        let waker = Waker::from(flag.clone());
        std::thread::scope(|scope| {
            scope.spawn(|| run(link.follow("n-a", "")).unwrap());
            barrier.wait();
            let result = pending.as_mut().poll(&mut Context::from_waker(&waker));
            barrier.wait();
            assert!(result.is_pending());
        });
        assert!(flag.0.load(Ordering::SeqCst));
        unknown(pending.await);
    });
    assert_eq!(peer.commands().len(), 1);
}

/// Another session's frame is being stored when the start would leave. If that
/// takes longer than the write limit, no byte of it left: it is not written,
/// and the line goes on.
#[test]
fn a_start_that_only_waited_for_the_link_keeps_the_line() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "slow", vec![worker(0)]).unwrap();
    let ended = event(1, json!({"event":"status","state":"exited"}));
    peer.deliver(&link, c, &ended, 4).unwrap();
    let mut next = session("n-a", None);
    next.epoch = 3;
    link.bind(next.clone()).unwrap();
    let start = |id: &str| {
        let attempt = Attempt {
            number: 0,
            attempt_id: id.into(),
            session: "n-a".into(),
            epoch: 3,
        };
        store.approve(Request {
            attempt,
            action: Action::Start,
        })
    };
    let first = start("first");
    let barrier = store.hold_one_page();
    let (go, asked) = std::sync::mpsc::channel();
    let held = barrier.clone();
    store.at_guard(move || {
        go.send(()).unwrap();
        held.wait();
    });
    std::thread::scope(|scope| {
        let (link, barrier) = (&link, &barrier);
        scope.spawn(move || {
            asked.recv().unwrap();
            scope.spawn(move || run(link.follow("n-a", "")).unwrap());
            std::thread::sleep(std::time::Duration::from_millis(700));
            barrier.wait();
        });
        let out = run(link.start(&first));
        assert!(matches!(out, Outcome::NotWritten(_)), "{out:?}");
    });
    assert!(peer.commands().is_empty());
    assert!(account(&store).sessions["n-a"].start.is_none());
    let beat = json!({"type":"heartbeat","sent_at_ms":1}).to_string();
    peer.deliver(&link, c, &beat, 5).unwrap();
    // The same line takes the next start, once.
    unknown(run(link.start(&start("second"))));
    assert_eq!(peer.commands().len(), 1);
    // The refused one keeps its outcome and is never sent.
    let again = run(link.start(&first));
    assert!(matches!(again, Outcome::NotWritten(_)), "{again:?}");
    assert_eq!(peer.commands().len(), 1);
}

/// Nothing wakes the link when a person ends the worker. A prompt asks the
/// ledger right before its first byte, also when another reader had the link.
#[test]
fn a_quiet_end_keeps_the_prompt_back() {
    use std::task::{Context, Poll, Waker};
    for busy in [false, true] {
        let (store, link) = setup(Some("w"));
        let peer = Machine::new(&store, None);
        open(&link, &peer, "read", vec![worker(0)]).unwrap();
        let a = commit(&store, "a", Action::Prompt("text".into()));
        peer.stall_after(0);
        run(async {
            let mut pending = std::pin::pin!(link.write(&a, "text"));
            stalled(pending.as_mut(), &peer, 0).await;
            store.end();
            peer.resume();
            let mut out = Poll::Pending;
            if busy {
                // The reader has the link at the last look and has left it
                // when the write begins.
                let barrier = store.hold_one_page();
                let (done, left) = std::sync::mpsc::channel();
                std::thread::scope(|scope| {
                    scope.spawn(|| {
                        run(link.follow("n-a", "")).unwrap();
                        done.send(()).unwrap();
                    });
                    barrier.wait();
                    store.at_guard(move || {
                        barrier.wait();
                        left.recv().unwrap();
                    });
                    out = pending
                        .as_mut()
                        .poll(&mut Context::from_waker(Waker::noop()));
                });
            }
            let out = match out {
                Poll::Ready(out) => out,
                Poll::Pending => pending.await,
            };
            assert!(matches!(out, Outcome::NotWritten(_)), "{busy}: {out:?}");
        });
        assert!(peer.commands().is_empty(), "{busy}");
    }
}

#[test]
fn leaving_reasks_for_the_same_attempt_without_a_second_claim() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    open(&link, &peer, "wait", vec![worker(0)]).unwrap();
    let auth = store.authority();
    let mut other = account(&store).sessions["n-a"]
        .start
        .as_ref()
        .unwrap()
        .attempt
        .clone();
    other.session = "n-other".into();
    other.id = "other".into();
    other.number = 7;
    let lease = auth.admit("fixture", &other).unwrap();
    let a = commit(&store, "mine", Action::Prompt("hello".into()));
    run(async {
        let mut write = std::pin::pin!(link.write(&a, "hello"));
        std::future::poll_fn(|cx| {
            assert!(write.as_mut().poll(cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        assert!(peer.commands().is_empty());
        drop(lease);
        unknown(write.await);
    });
    assert_eq!(peer.commands().len(), 1);
    assert_eq!(peer.commands()[0]["command_id"], "mine");
    assert_eq!(
        account(&store).sessions["n-a"]
            .turn
            .as_ref()
            .unwrap()
            .attempt
            .number,
        a.number
    );
}

#[test]
fn leaving_report_is_delivered_after_a_partial_send() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "report", vec![worker(0)]).unwrap();
    peer.stall_after(1);
    let a = commit(&store, "p", Action::Prompt("text".into()));
    run(async {
        let mut pending = std::pin::pin!(link.write(&a, "text"));
        stalled(pending.as_mut(), &peer, 1).await;
        peer.deliver(&link, c, &started(1, "p"), 3).unwrap();
        assert!(account(&store).leaving.is_some());
        unknown(pending.await);
    });
    assert!(account(&store).leaving.is_none());
    assert_eq!(
        account(&store).sessions["n-a"].turn.as_ref().unwrap().stage,
        account_authority::Stage::Began
    );
    assert_eq!(peer.bytes(), 1);
    written(run(link.lookup("p")));
}

#[test]
fn replaced_owner_never_resumes_a_send() {
    for taken in [0, 1] {
        let (store, link) = setup(Some("w"));
        let peer = Machine::new(&store, None);
        open(&link, &peer, "replace", vec![worker(0)]).unwrap();
        peer.stall_after(taken);
        let a = commit(&store, "p", Action::Prompt("text".into()));
        let result = run(async {
            let mut pending = std::pin::pin!(link.write(&a, "text"));
            stalled(pending.as_mut(), &peer, taken).await;
            store.replace_owner();
            peer.resume();
            pending.await
        });
        if taken == 0 {
            waiting(result, "p");
            assert!(store.proof("p").unwrap().contains("replaced"));
        } else {
            unknown(result);
        }
        assert_eq!(peer.bytes(), taken);
        assert!(peer.commands().is_empty());
        assert!(!store.leased());
    }
}

#[path = "link/silence.rs"]
mod silence;
mod recovery {
    use super::*;
    fn ended(seq: u64, id: &str) -> String {
        event(
            seq,
            json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
        )
    }
    fn snap(epoch: &str, seq: u64, state: &str) -> String {
        let mut w = worker(0);
        w["worker_epoch"] = json!(epoch);
        w["last_runtime_seq"] = json!(seq);
        w["state"] = json!(state);
        frame(json!({"type":"snapshot","worker":w}))
    }
    #[test]
    fn u5_unknown_prompt_reviewed_after_the_next_binding() {
        let (store, link) = setup(Some("w"));
        let peer = Machine::new(&store, None);
        let c = open(&link, &peer, "x", vec![worker(0)]).unwrap();
        let a = commit(&store, "a", Action::Prompt("t".into()));
        unknown(run(link.write(&a, "t")));
        peer.deliver(&link, c, &snap("w", 1, "exited"), 3).unwrap();
        assert!(!store.view("n-a").unwrap().unwrap().exited);
        link.confirm_gone(&session("n-a", Some("w"))).unwrap();
        let mut next = session("n-a", None);
        next.epoch += 1;
        link.bind(next).unwrap();
        link.confirm_review(&a).unwrap();
        assert!(account(&store).sessions["n-a"].turn.is_none());
        unknown(run(link.lookup("a")));
        let s = store.approve(Request {
            attempt: Attempt {
                session: "n-a".into(),
                epoch: 3,
                number: 0,
                attempt_id: "again".into(),
            },
            action: Action::Start,
        });
        unknown(run(link.start(&s)));
        assert_eq!(peer.commands().len(), 2);
    }
    #[test]
    fn t1_kill_after_commit_before_the_account_hears_of_the_end() {
        let (store, link) = setup(Some("w"));
        let peer = Machine::new(&store, None);
        let c = open(&link, &peer, "x", vec![worker(0)]).unwrap();
        let a = commit(&store, "a", Action::Prompt("t".into()));
        unknown(run(link.write(&a, "t")));
        peer.deliver(&link, c, &started(1, "a"), 3).unwrap();
        store.fail_commit(Edge::After);
        assert_eq!(
            peer.deliver(&link, c, &ended(2, "a"), 4),
            Err(Error::Storage)
        );
        assert!(store.pending_report().unwrap().is_some());
        let next = store.link();
        let c = open(&next, &peer, "y", vec![worker(2)]).unwrap();
        assert!(store.pending_report().unwrap().is_none());
        assert!(account(&store).sessions["n-a"].turn.is_none());
        peer.deliver(&next, c, &ended(2, "a"), 5).unwrap();
        let b = commit(&store, "b", Action::Prompt("u".into()));
        let out = run(next.write(&b, "u"));
        unknown(out);
        assert_eq!(peer.commands().len(), 2);
        assert!(
            account(&store).sessions["n-a"]
                .turn
                .as_ref()
                .is_none_or(|t| t.attempt.id != "a")
        );
    }
    fn t2(raws: &[String], taken: usize, refused: bool) {
        let (store, link) = setup(Some("w"));
        let peer = Machine::new(&store, None);
        let c = open(&link, &peer, "x", vec![worker(0)]).unwrap();
        let a = commit(&store, "a", Action::Prompt("t".into()));
        peer.stall_after(taken);
        let out = run(async {
            let mut p = std::pin::pin!(link.write(&a, "t"));
            stalled(p.as_mut(), &peer, taken).await;
            for raw in raws {
                peer.deliver(&link, c, raw, 3).unwrap();
            }
            peer.resume();
            p.await
        });
        let alive = peer.deliver(&link, c, &frame(json!({"type":"heartbeat"})), 5);
        alive.unwrap();
        if refused {
            assert!(matches!(out, Outcome::NotWritten(_)));
            assert_eq!(peer.bytes(), 0);
            assert!(store.proof("a").unwrap().contains("caller"));
        } else {
            unknown(out);
            assert_eq!(peer.commands().len(), 1);
        }
    }
    fn usage(seq: u64) -> String {
        event(seq, json!({"event":"context_usage","used":seq,"size":9}))
    }
    #[test]
    fn own_event_does_not_truncate_a_partial_frame() {
        t2(&[usage(1)], 1, false);
    }
    /// A new worker reports its state and its thread while its first prompt
    /// is on the way. That must not hand the prompt back to the person.
    #[test]
    fn t2_own_event_before_the_first_byte() {
        t2(&[usage(1)], 0, false);
        let status = event(1, json!({"event":"status","state":"running"}));
        let thread = json!({"event":"agent_session_id","agent_session_id":"t"});
        t2(&[status, event(2, thread)], 0, false);
    }
    #[test]
    fn a_turn_of_its_own_before_the_first_byte_refuses_the_prompt() {
        t2(&[started(1, "own")], 0, true);
        t2(&[usage(1), snap("w", 2, "crashed")], 0, true);
    }
    #[test]
    fn a_missing_event_before_the_first_byte_refuses_the_prompt() {
        t2(&[usage(3)], 0, true);
    }
    /// The trace is no part of the question whether the prompt may leave.
    #[test]
    fn a_trace_that_is_read_once_does_not_refuse_the_prompt() {
        let (store, link) = setup(Some("w"));
        let peer = Machine::new(&store, None);
        let c = open(&link, &peer, "x", vec![worker(0)]).unwrap();
        let a = commit(&store, "a", Action::Prompt("t".into()));
        let context = json!({"traceparent":"parent","correlation_id":"one"});
        store.carry_once(serde_json::from_value(json!({"context":context})).unwrap());
        peer.stall_after(0);
        unknown(run(async {
            let mut p = std::pin::pin!(link.write(&a, "t"));
            stalled(p.as_mut(), &peer, 0).await;
            peer.deliver(&link, c, &usage(1), 3).unwrap();
            peer.resume();
            p.await
        }));
        assert_eq!(peer.commands()[0]["trace"]["context"], context);
    }
    /// The ledger walks the turns of a worker for its old questions. Frames
    /// that arrive while the prompt waits must not repeat that.
    #[test]
    fn old_questions_are_asked_once_for_one_prompt() {
        let (store, link) = setup(Some("w"));
        store.questions_over();
        let peer = Machine::new(&store, None);
        let mut listed = worker(0);
        listed["pending_permissions"] = json!(["old"]);
        let c = open(&link, &peer, "x", vec![listed]).unwrap();
        let a = commit(&store, "a", Action::Prompt("t".into()));
        store.questions_over();
        peer.stall_after(0);
        unknown(run(async {
            let mut p = std::pin::pin!(link.write(&a, "t"));
            stalled(p.as_mut(), &peer, 0).await;
            for n in 1..=5 {
                peer.deliver(&link, c, &usage(n), 3).unwrap();
                stalled(p.as_mut(), &peer, 0).await;
            }
            peer.resume();
            p.await
        }));
        assert_eq!(peer.commands().len(), 1);
        // Once for the prompt and once by the intake of each event.
        assert_eq!(store.questions_over(), 1 + 5);
    }
    /// A worker reports one change of its options twice in a row.
    #[test]
    fn repeated_options_before_the_first_byte() {
        for (value, refused) in [("narrow", false), ("wide", true)] {
            let options = |seq, value| {
                event(
                    seq,
                    json!({"event":"config_options","options":[{"id":"mode","currentValue":value}]}),
                )
            };
            let (store, link) = setup(Some("w"));
            let peer = Machine::new(&store, None);
            let connection = open(&link, &peer, "first", vec![worker(0)]).unwrap();
            peer.deliver(&link, connection, &options(1, "narrow"), 3)
                .unwrap();
            let turn = commit(&store, "turn", Action::Prompt("hello".into()));
            let before = peer.bytes();
            peer.stall_after(before);
            let out = run(async {
                let mut write = std::pin::pin!(link.write(&turn, "hello"));
                std::future::poll_fn(|cx| {
                    assert!(write.as_mut().poll(cx).is_pending());
                    std::task::Poll::Ready(())
                })
                .await;
                peer.deliver(&link, connection, &options(2, value), 4)
                    .unwrap();
                peer.resume();
                write.await
            });
            assert_eq!(matches!(out, Outcome::NotWritten(_)), refused, "{out:?}");
        }
    }
    #[test]
    fn t2b_own_snapshot_before_the_first_byte() {
        t2(&[snap("w", 1, "running")], 0, false);
        // Ahead of the events that arrived: those must come first.
        t2(&[snap("w", 2, "running")], 0, true);
    }
    #[test]
    fn t3_killed_worker_can_be_replaced() {
        let (store, link) = setup(Some("w"));
        let peer = Machine::new(&store, None);
        let c = open(&link, &peer, "x", vec![worker(0)]).unwrap();
        peer.deliver(&link, c, &snap("w", 1, "crashed"), 2).unwrap();
        assert!(link.confirm_gone(&session("n-a", Some("w"))).is_err());
        peer.deliver(&link, c, &snap("w", 1, "exited"), 3).unwrap();
        assert!(!store.view("n-a").unwrap().unwrap().exited);
        link.confirm_gone(&session("n-a", Some("w"))).unwrap();
        let mut next = session("n-a", None);
        next.epoch += 1;
        let bound = link.bind(next);
        assert_eq!(bound, Ok(()));
        assert!(account(&store).sessions["n-a"].start.is_none());
    }
    #[test]
    fn bf_lost_stop_ack_blocks_only_its_turn() {
        let (store, link) = setup(Some("w"));
        let peer = Machine::new(&store, None);
        let c = open(&link, &peer, "first", vec![worker(0)]).unwrap();
        let a = commit(&store, "a", Action::Prompt("t".into()));
        unknown(run(link.write(&a, "t")));
        peer.deliver(&link, c, &started(1, "a"), 3).unwrap();
        let stop = commit(&store, "stop-a", Action::Cancel);
        unknown(run(link.stop(&stop)));
        link.disconnect(c).unwrap();
        let c = open(&link, &peer, "again", vec![worker(1)]).unwrap();
        let duplicate = commit(&store, "stop-a-again", Action::Cancel);
        waiting(run(link.stop(&duplicate)), "waiting-attempt");
        peer.deliver(&link, c, &ended(2, "a"), 4).unwrap();
        unknown(run(link.lookup("stop-a")));
        let b = commit(&store, "b", Action::Prompt("u".into()));
        unknown(run(link.write(&b, "u")));
        peer.deliver(&link, c, &started(3, "b"), 5).unwrap();
        let stop = commit(&store, "stop-b", Action::Cancel);
        unknown(run(link.stop(&stop)));
        assert_eq!(
            peer.commands()
                .iter()
                .filter(|c| c["command"] == "cancel_turn")
                .count(),
            2
        );
    }

    #[test]
    fn bf_last_snapshot_survives_reconnect_until_replay() {
        let (store, link) = setup(Some("w"));
        let peer = Machine::new(&store, None);
        let c = open(&link, &peer, "first", vec![worker(0)]).unwrap();
        let a = commit(&store, "a", Action::Prompt("t".into()));
        unknown(run(link.write(&a, "t")));
        peer.deliver(&link, c, &snap("w", 3, "exited"), 3).unwrap();
        assert!(!store.view("n-a").unwrap().unwrap().exited);
        link.confirm_gone(&session("n-a", Some("w"))).unwrap();
        link.disconnect(c).unwrap();
        drop(link);
        let link = store.link();
        let mut next = session("n-a", None);
        next.epoch += 1;
        assert!(link.bind(next.clone()).is_err());
        let c = open(&link, &peer, "again", vec![worker(1)]).unwrap();
        peer.deliver(&link, c, &started(1, "a"), 4).unwrap();
        assert!(link.bind(next.clone()).is_err());
        peer.deliver(&link, c, &ended(2, "a"), 5).unwrap();
        written(run(link.lookup("a")));
        assert!(account(&store).sessions["n-a"].turn.is_none());
        link.bind(next).unwrap();
    }
    #[test]
    fn t4_stop_works_in_two_turns() {
        let (store, link) = setup(Some("w"));
        let peer = Machine::new(&store, None);
        let c = open(&link, &peer, "x", vec![worker(0)]).unwrap();
        let mut seq = 1;
        for id in ["a", "b"] {
            let a = commit(&store, id, Action::Prompt("t".into()));
            unknown(run(link.write(&a, "t")));
            peer.deliver(&link, c, &started(seq, id), 3).unwrap();
            let stop = commit(&store, &format!("stop-{id}"), Action::Cancel);
            unknown(run(link.stop(&stop)));
            peer.deliver(
                &link,
                c,
                &ack(&format!("stop-{id}"), true).replace(
                    "\"reason\":\"unhanded: machine floor refused\"",
                    "\"reason\":null",
                ),
                3,
            )
            .unwrap();
            peer.deliver(&link, c, &ended(seq + 1, id), 4).unwrap();
            written(run(link.lookup(&format!("stop-{id}"))));
            seq += 2;
        }
        assert_eq!(
            peer.commands()
                .iter()
                .filter(|c| c["command"] == "cancel_turn")
                .count(),
            2
        );
    }
    #[test]
    fn t5_failed_launch_leaves_a_way_on() {
        let (store, link) = setup(None);
        let peer = Machine::new(&store, None);
        let c = open(&link, &peer, "x", vec![]).unwrap();
        let a = commit(&store, "s1", Action::Start);
        unknown(run(link.start(&a)));
        peer.deliver(
            &link,
            c,
            &ack("ensure:n-a", false).replace(
                "unhanded: machine floor refused",
                "provider package missing",
            ),
            3,
        )
        .unwrap();
        let review = link.confirm_review(&a);
        let b = commit(&store, "s2", Action::Start);
        unknown(run(link.start(&b)));
        assert_eq!(review, Ok(()));
        assert_eq!(peer.commands().len(), 2);
        unknown(run(link.lookup("s1")));
    }
    #[test]
    fn t6_resume_after_reconnect_with_the_machines_placeholder() {
        let (store, link) = setup(Some("w"));
        let peer = Machine::new(&store, None);
        let c = open(&link, &peer, "x", vec![worker(0)]).unwrap();
        peer.deliver(
            &link,
            c,
            &event(1, json!({"event":"status","state":"exited"})),
            3,
        )
        .unwrap();
        link.disconnect(c).unwrap();
        let mut next = session("n-a", None);
        next.epoch += 1;
        link.bind(next).unwrap();
        let mut w = worker(0);
        w["worker_epoch"] = json!("broker-n-a");
        w["last_runtime_seq"] = json!(0);
        w["state"] = json!("crashed");
        open(&link, &peer, "y", vec![w]).unwrap();
        let a = store.approve(Request {
            attempt: Attempt {
                session: "n-a".into(),
                epoch: 3,
                number: 0,
                attempt_id: "again".into(),
            },
            action: Action::Start,
        });
        let out = run(link.start(&a));
        unknown(out);
        assert_eq!(peer.commands().len(), 1);
    }
}

#[test]
fn only_a_person_can_retire_a_missing_exact_worker() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let current = session("n-a", Some("w"));
    let c = open(&link, &peer, "live", vec![worker(0)]).unwrap();
    assert!(link.confirm_gone(&current).is_err());
    link.disconnect(c).unwrap();
    assert!(link.confirm_gone(&current).is_err());
    open(&link, &peer, "empty", vec![]).unwrap();
    assert!(link.confirm_gone(&session("n-a", Some("other"))).is_err());
    let mut next = session("n-a", None);
    next.epoch += 1;
    assert!(link.bind(next.clone()).is_err());
    link.confirm_gone(&current).unwrap();
    assert!(account(&store).sessions["n-a"].start.is_none());
    link.bind(next).unwrap();
    assert!(link.confirm_gone(&current).is_err());
}

#[test]
fn permission_ack_settles_only_the_named_control_once() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "answer", vec![worker(0)]).unwrap();
    peer.deliver(&link,c,&event(1,json!({"event":"permission_request","request_id":"request","tool_call":{},"options":[]})),3).unwrap();
    let a = permission(&store);
    unknown(run(link.answer(&a)));
    let raw = ack("permit", true).replace("unhanded: machine floor refused", "");
    peer.deliver(&link, c, &raw.replace("n-a", "n-b"), 4)
        .unwrap();
    unknown(run(link.lookup("permit")));
    for _ in 0..2 {
        peer.deliver(&link, c, &raw, 5).unwrap();
    }
    written(run(link.answer(&a)));
    assert_eq!(peer.commands().len(), 1);
    assert_eq!(
        store
            .inbox()
            .iter()
            .filter(|(id, _)| id == "permit")
            .count(),
        1
    );
}

#[test]
fn an_unhanded_report_survives_the_commit_cut_without_a_second_ack() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "original", vec![worker(0)]).unwrap();
    let a = commit(&store, "a", Action::Prompt("hello".into()));
    unknown(run(link.write(&a, "hello")));
    store.fail_commit(Edge::After);
    assert_eq!(
        peer.deliver(&link, c, &ack("a", false), 3),
        Err(Error::Storage)
    );
    assert!(account(&store).sessions["n-a"].turn.is_some());
    let next = store.link();
    open(&next, &peer, "reopen", vec![worker(0)]).unwrap();
    assert!(account(&store).sessions["n-a"].turn.is_none());
    waiting(run(next.lookup("a")), "a");
    assert_eq!(peer.commands().len(), 1);
}

#[test]
fn a_worker_lost_before_ready_can_be_reviewed_after_binding_its_snapshot() {
    let (store, link) = setup(None);
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "launch", vec![]).unwrap();
    let a = commit(&store, "launch", Action::Start);
    unknown(run(link.start(&a)));
    let mut w = worker(0);
    w["last_runtime_seq"] = json!(0);
    w["launch"] = json!(session("n-a", None).launch);
    peer.deliver(&link, c, &frame(json!({"type":"snapshot","worker":w})), 3)
        .unwrap();
    assert_eq!(
        store
            .view("n-a")
            .unwrap()
            .unwrap()
            .binding
            .worker
            .as_deref(),
        Some("w")
    );
    w["state"] = json!("exited");
    w["last_runtime_seq"] = json!(0);
    peer.deliver(&link, c, &frame(json!({"type":"snapshot","worker":w})), 3)
        .unwrap();

    assert!(account(&store).sessions["n-a"].start.is_some());
    link.confirm_gone(&session("n-a", Some("w"))).unwrap();
    assert!(account(&store).sessions["n-a"].start.is_none());
    let mut next = session("n-a", None);
    next.epoch += 1;
    assert!(link.bind(next.clone()).is_err());
    link.confirm_review(&a).unwrap();
    link.bind(next).unwrap();
    let b = store.approve(Request {
        attempt: Attempt {
            epoch: 3,
            attempt_id: "fresh".into(),
            ..a
        },
        action: Action::Start,
    });
    unknown(run(link.start(&b)));
    assert_eq!(peer.commands().len(), 2);
}

#[test]
fn a_dead_snapshot_cannot_bind_but_the_unknown_start_can_be_reviewed() {
    let (store, link) = setup(None);
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "launch", vec![]).unwrap();
    let a = commit(&store, "launch", Action::Start);
    unknown(run(link.start(&a)));
    let mut w = worker(0);
    w["state"] = json!("exited");
    w["last_runtime_seq"] = json!(0);
    peer.deliver(&link, c, &frame(json!({"type":"snapshot","worker":w})), 3)
        .unwrap();
    assert!(link.bind(session("n-a", Some("w"))).is_err());
    assert!(account(&store).sessions["n-a"].start.is_some());
    let view = store.view("n-a").unwrap().unwrap();
    assert!(view.binding.worker.is_none() && !view.exited);
    link.confirm_review(&a).unwrap();
    assert!(account(&store).sessions["n-a"].start.is_none());
    let b = commit(&store, "fresh", Action::Start);
    unknown(run(link.start(&b)));
    assert_eq!(peer.commands().len(), 2);
}

#[test]
fn a_placeholder_is_not_proof_but_allows_personal_confirmation() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let mut w = worker(0);
    w["worker_epoch"] = json!("broker-n-a");
    w["last_runtime_seq"] = json!(0);
    w["state"] = json!("exited");
    open(&link, &peer, "placeholder", vec![w]).unwrap();
    assert!(account(&store).sessions["n-a"].start.is_some());
    link.confirm_gone(&session("n-a", Some("w"))).unwrap();
    assert!(account(&store).sessions["n-a"].start.is_none());
}
#[path = "link/workers.rs"]
mod workers;

#[test]
fn optional_frames_and_private_replies_do_not_break_a_proven_line() {
    let (store, link) = setup(None);
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "a", vec![]).unwrap();
    let secret=json!({"type":"event","event":{"event":"login_challenge","request_id":"first","provider":"codex",
         "verification_url":"https://example.invalid","user_code":"synthetic","input_required":false,"secret_input":false,"expires_at_ms":1}}).to_string();
    peer.deliver(&link, c, &secret, 2).unwrap();
    assert!(store.kept().is_empty());
    peer.allow_google();
    for text in [
        "matrix.egress_facts.v1:{}",
        r#"{"type":"future"}"#,
        r#"{"type":"runtime","frame":{"type":"future_frame"}}"#,
    ] {
        peer.deliver(&link, c, text, 3).unwrap();
    }
    assert_eq!(store.kept(), ["unknown frame"; 2]);
    assert!(link.floor_reader()(machine_link::Vendor::Google).is_err());
    let request = || machine_wire::MachineCommand::CancelLoginRequest {
        request_id: "cancel".into(),
        login_request_id: "first".into(),
    };
    link.login(c, request()).unwrap();
    assert_eq!(
        peer.sent().last().unwrap()["command"]["command"],
        "cancel_login_request"
    );
    assert!(
        link.login(
            c,
            machine_wire::MachineCommand::SubmitLoginCode {
                request_id: "first".into(),
                code: "private".into()
            }
        )
        .is_err()
    );
    assert!(
        peer.deliver(&link, c, r#"{"type":"future","machine_id":"different"}"#, 4)
            .is_err()
    );
    assert!(link.login(c, request()).is_err());
}

#[test]
fn pre_spawn_refusal_requires_the_exact_launch_and_line() {
    for case in [
        "codex",
        "antigravity",
        "suffix",
        "other",
        "late",
        "release",
        "default",
        "login",
        "worker",
        "crashed_then_placeholder",
        "event_without_snapshot",
        "generation",
        "prefix",
    ] {
        let store = Store::default();
        let link = store.link();
        link.enroll(enrollment()).unwrap();
        let mut binding = session("n-a", None);
        let mut w = worker(0);
        let launch = &mut binding.launch;
        launch.provider = if case == "antigravity" {
            "antigravity"
        } else {
            "codex"
        }
        .into();
        launch.generation = if case == "generation" {
            "other"
        } else {
            "fixture"
        }
        .into();
        if case != "default" {
            launch.provider_account_id = "00000000-0000-0000-0000-000000000001"
                .to_string()
                .try_into()
                .unwrap();
        }
        launch.provider_auth_generation = (case != "login").then_some(1);
        store.route(launch);
        w["generation"] = json!(launch.generation);
        w["launch"] = json!(launch);
        let peer = Machine::new(&store, None);
        peer.allow_google();
        let connect = |id: &str| {
            let c = link.connect(peer.clone(), challenge(id), 0).unwrap();
            let mut h = hello(id);
            if case != "release" {
                h["hello"]["host_build"] = json!("0.1.0");
            }
            peer.deliver(&link, c, &h.to_string(), 1).unwrap();
            peer.deliver(&link, c, &inventory(vec![]), 2).unwrap();
            c
        };
        let mut c = connect("start");
        link.bind(binding).unwrap();
        let reason = match case {
            "prefix" => "unhanded: refused",
            "suffix" => "session Provider auth replica is missing ",
            "other" => "exited before readiness",
            "antigravity" => "machine_floor_missing_policy",
            _ => "session Provider auth replica is missing",
        };
        peer.refuse_start(reason, case == "crashed_then_placeholder");
        let a = commit(&store, "launch", Action::Start);
        unknown(run(link.start(&a)));
        let mut replies = peer.replies();
        let reply = replies.pop().unwrap();
        if case == "late" {
            c = connect("replacement");
        }
        if case == "event_without_snapshot" {
            peer.deliver(
                &link,
                c,
                &event(0, json!({"event":"status","state":"crashed"})),
                3,
            )
            .unwrap();
        }
        if case == "crashed_then_placeholder" {
            w["state"] = json!("crashed");
            peer.deliver(&link, c, &frame(json!({"type":"snapshot","worker":w})), 3)
                .unwrap();
            peer.deliver(&link, c, &replies.pop().unwrap(), 3).unwrap();
        }
        if case == "worker" {
            peer.deliver(&link, c, &frame(json!({"type":"snapshot","worker":w})), 3)
                .unwrap();
        }
        peer.deliver(&link, c, &reply, 4).unwrap();
        assert_eq!(
            matches!(run(link.lookup("launch")), Outcome::NotWritten(_)),
            matches!(case, "codex" | "antigravity"),
            "{case}"
        );
    }
}

#[test]
fn floor_follows_the_live_socket_before_declaration_and_each_start() {
    for provider in [
        "antigravity",
        "antigravity.google",
        "matrix-pi-gemini",
        "matrix-pi.google",
    ] {
        let store = Store::default();
        let link = store.link();
        link.enroll(enrollment()).unwrap();
        let mut binding = session("n-a", None);
        binding.launch.provider = provider.into();
        store.route(&binding.launch);
        let peer = Machine::new(&store, None);
        let c = open(&link, &peer, "old", vec![]).unwrap();
        let check = link.floor_reader();
        let read = || check(machine_link::Vendor::Google);
        assert_eq!(link.bind(binding.clone()), Err(Error::Untrusted));
        peer.allow_google();
        link.bind(binding).unwrap();
        assert!(read().is_ok());
        let next = Machine::new(&store, None);
        let live = open(&link, &next, "new", vec![]).unwrap();
        assert!(read().is_err());
        let a = commit(&store, "a", Action::Start);
        waiting(run(link.start(&a)), "waiting-floor");
        assert!(store.receipt("a").unwrap().is_none());
        assert!(next.commands().is_empty());
        next.allow_google();
        assert_eq!(
            link.receive(c, machine_link::FLOOR_PREFIX, 4),
            Err(Error::Stale)
        );
        assert!(read().is_ok());
        unknown(run(link.start(&a)));
        assert_eq!(next.commands().len(), 1);
        link.disconnect(live).unwrap();
        assert!(read().is_err());
    }
}

#[test]
fn floor_revocation_during_a_blocked_prompt_stops_the_first_byte() {
    let store = Store::default();
    let link = store.link();
    link.enroll(enrollment()).unwrap();
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "google", vec![]).unwrap();
    let mut binding = session("n-a", None);
    binding.launch.provider = "antigravity".into();
    store.route(&binding.launch);
    peer.allow_google();
    link.bind(binding.clone()).unwrap();
    unknown(run(link.start(&commit(&store, "launch", Action::Start))));
    binding.worker = Some("w".into());
    link.bind(binding.clone()).unwrap();
    let mut w = worker(0);
    w["launch"] = json!(binding.launch);
    peer.deliver(&link, c, &frame(json!({"type":"snapshot","worker":w})), 3)
        .unwrap();
    peer.deliver(
        &link,
        c,
        &event(0, json!({"event":"status","state":"running"})),
        4,
    )
    .unwrap();
    let bytes = peer.bytes();
    let a = commit(&store, "p", Action::Prompt("text".into()));
    link.receive(c, machine_link::FLOOR_PREFIX, 5).unwrap();
    waiting(run(link.write(&a, "text")), "waiting-floor");
    assert!(store.receipt("p").unwrap().is_none());
    peer.allow_google();
    peer.stall_after(bytes);
    let result = run(async {
        let mut p = std::pin::pin!(link.write(&a, "text"));
        std::future::poll_fn(|cx| {
            assert!(p.as_mut().poll(cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        link.receive(c, machine_link::FLOOR_PREFIX, 6).unwrap();
        peer.resume();
        p.await
    });
    assert!(matches!(result, Outcome::NotWritten(_)));
    assert_eq!(peer.bytes(), bytes);
    assert_eq!(peer.commands().len(), 1);
}

#[test]
fn anthropic_is_closed_in_the_link_even_with_google_evidence() {
    for provider in [
        "claude-code",
        "claude-code.anthropic",
        "claude-code.anthropic.subscription",
        "matrix-pi-anthropic",
        "matrix-pi.anthropic",
        "Claude",
        "Claude-DeepSeek",
        "ANTHROPIC",
    ] {
        let store = Store::default();
        let link = store.link();
        link.enroll(enrollment()).unwrap();
        let mut binding = session("n-a", None);
        binding.launch.provider = provider.into();
        store.route(&binding.launch);
        let peer = Machine::new(&store, None);
        open(&link, &peer, "line", vec![]).unwrap();
        peer.allow_google();
        assert_eq!(
            link.bind(binding.clone()),
            Err(Error::Untrusted),
            "{provider}"
        );
        binding.worker = Some("w".into());
        assert_eq!(link.bind(binding), Err(Error::Untrusted), "{provider}");
        assert!(peer.commands().is_empty());
    }
}

#[test]
fn anthropic_pin_and_restored_start_cannot_use_google_or_bypass_cutover() {
    use machine_link::Vendor;
    let (store, link) = setup(None);
    let peer = Machine::new(&store, None);
    open(&link, &peer, "line", vec![]).unwrap();
    store.pin_vendor(Vendor::Anthropic);
    let check = link.floor_reader();
    peer.allow_google();
    assert!(check(Vendor::Google).is_ok());
    assert_eq!(check(Vendor::Anthropic), Err("No fresh observation".into()));
    assert_eq!(link.bind(session("n-a", None)), Err(Error::Untrusted));
    peer.allow_anthropic();
    // Only the opened build passes the floor, and only once it is confirmed.
    if cfg!(feature = "claude-open") {
        assert_eq!(check(Vendor::Anthropic), Ok(()));
        return;
    }
    assert_eq!(
        check(Vendor::Anthropic),
        Err("Provider not admitted".into())
    );
    assert_eq!(link.bind(session("n-a", None)), Err(Error::Untrusted));
    let a = commit(&store, "start", Action::Start);
    waiting(run(link.start(&a)), "waiting-floor");
    assert!(store.receipt("start").unwrap().is_none());
    assert!(peer.commands().is_empty());
}

#[test]
fn google_login_checks_the_current_floor_for_begin_and_code() {
    let (store, link) = setup(None);
    let peer = Machine::new(&store, None);
    let conn = open(&link, &peer, "a", vec![]).unwrap();
    let begin = |method: &str| {
        serde_json::from_value(json!({"command":"begin_native_login","provider":"antigravity","request_id":"first","account_id":"11111111-2222-3333-4444-555555555555","spec":{"generation":1,"method":method,"provider_version":"v","generation_digest":"d"}})).unwrap()
    };
    let code = || machine_wire::MachineCommand::SubmitLoginCode {
        request_id: "first".into(),
        code: "sample".into(),
    };
    assert!(link.login(conn, begin("google-subscription")).is_err());
    peer.allow_google();
    assert!(link.login(conn, begin("chatgpt-subscription")).is_err());
    link.login(conn, begin("google-subscription")).unwrap();
    peer.deliver(&link, conn, "matrix.egress_facts.v1:{}", 3)
        .unwrap();
    assert!(link.login(conn, code()).is_err());
    peer.allow_google();
    link.login(conn, code()).unwrap();
    assert_eq!(
        peer.sent().last().unwrap()["command"]["command"],
        "submit_login_code"
    );
}

#[test]
fn ended_workers_free_live_slots_on_one_line() {
    let store = Store::with_large_history(true);
    let link = store.link();
    link.enroll(enrollment()).unwrap();
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "line", vec![]).unwrap();
    for i in 1..=67 {
        let id = format!("n-{i}");
        link.bind(session(&id, None)).unwrap();
        let approve = |key: &str, action| {
            store.approve(Request {
                attempt: Attempt {
                    number: 0,
                    attempt_id: format!("{key}{i}"),
                    session: id.clone(),
                    epoch: 2,
                },
                action,
            })
        };
        unknown(run(link.start(&approve("s", Action::Start))));
        let mut w = worker(0);
        w["session_id"] = json!(id);
        w["launch"] = json!(session(&id, None).launch);
        let send = |body| peer.deliver(&link, c, &frame(body), 3 + i).unwrap();
        send(json!({"type":"snapshot","worker":w}));
        let event = |seq: u64, body: Value| {
            send(
                json!({"type":"worker_event","session_id":id,"worker_epoch":"w","runtime_seq":seq,"event":body}),
            )
        };
        event(1, json!({"event":"status","state":"running"}));
        assert!(!store.view(&id).unwrap().unwrap().worker_fault, "{id}");
        unknown(run(
            link.write(&approve("p", Action::Prompt("x".into())), "x")
        ));
        let t = format!("p{i}");
        event(
            2,
            json!({"event":"turn_started","turn_id":t,"command_id":t}),
        );
        event(
            3,
            json!({"event":"turn_ended","turn_id":t,"stop_reason":"EndTurn"}),
        );
        event(4, json!({"event":"status","state":"exited"}));
        w["state"] = json!("exited");
        w["last_runtime_seq"] = json!(4);
        send(json!({"type":"snapshot","worker":w}));
        event(5, json!({"event":"status","state":"exited"}));
        let v = store.view(&id).unwrap().unwrap();
        assert!(v.exited && v.position == 5, "{id}");
    }
    assert_eq!(peer.commands().len(), 134);
}

#[test]
fn full_live_worker_table_holds_start_until_a_slot_opens() {
    let (store, link) = setup(None);
    let peer = Machine::new(&store, None);
    let workers: Vec<_> = (0..64)
        .map(|n| {
            let mut w = worker(0);
            let id = format!("n-{n}");
            w["session_id"] = json!(id);
            w["launch"] = json!(session(&id, None).launch);
            w
        })
        .collect();
    let mut ended = workers[0].clone();
    let c = open(&link, &peer, "full", workers).unwrap();
    let a = commit(&store, "new", Action::Start);
    waiting(run(link.start(&a)), "waiting-worker-limit");
    assert!(store.view("n-a").unwrap().unwrap().worker_limit);
    assert!(peer.commands().is_empty());
    ended["state"] = json!("exited");
    peer.deliver(
        &link,
        c,
        &frame(json!({"type":"snapshot","worker":ended})),
        5,
    )
    .unwrap();
    unknown(run(link.start(&a)));
    assert!(!store.view("n-a").unwrap().unwrap().worker_limit);
    assert_eq!(peer.commands().len(), 1);
}

#[test]
fn ck_inflight_start_reserves_the_last_slot_until_refusal() {
    let (store, link) = setup(None);
    link.bind(session("n-b", None)).unwrap();
    let peer = Machine::new(&store, None);
    let workers = (0..63)
        .map(|i| {
            let mut w = worker(0);
            let id = format!("n-{i}");
            w["session_id"] = json!(id);
            w["launch"] = json!(session(&id, None).launch);
            w
        })
        .collect();
    let c = open(&link, &peer, "line", workers).unwrap();
    let a = commit(&store, "first", Action::Start);
    unknown(run(link.start(&a)));
    let b = store.approve(Request {
        attempt: Attempt {
            number: 0,
            attempt_id: "second".into(),
            session: "n-b".into(),
            epoch: 2,
        },
        action: Action::Start,
    });
    waiting(run(link.start(&b)), "waiting-worker-limit");
    assert!(store.view("n-b").unwrap().unwrap().worker_limit);
    assert_eq!(peer.commands().len(), 1);
    peer.deliver(&link,c,&frame(json!({"type":"command_ack","session_id":"n-a","command_id":"ensure:n-a","accepted":false,"reason":"provider package missing"})),5).unwrap();
    unknown(run(link.start(&b)));
    assert_eq!(peer.commands().len(), 2);
}
#[path = "link/gateway.rs"]
mod gateway;

#[test]
fn steer_is_numbered_once_for_the_exact_live_turn() {
    for (epoch, turn, able, held) in [
        ("other", "a", true, false),
        ("w", "other", true, false),
        ("w", "a", false, false),
        ("w", "a", true, true),
        ("w", "a", true, false),
    ] {
        let (store, link) = setup(Some("w"));
        let peer = Machine::new(&store, None);
        let mut w = worker(0);
        w["supports_current_turn"] = json!(able);
        let c = open(&link, &peer, "active", vec![w]).unwrap();
        let a = commit(&store, "a", Action::Prompt("hello".into()));
        unknown(run(link.write(&a, "hello")));
        peer.deliver(&link, c, &started(1, "a"), 3).unwrap();
        let action: Action =
            serde_json::from_value(json!({"Steer":{"worker":epoch,"turn":turn,"text":"more"}}))
                .unwrap();
        let b = commit(&store, "b", action);
        if held {
            store.pause();
        }
        let before = peer.bytes();
        let outcome = run(link.steer(&b, epoch, turn, "more"));
        if epoch != "w" || turn != "a" || !able || held {
            assert!(matches!(outcome, Outcome::NotWritten(_)));
            assert_eq!(peer.bytes(), before);
            continue;
        }
        unknown(outcome);

        unknown(run(link.steer(&b, epoch, turn, "more")));
        assert_eq!(peer.commands().len(), 2);
        let command = &peer.commands()[1];
        assert_eq!(command["command"], "steer");
        assert_eq!(command["turn_id"], "a");
        assert_eq!(command["worker_epoch"], "w");
        assert_eq!(command["cmid"], "b");
        assert_eq!(
            account(&store).sessions["n-a"]
                .more
                .as_ref()
                .unwrap()
                .attempt
                .number,
            b.number
        );
        peer.deliver(&link, c, &ack("other", false), 5).unwrap();
        unknown(run(link.lookup("b")));
        let refusal = ack("b", false).replace(
            "unhanded: machine floor refused",
            "current turn is unavailable",
        );
        peer.deliver(&link, c, &refusal, 6).unwrap();
        assert!(matches!(run(link.lookup("b")), Outcome::NotWritten(_)));
        assert!(account(&store).sessions["n-a"].more.is_none());
    }
}

/// A Machine that got another credential marks its busy workers for a
/// replacement. Until they are idle the turn and its controls stay theirs.
#[test]
fn a_worker_to_be_replaced_keeps_the_controls_of_its_turn() {
    for (version, more) in [(1, false), (2, true)] {
        let (store, link) = setup(Some("w"));
        let peer = Machine::new(&store, None);
        let mut w = worker(0);
        w["delivery_controls"]["version"] = json!(version);
        let c = open(&link, &peer, "active", vec![w.clone()]).unwrap();
        let a = commit(&store, "a", Action::Prompt("hello".into()));
        unknown(run(link.write(&a, "hello")));
        peer.deliver(&link, c, &started(1, "a"), 3).unwrap();
        w["drain_requested"] = json!(true);
        w["state"] = json!("busy");
        w["current_turn_id"] = json!("a");
        w["last_runtime_seq"] = json!(2);
        peer.deliver(&link, c, &frame(json!({"type":"snapshot","worker":w})), 4)
            .unwrap();
        assert_eq!(link.activity_worker("n-a").unwrap().worker_epoch, "w");
        assert_eq!(
            store.view("n-a").unwrap().unwrap().steer_turn.is_some(),
            more
        );
        assert_eq!(link.idle_workers(), []);
        let action = json!({"Steer":{"worker":"w","turn":"a","text":"more"}});
        let b = commit(&store, "b", serde_json::from_value(action).unwrap());
        let sent = run(link.steer(&b, "w", "a", "more"));
        assert_eq!(matches!(sent, Outcome::NotWritten(_)), !more);
        let stop = commit(&store, "stop", Action::Cancel);
        unknown(run(link.stop(&stop)));
        let commands = peer.commands();
        assert_eq!(commands.last().unwrap()["command"], "cancel_turn");

        // Nothing new starts on it once its turn is over.
        let ended = json!({"event":"turn_ended","turn_id":"a","stop_reason":"cancelled"});
        peer.deliver(&link, c, &event(2, ended), 5).unwrap();
        let next = commit(&store, "next", Action::Prompt("next".into()));
        let before = peer.bytes();
        assert!(matches!(
            run(link.write(&next, "next")),
            Outcome::NotWritten(_)
        ));
        assert_eq!(peer.bytes(), before);
    }
}

/// Its Machine keeps such a worker for as long as a task of it runs in the
/// background, and passes on what the person writes. So does the service.
#[test]
fn a_worker_kept_by_its_background_work_still_takes_prompts() {
    for (tasks, takes) in [(1, true), (0, false)] {
        let (store, link) = setup(Some("w"));
        let peer = Machine::new(&store, None);
        let mut w = worker(0);
        w["background_tasks"] = json!(tasks);
        let c = open(&link, &peer, "active", vec![w.clone()]).unwrap();
        w["drain_requested"] = json!(true);
        peer.deliver(&link, c, &frame(json!({"type":"snapshot","worker":w})), 3)
            .unwrap();
        let waits = json!({"event":"status","state":"draining"});
        peer.deliver(&link, c, &event(1, waits), 4).unwrap();
        assert_eq!(link.activity_worker("n-a").is_ok(), takes);
        assert_eq!(link.idle_workers(), []);
        let a = commit(&store, "a", Action::Prompt("hello".into()));
        let sent = run(link.write(&a, "hello"));
        assert_eq!(matches!(sent, Outcome::Unknown(_)), takes);
        assert_eq!(peer.commands().len(), usize::from(takes));
    }
}

#[test]
fn steer_capability_requires_live_evidence() {
    let mut view = machine_link::View::new(session("n-a", Some("w"))).unwrap();
    view.steer_turn = Some("current".into());
    assert!(
        serde_json::to_value(view)
            .unwrap()
            .get("steer_turn")
            .is_none()
    );
}

#[test]
fn pi_openai_apply_requires_named_account_and_positive_generation() {
    let (store, link) = setup(None);
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "a", vec![]).unwrap();
    let send = |provider: &str, account: &str, generation: u64, action: &str| {
        let cmd = serde_json::from_value(json!({
            "command":"apply_provider_auth","request_id":"apply","envelope":{
                "envelope_schema":2,"provider_id":provider,"account_id":account,
                "auth_generation":generation,"auth_contract_fingerprint":"contract",
                "projection_schema":"matrix-pi-openai-env-v1","action":action,
                "ephemeral_public_key":"fixture","nonce":"fixture","ciphertext":"sealed",
                "service_public_key":"fixture","signature":"fixture"
            }
        }))
        .unwrap();
        link.login(c, cmd)
    };
    let id = "11111111-2222-3333-4444-555555555555";
    let pi = "matrix-pi-openai";
    let before = peer.sent().len();
    assert!(send(pi, "default", 1, "apply").is_err());
    assert!(send(pi, id, 0, "apply").is_err());
    assert!(send(pi, id, 1, "wipe").is_err());
    assert!(send("matrix-pi-anthropic", id, 1, "apply").is_err());
    assert!(send("matrix-pi-unknown", id, 1, "apply").is_err());
    assert_eq!(peer.sent().len(), before);
    send(pi, id, 1, "apply").unwrap();
    assert_eq!(peer.sent().len(), before + 1);
    assert_eq!(
        peer.sent().last().unwrap()["command"]["envelope"]["provider_id"],
        pi
    );
}

#[test]
fn shared_google_needs_a_named_place_and_current_floor_except_for_wipe() {
    let (store, link) = setup(None);
    let peer = Machine::new(&store, None);
    let conn = open(&link, &peer, "a", vec![]).unwrap();
    let id = "11111111-2222-3333-4444-555555555555";
    let begin = || {
        serde_json::from_value(json!({"command":"begin_login","request_id":"login","provider":"antigravity","account_id":id,"auth_method":"google-subscription"})).unwrap()
    };
    let apply = |action: &str| {
        serde_json::from_value(
            json!({"command":"apply_provider_auth","request_id":"apply","envelope":{
                "envelope_schema":2,"provider_id":"antigravity","account_id":id,
                "auth_generation":7,"auth_contract_fingerprint":"contract",
                "projection_schema":"antigravity-home-v1","action":action,
                "ephemeral_public_key":"fixture","nonce":"fixture","ciphertext":"sealed",
                "service_public_key":"fixture","signature":"fixture"}}),
        )
        .unwrap()
    };
    let read = || {
        link.read_shared_limits(conn, "read".into(),serde_json::from_value(json!({
        "account_id":id, "plugin_id":"antigravity","plugin_version":"1","generation_digest":"digest",
        "auth_generation":7,"payload":{"token_refresh":false}
    })).unwrap(),|send|Some(send()))
    };
    peer.allow_google();
    store.one_sign_in(id.to_owned().try_into().unwrap(), 1);
    assert!(link.login(conn, begin()).is_err());
    assert!(link.login(conn, apply("apply")).is_err());
    assert!(read().is_err());
    store.pin_vendor(machine_link::Vendor::Google);
    read().unwrap();
    link.login(conn, begin()).unwrap();
    link.login(conn, apply("apply")).unwrap();
    peer.deliver(&link, conn, "matrix.egress_facts.v1:{}", 3)
        .unwrap();
    assert!(link.login(conn, begin()).is_err());
    assert!(link.login(conn, apply("apply")).is_err());
    assert!(read().is_err());
    link.login(conn, apply("wipe")).unwrap();
}

#[test]
fn a_codex_credential_leaves_its_machine_only_for_an_account_with_one_sign_in() {
    let id = "11111111-2222-3333-4444-555555555555";
    let commands = |account: &str, method: &str| {
        let apply = |action: &str| {
            json!({"command":"apply_provider_auth","request_id":"apply","envelope":{
                "envelope_schema":2,"provider_id":"codex","account_id":account,
                "auth_generation":7,"auth_contract_fingerprint":"contract",
                "projection_schema":"codex-home-v1","action":action,
                "ephemeral_public_key":"fixture","nonce":"fixture","ciphertext":"sealed",
                "service_public_key":"fixture","signature":"fixture"}})
        };
        [
            json!({"command":"begin_login","request_id":"login","provider":"codex",
                "account_id":account,"auth_method":method}),
            json!({"command":"finalize_provider_auth_candidate","request_id":"end",
                "provider_id":"codex","account_id":account,"auth_method":method,
                "candidate_request_id":"login"}),
            apply("apply"),
            apply("wipe"),
        ]
    };
    for (configured, account, method, allowed) in [
        (false, id, "chatgpt-subscription", [false; 4]),
        (true, id, "chatgpt-subscription", [true; 4]),
        (true, "default", "chatgpt-subscription", [false; 4]),
        (
            true,
            "11111111-2222-3333-4444-666666666666",
            "chatgpt-subscription",
            [false; 4],
        ),
        (true, id, "api-key", [false, false, true, true]),
    ] {
        let (store, link) = setup(None);
        if configured {
            store.one_sign_in(id.to_string().try_into().unwrap(), 1);
        }
        let peer = Machine::new(&store, None);
        let c = open(&link, &peer, "a", vec![]).unwrap();
        let mut wipe = commands(id, method)[3].clone();
        wipe["envelope"]["provider_id"] = json!("grok");
        assert!(
            link.login(c, serde_json::from_value(wipe).unwrap())
                .is_err(),
            "a Codex account cannot authorize a Grok wipe"
        );
        for (command, allowed) in commands(account, method).into_iter().zip(allowed) {
            let name = command["command"].clone();
            let sent = link.login(c, serde_json::from_value(command).unwrap());
            assert_eq!(sent.is_ok(), allowed, "{configured} {account} {name}");
        }
    }
}

#[test]
fn a_login_admits_the_sessions_of_its_later_sign_ins() {
    for (pinned, newest, admitted) in [
        (1, 1, true),
        (2, 1, false),
        (1, 7, true),
        (5, 7, true),
        (7, 7, true),
        (8, 7, false),
    ] {
        let store = Store::default();
        let link = store.link();
        link.enroll(enrollment()).unwrap();
        store.one_sign_in(
            "11111111-2222-3333-4444-555555555555"
                .to_string()
                .try_into()
                .unwrap(),
            newest,
        );
        let peer = Machine::new(&store, None);
        open(&link, &peer, "a", vec![]).unwrap();
        let mut binding = session("n-a", None);
        binding.launch.provider_auth_generation = Some(pinned);
        store.route(&binding.launch);
        link.bind(binding).unwrap();
        let start = commit(&store, "start", Action::Start);
        let outcome = run(link.start(&start));
        if admitted {
            unknown(outcome);
        } else {
            waiting(outcome, "waiting-admission");
        }
        assert_eq!(peer.commands().len(), usize::from(admitted));
    }
}

#[test]
fn checkpoint_requires_the_current_workers_own_capability() {
    for enabled in [false, true] {
        let (store, link) = setup(Some("w"));
        let peer = Machine::new(&store, None);
        let mut w = worker(0);
        w["supports_current_turn"] = json!(true);
        w["delivery_controls"] = json!({"version":1,"next_checkpoint":enabled});
        let c = open(&link, &peer, "active", vec![w]).unwrap();
        let first = commit(&store, "a", Action::Prompt("hello".into()));
        unknown(run(link.write(&first, "hello")));
        peer.deliver(&link, c, &started(1, "a"), 3).unwrap();
        let more = commit(
            &store,
            "b",
            Action::Steer {
                worker: "w".into(),
                turn: "a".into(),
                text: "more".into(),
                checkpoint: true,
            },
        );
        let outcome = run(link.deliver_steer(&more, "w", "a", "more", true));
        if enabled {
            unknown(outcome);
            assert_eq!(peer.commands()[1]["next_checkpoint"], true);
        } else {
            assert!(matches!(outcome, Outcome::NotWritten(_)));
            assert_eq!(peer.commands().len(), 1);
        }
    }
}

#[test]
fn prompt_refusal_requires_the_exact_pre_admission_reason() {
    for (reason, proof) in [
        ("worker is shutting down", true),
        ("ACP command loop is closed", true),
        ("prompt has no valid content blocks", true),
        ("worker epoch changed before prompt admission", true),
        (
            "session workspace was replaced or removed: /; retry after Cowboy recycles this worker",
            true,
        ),
        (
            "Target process/start outcome is uncertain (sequence 2); review and acknowledge before continuing",
            true,
        ),
        (
            "session workspace was replaced or removed: /another; retry after Cowboy recycles this worker",
            false,
        ),
        (
            "Target process/start outcome is uncertain (sequence 0); review and acknowledge before continuing",
            false,
        ),
        ("unhanded: Machine is busy; retry shortly", true),
        ("unhanded: worker disconnected before prompt handoff", true),
        (
            "unhanded: worker disconnected before queued prompt handoff",
            true,
        ),
        (
            "unhanded: worker epoch changed before prompt admission",
            true,
        ),
        (
            "unhanded: crashed worker is draining; retry on replacement",
            true,
        ),
        (
            "unhanded: crashed worker is draining for rollout; retry on replacement",
            true,
        ),
        (
            "unhanded: crashed worker drained; retry on replacement",
            true,
        ),
        (
            "unhanded: broker prompt replay history at capacity; retry",
            true,
        ),
        (
            "unhanded: Target process/start outcome is uncertain (sequence 2); review and acknowledge before continuing",
            true,
        ),
        (
            "delivery_ambiguous: worker disconnected before queued prompt handoff",
            false,
        ),
        ("unhanded: new reason", false),
        ("worker is shutting down ", false),
        ("current turn is unavailable", false),
        ("invalid steering content", false),
        ("delivery_ambiguous: worker is shutting down", false),
    ] {
        let (store, link) = setup(Some("w"));
        let peer = Machine::new(&store, None);
        let c = open(&link, &peer, "proof", vec![worker(0)]).unwrap();
        let a = commit(&store, "p", Action::Prompt("test".into()));
        unknown(run(link.write(&a, "test")));
        let raw = frame(
            json!({"type":"command_ack","command_id":"p","session_id":"n-a",
            "accepted":false,"reason":reason}),
        );
        peer.deliver(&link, c, &raw, 3).unwrap();
        let out = run(link.lookup("p"));
        if proof {
            assert!(matches!(out, Outcome::NotWritten(_)), "{reason}");
            assert_eq!(store.proof("p").as_deref(), Some(raw.as_str()));
            assert!(account(&store).sessions["n-a"].turn.is_none());
        } else {
            unknown(out);
        }
        assert_eq!(peer.commands().len(), 1);
    }
}

#[test]
fn bare_steer_refusal_needs_the_first_ack_on_the_writing_connection() {
    for (reason, first, proof) in [
        ("Machine is busy; retry shortly", "none", true),
        ("current turn is unavailable", "none", true),
        ("empty steering content", "none", true),
        ("invalid steering content", "none", true),
        ("ACP command loop is closed", "none", true),
        ("current turn is unavailable", "positive", false),
        ("current turn is unavailable", "reconnect", false),
        ("current turn is unavailable", "ambiguous", false),
        ("current turn is unavailable.", "none", false),
        ("worker is shutting down", "none", false),
        ("unhanded: machine floor refused", "none", false),
    ] {
        let (store, link) = setup(Some("w"));
        let peer = Machine::new(&store, None);
        let mut w = worker(0);
        w["supports_current_turn"] = json!(true);
        let mut c = open(&link, &peer, "active", vec![w.clone()]).unwrap();
        let a = commit(&store, "a", Action::Prompt("hello".into()));
        unknown(run(link.write(&a, "hello")));
        peer.deliver(&link, c, &started(1, "a"), 3).unwrap();
        let b = commit(
            &store,
            "b",
            Action::Steer {
                worker: "w".into(),
                turn: "a".into(),
                text: "more".into(),
                checkpoint: false,
            },
        );
        unknown(run(link.steer(&b, "w", "a", "more")));
        match first {
            "positive" => peer.deliver(&link, c, &ack("b", true), 4).unwrap(),
            "ambiguous" => peer
                .deliver(
                    &link,
                    c,
                    &ack("b", false).replace(
                        "unhanded: machine floor refused",
                        "delivery_ambiguous: lost",
                    ),
                    4,
                )
                .unwrap(),
            "reconnect" => {
                link.disconnect(c).unwrap();
                w["last_runtime_seq"] = json!(2);
                w["current_turn_id"] = json!("a");
                c = open(&link, &peer, "next", vec![w]).unwrap();
            }
            _ => {}
        }
        let raw = ack("b", false).replace("unhanded: machine floor refused", reason);
        peer.deliver(&link, c, &raw.replace("n-a", "n-b"), 5)
            .unwrap();
        unknown(run(link.lookup("b")));
        peer.deliver(&link, c, &raw, 6).unwrap();
        if proof {
            assert!(
                matches!(run(link.lookup("b")), Outcome::NotWritten(_)),
                "{reason}"
            );
        } else {
            unknown(run(link.lookup("b")));
        }
        assert_eq!(peer.commands().len(), 2);
    }
}

#[test]
fn refused_roll_sleep_recovers_without_another_snapshot() {
    let store = Store::default();
    let link = store.link();
    link.enroll(enrollment()).unwrap();
    let mut binding = session("n-a", Some("old"));
    binding.launch.provider = "codex".into();
    binding.launch.provider_account_id = "11111111-2222-3333-4444-555555555555"
        .to_string()
        .try_into()
        .unwrap();
    binding.launch.provider_auth_generation = Some(3);
    store.one_sign_in(binding.launch.provider_account_id.clone(), 4);
    store.route(&binding.launch);
    let mut w = worker(0);
    w["launch"] = json!(binding.launch);
    w["agent_session_id"] = Value::Null;
    link.bind(binding).unwrap();
    // A roll sleeps a Machine-created replacement over the control channel.
    // It must never write through the account's delivery stream.
    #[derive(Default, Clone)]
    struct Control(std::sync::Arc<std::sync::Mutex<Vec<Value>>>);
    impl account_authority::Stream for Control {
        fn poll_write(
            &mut self,
            _: &mut std::task::Context<'_>,
            _: &[u8],
        ) -> std::task::Poll<std::io::Result<usize>> {
            panic!("unexpected delivery")
        }
    }
    impl machine_link::Channel for Control {
        fn control(&mut self, text: &str) -> Result<(), Error> {
            let v: Value = serde_json::from_str(text).unwrap();
            if v["frame"]["type"] == "core_command" {
                self.0.lock().unwrap().push(v["frame"]["command"].clone());
            }
            Ok(())
        }
    }
    let peer = Control::default();
    let commands = || peer.0.lock().unwrap().clone();
    let c = link.connect(peer.clone(), challenge("a"), 0).unwrap();
    link.receive(c, &hello("a").to_string(), 1).unwrap();
    link.receive(c, &inventory(vec![w.clone()]), 2).unwrap();
    let beat = json!({"type":"heartbeat","sent_at_ms":3}).to_string();
    let first = commands();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0]["command"], "hibernate_session");
    assert_eq!(first[0]["command_id"], "roll:w");
    assert_eq!(first[0]["expected_worker_epoch"], "w");
    link.receive(c, &beat, 3).unwrap();
    link.receive(c, &ack("roll:other", false), 4).unwrap();
    link.receive(c, &beat, 5).unwrap();
    assert_eq!(commands(), first);
    let refused = frame(json!({"type":"command_ack","session_id":"n-a",
        "command_id":"roll:w","accepted":false,"reason":"session is starting"}));
    link.receive(c, &refused, 6).unwrap();
    assert_eq!(commands(), first);
    link.receive(c, &beat, 7).unwrap();
    let twice = vec![first[0].clone(), first[0].clone()];
    assert_eq!(commands(), twice);
    link.receive(c, &ack("roll:w", true), 8).unwrap();
    link.receive(c, &beat, 9).unwrap();
    assert_eq!(commands(), twice);

    // A new epoch cannot inherit the previous request. A busy replacement
    // must never be put to sleep, even after a late refusal and heartbeat.
    w["worker_epoch"] = json!("new");
    w["current_turn_id"] = json!("goal");
    w["state"] = json!("busy");
    link.receive(c, &frame(json!({"type":"snapshot","worker":w})), 10)
        .unwrap();
    link.receive(c, &refused, 11).unwrap();
    link.receive(c, &beat, 12).unwrap();
    assert_eq!(commands(), twice);
    let ended = |epoch: &str, seq: u64| {
        frame(json!({"type":"worker_event","session_id":"n-a",
        "worker_epoch":epoch,"runtime_seq":seq,"event":{"event":"turn_ended","turn_id":"goal","stop_reason":"EndTurn"}}))
    };
    link.receive(c, &ended("new", 1), 13).unwrap();
    link.receive(c, &beat, 14).unwrap();
    assert_eq!(commands(), twice);
    link.receive(c, &ended("new", 2), 15).unwrap();
    link.receive(c, &beat, 16).unwrap();
    assert_eq!(commands().len(), 3);
    assert_eq!(commands()[2]["expected_worker_epoch"], "new");
}

#[test]
fn fresh_subscription_requires_the_open_build_account_and_live_floor() {
    let (store, link) = setup(None);
    let peer = Machine::new(&store, None);
    let conn = open(&link, &peer, "a", vec![]).unwrap();
    let account: machine_wire::ProviderAccountId = "11111111-2222-3333-4444-555555555555"
        .to_owned()
        .try_into()
        .unwrap();
    let begin = || {
        serde_json::from_value(json!({"command":"begin_native_login","provider":"claude-code","request_id":"first","account_id":account,"spec":{"generation":1,"method":"claude-subscription","provider_version":"v","generation_digest":"d"}})).unwrap()
    };
    let code = || machine_wire::MachineCommand::SubmitLoginCode {
        request_id: "first".into(),
        code: "sample".into(),
    };
    peer.allow_anthropic();
    assert!(link.login(conn, begin()).is_err());
    assert!(link.subscription_login(conn, &account, begin()).is_err());
    store.route(&StartSession {
        provider: "claude-code".into(),
        provider_account_id: account.clone(),
        ..Default::default()
    });
    assert_eq!(
        link.subscription_login(conn, &account, begin()).is_ok(),
        cfg!(feature = "claude-open")
    );
    peer.deliver(&link, conn, "matrix.egress_facts.v1:{}", 3)
        .unwrap();
    peer.allow_google();
    assert!(link.subscription_login(conn, &account, code()).is_err());
    peer.allow_anthropic();
    assert_eq!(
        link.subscription_login(conn, &account, code()).is_ok(),
        cfg!(feature = "claude-open")
    );
}
