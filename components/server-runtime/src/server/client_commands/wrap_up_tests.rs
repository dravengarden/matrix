//! Wrap-up in both kinds of sessions. What waits, what
//! leaves, what the client hears and what the agent is asked is the same.
use axum::{Extension, Json, extract::Path, extract::State as HttpState};
use tokio::{net::UnixStream, sync::watch, task::JoinHandle};

use super::{
    clears::{soon, until},
    *,
};
use crate::{
    machine_protocol::MachineFrame,
    runtime_wire::{CoreCommand, Frame},
    send_delivery::DeliveryTarget,
    server::{
        peer_notices::tests::{UnusedAgentApi, worker},
        send_delivery::{tests::connect_workers, wrap_up_queued},
    },
};

/// Any Provider: only the hint depends on it.
const PROVIDER: &str = "codex";

fn waiting(desk: &Desk, session: &str) -> Vec<Value> {
    let value = desk.value(session);
    let queue = value["queue"].as_array().unwrap().iter();
    queue.map(|row| row["text"].clone()).collect()
}

fn heard(desk: &mut Desk) -> Vec<(String, CommandOutcome)> {
    let results = desk.results().into_iter();
    results.map(|(cmid, outcome, _)| (cmid, outcome)).collect()
}

fn message(cmid: &str) -> Value {
    let mut message = submit(cmid);
    message["wrap_up"] = json!(true);
    message
}

