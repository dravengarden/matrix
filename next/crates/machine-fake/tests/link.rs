use actor_contract::{AnswerPermission, AnswerPermissionTag, Attempt, Outcome, WorkerLink};
use machine_fake::{Edge, Machine, Store};
use machine_link::{Action, Challenge, Connection, Error, Ledger, Link, Request, Session};
use machine_wire::{MachineEnrollRequest, StartSession};
use serde_json::{Value, json};
use std::task::{Context, Poll, Waker};

fn run<T>(future: impl Future<Output = T>) -> T {
    let Poll::Ready(out) = std::pin::pin!(future).poll(&mut Context::from_waker(Waker::noop()))
    else {
        panic!("unexpected suspension")
    };
    out
}
fn session(id: &str, worker: Option<&str>) -> Session {
    Session {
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
        attempt_id: id.into(),
        session: "n-a".into(),
        epoch: 2,
    };
    store.approve(Request {
        attempt: attempt.clone(),
        action,
    });
    attempt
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
    link.bind(session("n-a", worker)).unwrap();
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
    json!({"session_id":"n-a","worker_epoch":"w","generation":"build","state":"running","last_runtime_seq":seq,
        "delivery_controls":{"version":1,"next_checkpoint":false},"pending_permissions":[],
        "pending_prompt_count":0,"supports_current_turn":true,"drain_requested":false})
}
fn frame(inner: Value) -> String {
    json!({"type":"runtime","frame":inner}).to_string()
}
fn inventory(workers: Vec<Value>) -> String {
    frame(json!({"type":"welcome","protocol":13,"controller_epoch":1,"workers":workers}))
}
fn event(seq: u64, event: Value) -> String {
    frame(
        json!({"type":"worker_event","session_id":"n-a","worker_epoch":"w","runtime_seq":seq,"event":event}),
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
        json!({"type":"command_ack","command_id":id,"session_id":"n-a","accepted":accepted,"reason":"fixture"}),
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
    unknown(run(link.write(&a, "hello")));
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
    unknown(run(restarted.start(&commit(
        &store,
        "second",
        Action::Start,
    ))));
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
        unknown(run(link.write(&a, text)));
        assert!(peer.commands().is_empty());
        assert!(!store.leased());
        if fail == Some(Edge::After) {
            let restarted = store.link();
            open(&restarted, &peer, "b", vec![worker(0)]).unwrap();
            unknown(run(restarted.write(&a, text)));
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
        .is_err()
    );
    unknown(run(link.lookup("b")));
    let c = open(&link, &peer, "three", vec![worker(1)]).unwrap();
    peer.play(&link, c, &[&started(1, "b")], &[0, 0], 8)
        .unwrap();
    written(run(link.lookup("b")));
    unknown(run(link.write(&b, "different")));
    written(run(link.write(&b, "two")));
    assert_eq!(peer.commands().len(), 2);
    assert_eq!(run(link.follow("n-a", "")).unwrap().events.len(), 1);
}

#[test]
fn gap_replays_from_committed_cursor_and_ack_follows_commit() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "a", vec![worker(0)]).unwrap();
    let a = commit(&store, "a", Action::Prompt("hello".into()));
    unknown(run(link.write(&a, "hello")));
    let first = event(1, json!({"event":"ready"}));
    let second = started(2, "a");
    peer.play(&link, c, &[&first, &second], &[1, 0], 3).unwrap();
    let sent = peer.sent();
    assert_eq!(sent[sent.len() - 2]["frame"]["after_runtime_seq"], 0);
    assert_eq!(sent.last().unwrap()["frame"]["runtime_seq"], 1);
    unknown(run(link.lookup("a")));
    store.fail_commit(Edge::Before);
    assert!(peer.deliver(&link, c, &second, 4).is_err());
    assert!(
        !peer
            .sent()
            .iter()
            .any(|v| v["frame"]["type"] == "ack" && v["frame"]["runtime_seq"] == 2)
    );
    unknown(run(link.lookup("a")));
    let c = open(&link, &peer, "b", vec![worker(2)]).unwrap();
    assert_eq!(peer.sent().last().unwrap()["frame"]["after_runtime_seq"], 1);
    peer.deliver(&link, c, &second, 5).unwrap();
    written(run(link.lookup("a")));
    assert_eq!(
        run(link.follow("n-a", "1")).unwrap().events[0].payload,
        second
    );
    assert_eq!(run(link.follow("n-a", "3")), Err(Error::Cursor));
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
        json!({"event":"turn_ended","turn_id":"prompt","stop_reason":"cancelled"}),
    ))?;
    let sleep = commit(store, "sleep", Action::Hibernate);
    unknown(link.hibernate(&sleep));
    send(&ack("sleep", false))?;
    let stop = commit(store, "stop", Action::StopSession);
    unknown(link.stop_session(&stop));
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
            "stop_session"
        ]
    );
    assert_eq!(commands[0]["expected_worker_epoch"], "w");
    assert_eq!(
        commands[2]["target"],
        json!({"worker_epoch":"w","turn_id":"prompt"})
    );
    written(run(link.lookup("prompt")));
    assert_eq!(run(link.follow("n-a", "")).unwrap().events.len(), 4);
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
            let page = run(restarted.follow("n-a", "")).unwrap();
            let count = page.events.len();
            let conn = open(&restarted, &again, "next", vec![worker(count as u64)]).unwrap();
            assert_eq!(
                again.sent().last().unwrap()["frame"]["after_runtime_seq"],
                count
            );
            let state = store.load().unwrap();
            for command in cut.commands() {
                let id = command["command_id"].as_str().unwrap();
                assert_eq!(
                    cut.commands()
                        .iter()
                        .filter(|v| v["command_id"] == id)
                        .count(),
                    1
                );
                assert!(state.request(id).is_some());
            }
            let result = run(restarted.lookup("prompt"));
            if count == 0 {
                unknown(result);
            } else {
                written(result);
            }
            for id in ["prompt", "permit", "cancel", "sleep", "stop"] {
                if let Some(req) = state.request(id) {
                    let outcome = match &req.action {
                        Action::Prompt(s) => run(restarted.write(&req.attempt, s)),
                        Action::Permission { .. } => run(restarted.answer(&permission(&store))),
                        Action::Cancel => run(restarted.stop(&req.attempt)),
                        Action::Hibernate => restarted.hibernate(&req.attempt),
                        Action::StopSession => restarted.stop_session(&req.attempt),
                        Action::Start => unreachable!(),
                    };
                    assert_eq!(outcome, state.outcome(id));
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
fn opaque_frames_are_kept_and_never_settle_commands() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "a", vec![worker(0)]).unwrap();
    let a = commit(&store, "p", Action::Prompt("test".into()));
    unknown(run(link.write(&a, "test")));
    let text = event(1, json!({"event":"future","command_id":"p"}));
    assert_eq!(peer.deliver(&link, c, &text, 3), Err(Error::UnknownFrame));
    assert_eq!(store.kept(), [text]);
    unknown(run(link.lookup("p")));
    assert!(run(link.follow("n-a", "")).unwrap().events.is_empty());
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
    let proof = event(
        3,
        json!({"event":"command_rejected","command_id":"a","message":"no"}),
    );
    peer.deliver(&link, c, &proof, 7).unwrap();
    let Outcome::NotWritten(found) = run(link.lookup("a")) else {
        panic!("missing proof")
    };
    assert_eq!(
        store.load().unwrap().proof(&found.proof),
        Some(proof.as_str())
    );
    let receipt = Outcome::NotWritten(found);
    assert_eq!(
        actor_contract::decode::<Outcome>(&serde_json::to_vec(&receipt).unwrap()).unwrap(),
        receipt
    );
    assert_eq!(peer.commands().len(), 1);
}

