//! Side questions: they reach a running Claude worker without the queue, the
//! launch gate or a turn. Asked here as a client asks them.
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::broadcast;

use super::hub::HubController;
use super::login::MACHINE;
use super::machine::Machine;
use super::{Controller as _, End};
use crate::core::{FanoutFrame, Hub, Outbound};
use crate::prompt_origin::RequestCaller;
use crate::runtime_wire::BtwEventPayload;
use crate::server::provider_accounts::controls::{claude_hold, side_question};
use crate::server::{AppState, PluginFenceState, client_ws};

const FIRST: &str = "claude-0";
const SECOND: &str = "claude-1";

const PERSON: &RequestCaller = &RequestCaller::Person;

fn says(message: &str) -> BtwEventPayload {
    BtwEventPayload::Error {
        message: message.into(),
    }
}

/// A question that has its own name also as a conversation. Returns the refusal.
fn ask(state: &Arc<AppState>, session: &str, question: &str) -> Option<String> {
    let mut events = state.hub.subscribe();
    let ask = serde_json::json!({
        "type": "btw_ask", "session_id": session, "request_id": question,
        "conversation_id": question, "question": "why?", "history": [],
    });
    client_ws::side_question(state, PERSON, serde_json::from_value(ask).unwrap()).unwrap();
    refusal(&mut events)
}

fn refusal(events: &mut broadcast::Receiver<Arc<FanoutFrame>>) -> Option<String> {
    while let Ok(event) = events.try_recv() {
        if let Outbound::BtwEvent {
            event: BtwEventPayload::Error { message },
            ..
        } = event.outbound()
        {
            return Some(message.clone());
        }
    }
    None
}

fn clear(state: &Arc<AppState>, caller: &RequestCaller, session: &str, conversation: &str) -> bool {
    let clear = serde_json::json!({
        "type": "btw_discard", "session_id": session, "conversation_id": conversation,
    });
    client_ws::side_question(state, caller, serde_json::from_value(clear).unwrap()).is_ok()
}

/// Two sessions of one account, each with a worker that has answered once.
async fn two_used(machine: &Machine, directory: &std::path::Path) -> HubController {
    let controller = HubController::start(directory, machine).await;
    controller.start_without_gap();
    for (sent, session) in [FIRST, SECOND].into_iter().enumerate() {
        controller.add_session(session).await;
        controller.submit(session, session, "first").await;
        assert!(machine.wait_for(sent + 1).await, "not delivered");
    }
    machine.finish_all();
    let hub = &controller.state().hub;
    settles(|| {
        let running = Some(crate::agent_model::Status::Running);
        hub.status(FIRST) == running && hub.status(SECOND) == running
    })
    .await;
    controller
}

async fn settles(done: impl Fn() -> bool) {
    let waits = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let waited = tokio::time::timeout(Duration::from_secs(60), waits).await;
    waited.expect("it did not happen");
}

/// The Machine reports how `question` of `session` ended, and clients hear it.
async fn ends(
    controller: &HubController,
    machine: &Machine,
    session: &str,
    question: &str,
    event: BtwEventPayload,
) {
    let mut events = controller.state().hub.subscribe();
    machine.tell_aside(session, (question, question), event);
    let heard = async {
        loop {
            let event = events.recv().await.unwrap();
            if let Outbound::BtwEvent { request_id, .. } = event.outbound()
                && request_id == question
            {
                return;
            }
        }
    };
    let heard = tokio::time::timeout(Duration::from_secs(60), heard).await;
    heard.expect("the clients heard nothing");
}

async fn asked(machine: &Machine, count: usize) {
    settles(|| machine.asked_aside() >= count).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(machine.asked_aside(), count);
}

#[tokio::test]
async fn a_sign_in_rejected_beside_a_turn_holds_the_account() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = two_used(&machine, directory.path()).await;
    let state = controller.state();
    assert_eq!(ask(state, FIRST, "one"), None);
    asked(&machine, 1).await;
    let rejected = says("This provider needs you to sign in again.");
    ends(&controller, &machine, FIRST, "one", rejected).await;
    // Held when the person hears of it, and for work that waits as well.
    assert!(claude_hold(&state.accounts, SECOND).is_some());
    assert!(ask(state, FIRST, "one").is_some(), "asked again");
    controller.submit(SECOND, "second", "second").await;
    assert_eq!(machine.settled().await.len(), 2, "sent while held");
    assert_eq!(machine.asked_aside(), 1);
    // The hold is the stored one: it is there after a crash, and the owner's
    // release ends it.
    controller.end(End::Crash).await;
    let controller = HubController::start(directory.path(), &machine).await;
    controller.start_without_gap();
    assert_eq!(machine.settled().await.len(), 2, "a restart sent");
    controller.release_account().await;
    assert!(machine.wait_for(3).await, "still held");
}

/// Each may stand for a refusal of the account that the worker did not name.
#[tokio::test]
async fn an_unclear_ending_stops_side_questions_until_a_person_cleared_it() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = two_used(&machine, directory.path()).await;
    let state = controller.state();
    let endings = [
        says("The provider could not answer."),
        says("No answer came within five minutes."),
        says("Side question failed"),
        says("a sentence of a later release"),
        BtwEventPayload::Completed {
            answer: "API Error: 403".into(),
            synthetic: true,
        },
    ];
    for (done, ending) in endings.into_iter().enumerate() {
        let told = format!("{ending:?}");
        assert_eq!(ask(state, FIRST, "one"), None, "{told}");
        asked(&machine, done + 1).await;
        ends(&controller, &machine, FIRST, "one", ending).await;
        assert!(ask(state, FIRST, "one").is_some(), "a retry after {told}");
        // Another conversation shows nothing yet, and an automation sees nothing.
        assert!(clear(state, PERSON, SECOND, "two"));
        assert!(!clear(state, &RequestCaller::Automation, FIRST, "one"));
        assert!(
            ask(state, SECOND, "two").is_some(),
            "another session, {told}"
        );
        assert_eq!(machine.asked_aside(), done + 1, "{told}");
        // Only side questions wait for the person.
        assert_eq!(claude_hold(&state.accounts, FIRST), None, "{told}");
        // The refusal told "two" about it, as after a reload of the page.
        let seen = [(FIRST, "one"), (SECOND, "two")][done % 2];
        assert!(clear(state, PERSON, seen.0, seen.1));
    }
}