#[tokio::test]
async fn a_wrap_up_does_the_same_for_both_kinds_of_sessions() {
    let mut desk = Desk::new(PROVIDER).await;
    let mut seen = Vec::new();
    for session in [HUB, ACTOR] {
        let mut steps = Vec::new();
        for command in [
            submit("a"),
            submit("b"),
            message("c"),
            message("c"),
            json!({"type": "add_draft", "text": "text of d", "cmid": "d"}),
            // Nobody may ask for a message that is not named, or with a force.
            json!({"type": "submit", "text": "x", "wrap_up": true}),
            json!({"type": "submit", "text": "x", "cmid": "f", "force": true, "wrap_up": true}),
            json!({"type": "submit", "text": " ", "cmid": "e", "wrap_up": true}),
        ] {
            let accepted = desk.ask(session, &command).await;
            steps.push((accepted, waiting(&desk, session), heard(&mut desk)));
        }
        let id = desk.ids(session, "drafts")[0].clone();
        let draft = json!({"type": "activate_draft", "id": id, "cmid": "d2", "wrap_up": true});
        // Automation does not ask for it, and a pause holds it.
        let automation = RequestCaller::Automation;
        assert!(!desk.ask_as(session, &automation, &draft).await);
        for paused in [true, false] {
            let pause = json!({"type": "set_paused", "paused": paused});
            assert!(desk.ask(session, &pause).await);
            let accepted = desk.ask(session, &draft).await;
            assert_eq!(accepted, !paused, "{session}");
            steps.push((accepted, waiting(&desk, session), heard(&mut desk)));
        }
        assert_eq!(
            waiting(&desk, session),
            ["text of d", "text of c", "text of b"]
        );
        assert!(desk.ids(session, "drafts").is_empty());
        seen.push(steps);
    }
    assert_eq!(seen[0], seen[1], "left is the Hub, right the actor");
    assert_eq!(desk.scalar("SELECT count(*) FROM effects"), 1);
    desk.host.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_wrap_up_that_is_not_stored_is_queued_nowhere() {
    let mut desk = Desk::new(PROVIDER).await;
    assert!(desk.ask(ACTOR, &submit("a")).await);
    desk.results();
    desk.fail(&[Fault::Before, Fault::Before]);
    assert!(!desk.ask(ACTOR, &message("b")).await);
    let refused = ("b".into(), CommandOutcome::Rejected, NOT_STORED.into());
    assert_eq!(desk.results(), [refused]);
    assert!(waiting(&desk, ACTOR).is_empty());
    assert!(desk.left.try_recv().is_err(), "the Hub sent it instead");
    desk.host.shutdown().await.unwrap();
}

/// Two sessions whose fake workers are in a turn and can be asked to end it.
struct Asked {
    desk: Desk,
    hints: mpsc::Receiver<String>,
    _worker: UnixStream,
    _stop: watch::Sender<bool>,
    reports: JoinHandle<()>,
}

impl Asked {
    async fn new() -> Self {
        let api = Arc::new(UnusedAgentApi);
        let pins = ["antigravity=hawk".to_owned()];
        let fixture = Fixture::with_pins(api, Hub::new(), "service-test", None, None, &pins).await;
        let desk = Desk::with(fixture, "default", "antigravity").await;
        let hub = desk.hub().clone();
        let reports = Reports::new(Arc::clone(&desk.host), SCOPE.into(), hub.clone());
        let (stop, stopped) = watch::channel(false);
        let reports = tokio::spawn(reports.run(stopped));
        let workers = [HUB, ACTOR].map(|id| {
            let mut snapshot = worker(id, "busy");
            snapshot.current_turn_id = Some("turn-1".into());
            snapshot.wrap_up_steering = true;
            snapshot
        });
        let (runtime, peer) = connect_workers(&desk.fixture, workers.into()).await;
        let (tx, hints) = mpsc::channel(8);
        runtime.attach_wrap_up_hint_tx(tx);
        for session in [HUB, ACTOR] {
            until("a turn", || hub.status(session) == Some(Status::Busy)).await;
            assert!(!hub.wrap_up_hint_blocked(session), "{session}");
        }
        until("the actor hears of the turn", || {
            state_of(&desk.host, ACTOR).flight.taken
        })
        .await;
        Self {
            desk,
            hints,
            _worker: peer,
            _stop: stop,
            reports,
        }
    }

    /// Which worker and turn is asked, if one is.
    fn hint(&mut self) -> Option<(String, DeliveryTarget)> {
        let text = self.hints.try_recv().ok()?;
        match serde_json::from_str(&text).unwrap() {
            MachineFrame::Runtime {
                frame:
                    Frame::CoreCommand {
                        command: CoreCommand::WrapUpHint { session_id, target },
                    },
            } => Some((session_id, target)),
            other => panic!("{other:?}"),
        }
    }

    /// The button of a queued row.
    async fn button(&self, session: &str, id: &str, target: &Value) -> bool {
        let auth = AuthenticatedProductRequest {
            principal: self.desk.principal.clone(),
            caller: RequestCaller::Person,
            cookie_session: None,
            device_identity: None,
            permissions: None,
        };
        let state = HttpState(Arc::clone(&self.desk.fixture.state));
        let path = Path((session.to_owned(), id.to_owned()));
        let body = Json(serde_json::from_value(json!({"target": target})).unwrap());
        wrap_up_queued(state, Extension(auth), path, body)
            .await
            .status()
            .is_success()
    }

    /// One of the ways to ask for it, with a message that is new or waits.
    async fn ask(&mut self, session: &str, way: &str, target: &Value) -> bool {
        match way {
            "message" => {
                let mut message = message("m");
                message["wrap_up_target"] = target.clone();
                self.desk.ask(session, &message).await
            }
            "draft" => {
                let id = self.desk.ids(session, "drafts")[0].clone();
                let draft = json!({"type": "activate_draft", "id": id, "cmid": "m",
                    "wrap_up": true, "wrap_up_target": target});
                self.desk.ask(session, &draft).await
            }
            _ => {
                let id = self.desk.ids(session, "queue").pop().unwrap();
                self.button(session, &id, target).await
            }
        }
    }
}

/// The worker is asked once, for the turn that the client saw, and only after
/// the message is stored as the first one.
#[tokio::test]
async fn the_agent_is_asked_once_and_only_for_a_stored_message() {
    for way in ["message", "draft", "button"] {
        let mut test = Asked::new().await;
        let supervisor = Arc::clone(&test.desk.fixture.state);
        for session in [HUB, ACTOR] {
            for command in [
                submit("a"),
                submit("b"),
                json!({"type": "add_draft", "text": "text of d", "cmid": "d"}),
            ] {
                assert!(test.desk.ask(session, &command).await);
            }
            let target = supervisor.supervisor.delivery_target(session).unwrap();
            let right = serde_json::to_value(&target).unwrap();

            // During a pause nobody is asked, whatever becomes of the message.
            let pause = |paused: bool| json!({"type": "set_paused", "paused": paused});
            assert!(test.desk.ask(session, &pause(true)).await);
            if way != "message" {
                test.ask(session, way, &right).await;
            }
            assert_eq!(test.hint(), None, "{way} {session}");
            assert!(test.desk.ask(session, &pause(false)).await);
            if session == ACTOR {
                let before = test.desk.seen(session);
                test.desk.fail(&[Fault::Before, Fault::Before]);
                assert!(!test.ask(session, way, &right).await);
                assert_eq!(test.desk.seen(session), before);
                assert_eq!(test.hint(), None, "{way}: it is not stored");
            }

            assert!(test.ask(session, way, &right).await, "{way} {session}");
            assert_eq!(test.hint(), Some((session.to_owned(), target)), "{way}");
            let first = waiting(&test.desk, session)[0].clone();
            let text = match way {
                "message" => "text of m",
                "draft" => "text of d",
                _ => "text of b",
            };
            assert_eq!(first, text, "{way} {session}");

            // Neither a repeat nor another message asks in the same turn.
            if way == "message" {
                assert!(test.ask(session, way, &right).await);
            }
            let mut other = message("n");
            other["wrap_up_target"] = right;
            assert!(test.desk.ask(session, &other).await);
            assert_eq!(test.hint(), None, "{way} {session}: asked twice");
            assert!(test.desk.left.try_recv().is_err(), "it waits for the end");
        }
        assert_eq!(test.desk.seen(HUB), test.desk.seen(ACTOR), "{way}");
        test.reports.abort();
        test.desk.host.shutdown().await.unwrap();
    }
}

/// A client that saw another turn does not end this one.
#[tokio::test]
async fn the_agent_is_not_asked_for_another_turn() {
    let mut test = Asked::new().await;
    for session in [HUB, ACTOR] {
        for (cmid, target) in [
            (
                "x",
                json!({"worker_epoch": "test-epoch", "turn_id": "turn-0"}),
            ),
            ("y", json!({"worker_epoch": "old", "turn_id": "turn-1"})),
            ("z", Value::Null),
        ] {
            let mut message = message(cmid);
            message["wrap_up_target"] = target;
            assert!(test.desk.ask(session, &message).await);
            assert_eq!(test.hint(), None, "{session} {cmid}");
        }
        assert_eq!(waiting(&test.desk, session).len(), 3);
    }
    let live = soon("a hint", async {
        let target = json!({"worker_epoch": "test-epoch", "turn_id": "turn-1"});
        test.ask(ACTOR, "message", &target).await
    });
    assert!(live.await);
    assert!(test.hint().is_some(), "the worker could be asked");
    test.reports.abort();
    test.desk.host.shutdown().await.unwrap();
}