#[test]
fn an_unknown_offline_attempt_is_lookup_only_after_reconnect() {
    let (store, link) = setup(Some("w"));
    let a = commit(&store, "offline", Action::Prompt("content".into()));
    unknown(run(link.write(&a, "content")));
    let next = store.link();
    let peer = Machine::new(&store, None);
    open(&next, &peer, "c", vec![worker(0)]).unwrap();
    unknown(run(next.write(&a, "content")));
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
            link.bind(Session {
                epoch: 1,
                worker: Some(s.worker_epoch),
                launch: s.launch.unwrap(),
            })
            .unwrap();
        }
        if frame["command"]["command"] == "prompt" {
            let a = Attempt {
                attempt_id: "a".into(),
                session: "n-1".into(),
                epoch: 1,
            };
            let text = frame["command"]["content"][0]["text"].as_str().unwrap();
            store.approve(Request {
                attempt: a.clone(),
                action: Action::Prompt(text.into()),
            });
            unknown(run(link.write(&a, text)));
            assert_eq!(peer.commands(), [frame["command"].clone()]);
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
    let text = event(1, json!({"event":"ready"}));
    peer.deliver(&link, c, &text, 3).unwrap();
    peer.deliver(&link, c, &format!("  {text}\n"), 4).unwrap();
    let other = event(1, json!({"event":"error","message":"other"}));
    assert_eq!(peer.deliver(&link, c, &other, 5), Err(Error::Conflict));
    assert_eq!(store.kept(), [other]);
    let page = run(link.follow("n-a", "")).unwrap();
    assert_eq!(page.events.len(), 1);
    assert_eq!(page.events[0].payload, text);
}

#[test]
fn snapshot_behind_committed_events_cannot_authorize_another_prompt() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "c", vec![worker(0)]).unwrap();
    peer.deliver(&link, c, &event(1, json!({"event":"ready"})), 3)
        .unwrap();
    link.disconnect(c).unwrap();
    open(&link, &peer, "d", vec![worker(0)]).unwrap();
    let a = commit(&store, "a", Action::Prompt("hi".into()));
    unknown(run(link.write(&a, "hi")));
    assert!(peer.commands().is_empty());
}

#[test]
fn blocked_attempt_does_not_send_when_an_earlier_refusal_arrives() {
    let (store, link) = setup(Some("w"));
    let peer = Machine::new(&store, None);
    let c = open(&link, &peer, "c", vec![worker(0)]).unwrap();
    let a = commit(&store, "a", Action::Prompt("first".into()));
    let b = commit(&store, "b", Action::Prompt("next".into()));
    unknown(run(link.write(&a, "first")));
    unknown(run(link.write(&b, "next")));
    assert_eq!(peer.commands().len(), 1);
    peer.deliver(&link, c, &ack("a", false), 3).unwrap();
    unknown(run(link.write(&b, "next")));
    assert_eq!(peer.commands().len(), 1);
}