#[tokio::test]
async fn only_a_person_asks_beside_a_turn() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = two_used(&machine, directory.path()).await;
    let state = controller.state();
    let others = [
        RequestCaller::Automation,
        RequestCaller::Agent {
            session_id: SECOND.into(),
        },
    ];
    for caller in others {
        for command in ["btw_ask", "btw_cancel", "btw_discard"] {
            let command = serde_json::json!({
                "type": command, "session_id": FIRST, "request_id": "r",
                "conversation_id": "c", "question": "why?", "history": [],
            });
            let command = serde_json::from_value(command).unwrap();
            let answer = client_ws::side_question(state, &caller, command);
            assert!(answer.is_err(), "{caller:?}");
        }
    }
    assert_eq!(ask(state, FIRST, "one"), None);
    asked(&machine, 1).await;
}

#[tokio::test]
async fn one_side_question_runs_per_session_and_account() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = two_used(&machine, directory.path()).await;
    let state = controller.state();
    let mut count = 0;
    let endings = [
        BtwEventPayload::Completed {
            answer: "because".into(),
            synthetic: false,
        },
        BtwEventPayload::Cancelled,
        says("The usage limit is reached. Try again later."),
    ];
    for ending in endings {
        assert_eq!(ask(state, FIRST, "one"), None);
        count += 1;
        asked(&machine, count).await;
        // Neither the same one again, nor another, nor one of another session.
        for (session, question) in [(FIRST, "one"), (FIRST, "two"), (SECOND, "one")] {
            assert!(ask(state, session, question).is_some());
        }
        // An unconfirmed stop leaves it running.
        let unconfirmed = says("The provider did not confirm the stop.");
        ends(&controller, &machine, FIRST, "one", unconfirmed).await;
        assert!(ask(state, SECOND, "two").is_some());
        ends(&controller, &machine, FIRST, "one", ending).await;
    }
    // Clearing it ends it, for this conversation only.
    assert_eq!(ask(state, FIRST, "one"), None);
    assert!(clear(state, PERSON, FIRST, "two"));
    assert!(ask(state, SECOND, "two").is_some());
    assert!(clear(state, PERSON, FIRST, "one"));
    assert_eq!(ask(state, SECOND, "two"), None);
    asked(&machine, count + 2).await;
}

#[tokio::test]
async fn side_questions_pass_the_checks_of_other_sends() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = two_used(&machine, directory.path()).await;
    let state = controller.state();
    let provider = (MACHINE.to_owned(), "claude-code".to_owned());
    let fences = &state.plugin_lifecycle_fences;
    (fences.write()).insert(provider.clone(), PluginFenceState::Uninstalling);
    let refused = ask(state, FIRST, "one").unwrap();
    assert!(refused.contains("uninstalling"), "{refused}");
    fences.write().remove(&provider);

    side_question::renew_for_test(&state.accounts, FIRST, i64::MAX);
    let refused = ask(state, FIRST, "one").unwrap();
    assert!(refused.contains("renewed"), "{refused}");
    side_question::renew_for_test(&state.accounts, FIRST, 0);

    controller.add_session_of("claude-code", "retired").await;
    let refused = ask(state, "retired", "one").unwrap();
    assert!(refused.contains("retired"), "{refused}");
    assert_eq!(machine.asked_aside(), 0);
    // None of them took the turn.
    assert_eq!(ask(state, FIRST, "one"), None);
    asked(&machine, 1).await;
}

#[tokio::test]
async fn without_the_account_records_no_side_question_is_sent() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = two_used(&machine, directory.path()).await;
    let meta = controller.state().hub.session_info(FIRST).unwrap().meta;
    let mut fixture = crate::server::peer_notices::tests::document_fixture().await;
    let state = Arc::get_mut(&mut fixture.state).unwrap();
    Arc::get_mut(&mut state.accounts).unwrap().store = None;
    let hub: &Hub = &state.hub;
    assert!(hub.project_persisted_session(meta));
    let refused = ask(&fixture.state, FIRST, "one").unwrap();
    assert!(refused.contains("account records"), "{refused}");
}

/// Nobody asks again but a person, and no worker starts for a question.
#[tokio::test]
async fn a_side_question_is_never_repeated_and_starts_no_worker() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut controller = two_used(&machine, directory.path()).await;
    controller.add_session("unused").await;
    let launches = machine.launches();
    assert!(ask(controller.state(), "unused", "one").is_some());
    assert_eq!(ask(controller.state(), FIRST, "one"), None);
    asked(&machine, 1).await;
    controller.reconnect(&machine).await;
    machine.settled().await;
    assert_eq!((machine.asked_aside(), machine.launches()), (1, launches));
    controller.end(End::Crash).await;
    let _controller = HubController::start(directory.path(), &machine).await;
    machine.settled().await;
    assert_eq!((machine.asked_aside(), machine.launches()), (1, launches));
}
