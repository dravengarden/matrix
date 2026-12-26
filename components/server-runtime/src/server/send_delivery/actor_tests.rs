//! Messages for the running turn, for a session of the Hub and one of an actor:
//! the same request, the same worker, the same end. The worker is this test.
use serde_json::{Value, json};
use tokio::net::UnixStream;

use super::tests::connect_workers;
use super::*;
use crate::{
    matrix_session_rules::stop,
    prompt_origin::RequestCaller,
    remote_runtime::RemoteRuntime,
    runtime_wire::{CoreCommand, Frame, RuntimeEvent, WorkerState, read_frame, write_frame},
    server::{
        capability_exposure::test_support::OWNER_ID,
        client_commands::actor::tests::{ACTOR, Desk, HUB},
        peer_notices::tests::worker,
        session_actor::commands::Fault,
    },
};

struct Turn {
    desk: Desk,
    runtime: Arc<RemoteRuntime>,
    peer: UnixStream,
    seq: u64,
}

pub(super) fn as_caller(caller: RequestCaller) -> Extension<AuthenticatedProductRequest> {
    Extension(AuthenticatedProductRequest {
        principal: crate::product_auth::ProductPrincipal {
            user_id: OWNER_ID.into(),
            username: "owner".into(),
            role: crate::admin::AdminRole::Owner,
        },
        caller,
        cookie_session: None,
        device_identity: None,
        permissions: None,
    })
}

/// What the worker says to the one command that it gets, if anything.
type Says = Option<&'static str>;

impl Turn {
    /// Both sessions have a turn that takes messages.
    async fn new() -> Self {
        // The Machine would first have to admit a named account.
        let mut desk = Desk::on("default", "test-native").await;
        let workers = [HUB, ACTOR].map(|id| {
            let mut snapshot = worker(id, "busy");
            snapshot.current_turn_id = Some("turn-1".into());
            snapshot.supports_current_turn = true;
            snapshot.delivery_controls.version = 1;
            snapshot
        });
        let (runtime, peer) = connect_workers(&desk.fixture, workers.into()).await;
        desk.both(Status::Busy, None, stop::Reason::Other).await;
        Self {
            desk,
            runtime,
            peer,
            seq: 0,
        }
    }

    fn state(&self) -> &Arc<AppState> {
        &self.desk.fixture.state
    }

    async fn event(&mut self, session: &str, event: RuntimeEvent) {
        self.seq += 1;
        let event = Frame::WorkerEvent {
            agent_no: None,
            diagnostics: Vec::new(),
            session_id: session.into(),
            worker_epoch: "test-epoch".into(),
            runtime_seq: self.seq,
            event,
        };
        write_frame(&mut self.peer, &event).await.unwrap();
    }

    /// The worker gets one steer or cancel, and answers it.
    async fn answer(&mut self, session: &str, says: &str) {
        let (command_id, cmid) = loop {
            let next = tokio::time::timeout(Duration::from_secs(10), read_frame(&mut self.peer));
            let frame = next.await.expect("a command for the worker");
            let frame = frame.unwrap().unwrap();
            if let Frame::CoreCommand {
                command:
                    CoreCommand::Steer {
                        command_id, cmid, ..
                    }
                    | CoreCommand::CancelTurn {
                        command_id, cmid, ..
                    },
            } = frame
            {
                break (command_id, cmid);
            }
        };
        let ack = Frame::CommandAck {
            session_id: session.into(),
            command_id,
            accepted: true,
            reason: None,
            busy: None,
        };
        write_frame(&mut self.peer, &ack).await.unwrap();
        let update = json!({
            "sessionUpdate": crate::runtime_wire::STEERING_RESULT_UPDATE,
            "cmid": cmid, "outcome": says,
        });
        let update = RuntimeEvent::Update { update, cmid: None };
        self.event(session, update).await;
    }

    /// The turn ends, as the worker and as the session see it.
    async fn turn_ends(&mut self, session: &str) {
        let ended = RuntimeEvent::TurnEnded {
            turn_id: "turn-1".into(),
            stop_reason: "cancelled".into(),
            usage: None,
        };
        self.event(session, ended).await;
        let status = RuntimeEvent::Status {
            state: WorkerState::Running,
            detail: None,
        };
        self.event(session, status).await;
    }

    async fn receipt(&self, session: &str, operation: &str) -> Value {
        let read = async {
            loop {
                let path = Path((session.to_owned(), operation.to_owned()));
                let response = receipt(State(self.state().clone()), path).await;
                let bytes = axum::body::to_bytes(response.into_body(), 65_536);
                let body: Value = serde_json::from_slice(&bytes.await.unwrap()).unwrap();
                if body["status"] != "pending" {
                    return body;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let limit = Duration::from_secs(30);
        tokio::time::timeout(limit, read).await.expect("a receipt")
    }

    /// Send this and return the receipt.
    async fn send(&mut self, session: &str, mut request: Value, says: Says, ends: bool) -> Value {
        let operation = request["operation"].as_str().unwrap().to_owned();
        let target = self.state().supervisor.delivery_target(session);
        request["target"] = json!(target.expect("a turn runs"));
        let request = serde_json::from_value(request).unwrap();
        let (state, id) = (self.state().clone(), session.to_owned());
        let sent = tokio::spawn(submit(state, id, RequestCaller::Person, request));
        if let Some(says) = says {
            self.answer(session, says).await;
        }
        if ends {
            self.turn_ends(session).await;
        }
        sent.await.unwrap();
        self.receipt(session, &operation).await
    }

    /// Whether the worker was asked for anything that nobody answered.
    fn quiet(&self) -> bool {
        self.runtime.pending_for_test().is_empty()
    }

    async fn queue(&mut self, cmids: &[&str]) {
        for session in [HUB, ACTOR] {
            for cmid in cmids {
                let text = format!("text of {cmid}");
                let submit = json!({"type": "submit", "text": text, "cmid": cmid});
                assert!(self.desk.ask(session, &submit).await);
            }
        }
        self.same();
    }

    fn same(&self) {
        assert_eq!(self.desk.seen(HUB), self.desk.seen(ACTOR));
    }

    fn texts(&self, session: &str) -> Vec<String> {
        let value = self.desk.value(session);
        let rows = value["queue"].as_array().unwrap().iter();
        rows.map(|row| row["text"].as_str().unwrap().to_owned())
            .collect()
    }

    fn steer_of(&self, session: &str, place: usize, operation: &str) -> Value {
        let id = self.desk.ids(session, "queue")[place].clone();
        json!({
            "text": self.texts(session)[place], "delivery": "current_turn", "operation": operation,
            "consume_source": {"kind": "queued", "id": id},
        })
    }
}

#[tokio::test]
async fn a_queued_prompt_joins_the_turn_once_or_stays_where_it_was() {
    let mut turn = Turn::new().await;
    turn.queue(&["a", "b", "c"]).await;
    for session in [HUB, ACTOR] {
        let arrives = turn.steer_of(session, 0, "arrives");
        let receipt = turn
            .send(session, arrives.clone(), Some("injected"), false)
            .await;
        assert_eq!(receipt["status"], "injected", "{session}: {receipt}");
        assert_eq!(turn.texts(session), ["text of b", "text of c"]);
        // The same operation again reaches nobody, and takes no other row.
        let again = turn.send(session, arrives, None, false).await;
        assert_eq!(again, receipt);
        assert_eq!(turn.texts(session), ["text of b", "text of c"]);

        let lost = turn.steer_of(session, 0, "lost");
        let receipt = turn.send(session, lost, Some("unknown"), false).await;
        assert_eq!(receipt["status"], "unknown", "{session}: {receipt}");
        // It may be with the agent, so it is held. The Hub lets a client change
        // what the held row says, and holds it all the same.
        let id = turn.desk.ids(session, "queue")[0].clone();
        let edit = json!({"type": "edit_queued", "id": id, "text": "other", "cmid": "edit"});
        turn.desk.ask(session, &edit).await;
        let says = if session == HUB { "other" } else { "text of b" };
        let other = turn.steer_of(session, 0, "other");
        let receipt = turn.send(session, other, None, false).await;
        assert_eq!(receipt["status"], "not_delivered", "{session}: {receipt}");
        assert_eq!(turn.texts(session), [says, "text of c"]);
    }
    turn.desk
        .both(Status::Running, None, stop::Reason::Other)
        .await;
    for session in [HUB, ACTOR] {
        let go = json!({"type": "set_paused", "paused": false});
        assert!(turn.desk.ask(session, &go).await);
        assert_eq!(turn.texts(session).len(), 2, "{session}");
    }
    turn.desk.drain().await;
    assert!(turn.desk.left.try_recv().is_err());
    assert_eq!(turn.desk.scalar("SELECT count(*) FROM effects"), 0);
    assert!(turn.quiet());
}

#[tokio::test]
async fn a_row_that_did_not_join_the_turn_is_free_again() {
    let mut turn = Turn::new().await;
    turn.queue(&["a"]).await;
    for session in [HUB, ACTOR] {
        let mut edited = turn.steer_of(session, 0, "edited");
        edited["text"] = json!("what it said before");
        let refused = turn.send(session, edited, None, false).await;
        assert_eq!(refused["status"], "not_delivered", "{session}: {refused}");
        assert_eq!(refused["error"], "The source message was edited elsewhere.");
        let refused = turn.steer_of(session, 0, "refused");
        // Nobody offers it twice once the turn is over.
        let refused = turn
            .send(session, refused, Some("unsupported"), false)
            .await;
        assert_eq!(refused["status"], "not_delivered", "{session}: {refused}");
        let id = turn.desk.ids(session, "queue")[0].clone();
        let edit = json!({"type": "edit_queued", "id": id, "text": "other", "cmid": "edit"});
        assert!(turn.desk.ask(session, &edit).await);
        assert_eq!(turn.texts(session), ["other"]);
    }
    assert!(turn.quiet());
}

/// A message that joined a turn is not taken for a new prompt later, and one
/// that was sent is not steered.
#[tokio::test]
async fn a_message_id_reaches_the_agent_in_one_way() {
    let mut turn = Turn::new().await;
    for session in [HUB, ACTOR] {
        let steer = json!({"text": "now", "delivery": "current_turn", "operation": "one"});
        let receipt = turn.send(session, steer, Some("unknown"), false).await;
        assert_eq!(receipt["status"], "unknown");
        let prompt = json!({"type": "submit", "text": "now", "cmid": "one"});
        turn.desk.ask(session, &prompt).await;
        assert_eq!(turn.texts(session), [""; 0], "{session}");
    }
    // Whoever asks again does not know whether the first attempt arrived.
    let state = turn.state().clone();
    let take = async |operation| take_message(&state, ACTOR, operation, None, "now", &[]).await;
    assert_eq!(take("three").await, Ok(()));
    assert!(take("three").await.is_err());
    turn.queue(&["two"]).await;
    let steer = json!({"text": "again", "delivery": "current_turn", "operation": "two"});
    let refused = turn.send(ACTOR, steer, None, false).await;
    assert_eq!(refused["status"], "not_delivered", "{refused}");
    assert!(turn.quiet());
}

#[tokio::test]
async fn a_message_that_ends_the_turn_is_next_and_passes_a_pause() {
    let mut turn = Turn::new().await;
    turn.queue(&["a"]).await;
    for session in [HUB, ACTOR] {
        let pause = json!({"type": "set_paused", "paused": true});
        assert!(turn.desk.ask(session, &pause).await);
    }
    let request = json!({"text": "instead", "delivery": "interrupt", "operation": "stop"});
    let receipt = turn
        .send(HUB, request.clone(), Some("cancel_requested"), true)
        .await;
    assert_eq!(receipt["status"], "submitted", "{receipt}");
    let sent = turn.desk.left.try_recv().unwrap();
    assert_eq!((sent.text.as_str(), sent.explicit), ("instead", true));

    // The actor hears of the end of the turn after the Controller.
    let ended = crate::matrix_session_rules::session::Command::StatusChanged {
        to: crate::matrix_session_rules::Status::Running,
        reason: stop::Reason::Other,
        by_restart: false,
    };
    let hears = turn.desk.later(ended, Duration::from_millis(300));
    let receipt = turn
        .send(ACTOR, request.clone(), Some("cancel_requested"), true)
        .await;
    hears.await.unwrap();
    assert_eq!(receipt["status"], "submitted", "{receipt}");
    let state = turn.desk.state();
    let sent = state.sent.expect("it left");
    assert_eq!(sent.item.cmid.as_deref(), Some("stop"));
    assert!(sent.requested && state.paused);
    assert_eq!(turn.texts(ACTOR), ["text of a"]);
    assert_eq!(turn.desk.scalar("SELECT count(*) FROM effects"), 1);

    for session in [HUB, ACTOR] {
        assert_eq!(turn.desk.hub().delivery_hold(session), None);
        let again = turn.receipt(session, "stop").await;
        assert_eq!(again["status"], "submitted");
    }
    assert!(turn.quiet());
}

#[tokio::test]
async fn an_interrupt_that_nobody_confirms_holds_the_queue_until_a_person_releases_it() {
    let mut turn = Turn::new().await;
    turn.queue(&["a"]).await;
    for session in [HUB, ACTOR] {
        let request = json!({"text": "x", "delivery": "interrupt", "operation": "stop"});
        let receipt = turn.send(session, request, Some("unknown"), false).await;
        assert_eq!(receipt["status"], "unknown", "{receipt}");
        let hold = turn.desk.hub().delivery_hold(session);
        assert_eq!(hold.as_deref(), Some("stop"), "{session}");
        // Another one does not touch the turn.
        let other = json!({"text": "y", "delivery": "interrupt", "operation": "other"});
        let refused = turn.send(session, other, None, false).await;
        assert_eq!(refused["status"], "not_delivered");
        assert_eq!(
            refused["error"],
            "another interrupt is unresolved; inspect its receipt"
        );
        // Nor does the same one, when nobody has its receipt any more.
        let store = turn.state().store.clone().unwrap();
        let forget = "DELETE FROM agent_api_operations WHERE operation_id='send:stop'";
        store.execute_for_test(forget).await.unwrap();
        let again = json!({"text": "x", "delivery": "interrupt", "operation": "stop"});
        let refused = turn.send(session, again, None, false).await;
        assert_eq!(refused["status"], "not_delivered", "{refused}");
        let hold = turn.desk.hub().delivery_hold(session);
        assert_eq!(hold.as_deref(), Some("stop"), "{session}");
        turn.turn_ends(session).await;
    }
    turn.desk
        .both(Status::Running, None, stop::Reason::Other)
        .await;
    turn.desk.drain().await;
    assert!(turn.desk.left.try_recv().is_err());
    assert_eq!(turn.desk.scalar("SELECT count(*) FROM effects"), 0);

    for session in [HUB, ACTOR] {
        let ask = |caller: RequestCaller, operation: &str| {
            let request = json!({"operation": operation});
            let request = Json(serde_json::from_value(request).unwrap());
            let path = Path(session.to_owned());
            release(
                State(turn.state().clone()),
                as_caller(caller),
                path,
                request,
            )
        };
        let idle = async {
            while (turn.state().supervisor.delivery_target(session)).is_some() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), idle)
            .await
            .unwrap();
        for caller in [
            RequestCaller::agent(session),
            RequestCaller::agent("other"),
            RequestCaller::Automation,
        ] {
            let refused = ask(caller, "stop").await;
            assert_eq!(refused.status(), StatusCode::FORBIDDEN, "{session}");
            let hold = turn.desk.hub().delivery_hold(session);
            assert_eq!(hold.as_deref(), Some("stop"), "{session}");
        }
        let other = ask(RequestCaller::Person, "other").await;
        assert_eq!(other.status(), StatusCode::CONFLICT);
        if session == ACTOR {
            // Nobody knows its end any more, and the actor itself asks for a person.
            turn.desk.never_resolved();
            assert!(!holds::release(turn.state(), session, "stop").await);
            let hold = turn.desk.hub().delivery_hold(session);
            assert_eq!(hold.as_deref(), Some("stop"));
        }
        let released = ask(RequestCaller::Person, "stop").await;
        assert_eq!(released.status(), StatusCode::NO_CONTENT);
        assert_eq!(turn.desk.hub().delivery_hold(session), None);
    }
    assert_eq!(turn.desk.left.try_recv().unwrap().text, "text of a");
    turn.desk.drain().await;
    assert_eq!(turn.desk.scalar("SELECT count(*) FROM effects"), 1);
}

/// Without the word of the ledger, neither the agent nor the turn hears of it.
#[tokio::test]
async fn nothing_reaches_the_turn_if_the_ledger_does_not_take_it() {
    let mut turn = Turn::new().await;
    turn.queue(&["a"]).await;
    let before = turn.desk.value(ACTOR);
    let gone = [Fault::Before, Fault::Before];
    let unknown = [Fault::Before, Fault::Before, Fault::Gone];
    for (count, faults) in [&gone[..], &unknown].into_iter().enumerate() {
        for delivery in ["current_turn", "interrupt"] {
            let request = json!({
                "text": "x", "delivery": delivery, "operation": format!("{delivery}-{count}"),
            });
            turn.desk.fail(faults);
            let refused = turn.send(ACTOR, request, None, false).await;
            turn.desk.commands.faults.lock().clear();
            assert_eq!(refused["status"], "not_delivered", "{refused}");
            assert!(turn.quiet());
        }
    }
    assert_eq!(turn.desk.value(ACTOR), before);
    let state = turn.desk.state();
    assert!(state.steered.is_empty() && state.delivery_hold.is_none());
}
