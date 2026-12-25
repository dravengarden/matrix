//! Side questions: they reach a running Claude worker without the queue, the
//! launch gate or a turn. Asked here as a client asks them.
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::broadcast;

use super::hub::HubController;
use super::login::MACHINE;
use super::machine::{AsideStop, Machine};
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
    side_question::limit_for_test(&controller.state().accounts, 0, 0, usize::MAX);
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
    tells(controller, machine, session, (question, question), event).await;
}

/// The Machine reports something of this request and conversation, and clients hear it.
async fn tells(
    controller: &HubController,
    machine: &Machine,
    session: &str,
    of: (&str, &str),
    event: BtwEventPayload,
) {
    let mut events = controller.state().hub.subscribe();
    machine.tell_aside(session, of, event);
    let heard = async {
        loop {
            let event = events.recv().await.unwrap();
            if let Outbound::BtwEvent { request_id, .. } = event.outbound()
                && request_id == of.0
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
    // Another Provider has one per session, and none per account.
    for session in ["other-0", "other-1"] {
        controller.add_session_of("codex", session).await;
        machine.run_idle(session, Vec::new());
        settles(|| state.hub.status(session) == Some(crate::agent_model::Status::Running)).await;
        assert_eq!(ask(state, session, "one"), None);
        assert!(ask(state, session, "two").is_some());
    }
    asked(&machine, count + 2).await;
}

/// The next error that the clients hear about `question`.
async fn hears(events: &mut broadcast::Receiver<Arc<FanoutFrame>>, question: &str) -> String {
    let heard = async {
        loop {
            let event = events.recv().await.unwrap();
            if let Outbound::BtwEvent {
                request_id,
                event: BtwEventPayload::Error { message },
                ..
            } = event.outbound()
                && request_id == question
            {
                return message.clone();
            }
        }
    };
    let heard = tokio::time::timeout(Duration::from_secs(60), heard).await;
    heard.expect("the clients heard nothing")
}

/// It waits in the Controller until the connection writes it. Nothing here
/// lets that run between the question and the change.
#[tokio::test]
async fn a_question_that_waited_is_checked_again_and_never_sent_later() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut controller = two_used(&machine, directory.path()).await;
    let accounts = Arc::clone(&controller.state().accounts);
    let mut events = controller.state().hub.subscribe();

    assert_eq!(ask(controller.state(), FIRST, "renewed"), None);
    side_question::renew_for_test(&accounts, FIRST, i64::MAX);
    let refused = hears(&mut events, "renewed").await;
    assert!(refused.contains("renewed"), "{refused}");
    side_question::renew_for_test(&accounts, FIRST, 0);

    // The connection ends, and another one comes.
    assert_eq!(ask(controller.state(), FIRST, "cut"), None);
    controller.disconnect();
    let refused = hears(&mut events, "cut").await;
    assert!(refused.contains("connection"), "{refused}");
    controller.reconnect(&machine).await;
    machine.settled().await;
    assert_eq!(machine.asked_aside(), 0);

    // None of them kept the turn.
    assert_eq!(ask(controller.state(), FIRST, "held"), None);
    let recorder = crate::server::provider_accounts::controls::refusal_recorder(&accounts);
    let [_, error, _] = super::cases::refusals();
    let stored = recorder(crate::remote_runtime::account_gate::Failure {
        session_id: SECOND.into(),
        ending: format!("error: {error}"),
        auth_generation: None,
    });
    hears(&mut events, "held").await;
    stored.unwrap().await.unwrap();
    assert!(!side_question::has_turn_for_test(&accounts, FIRST));
    machine.settled().await;
    assert_eq!(machine.asked_aside(), 0);
}

#[tokio::test]
async fn clearing_a_question_frees_its_turn_once_the_worker_confirmed_it() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = two_used(&machine, directory.path()).await;
    let state = controller.state();
    let free = || !side_question::has_turn_for_test(&state.accounts, FIRST);
    let stopped = async |count: usize| {
        settles(|| machine.stopped_aside() == count).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(ask(state, FIRST, "one"), None);
    asked(&machine, 1).await;
    for (count, answer) in [AsideStop::Lost, AsideStop::Refused]
        .into_iter()
        .enumerate()
    {
        machine.stop_aside(answer);
        assert!(clear(state, PERSON, FIRST, "one"));
        assert!(ask(state, SECOND, "two").is_some(), "still queued");
        stopped(count + 1).await;
        assert!(ask(state, SECOND, "two").is_some(), "{answer:?}");
    }
    // Confirmed for another conversation, then for this one.
    machine.stop_aside(AsideStop::Accepted);
    assert!(clear(state, PERSON, FIRST, "two"));
    stopped(3).await;
    assert!(ask(state, SECOND, "two").is_some());
    assert!(clear(state, PERSON, FIRST, "one"));
    settles(free).await;
    // The worker may still say that the provider did not stop.
    let unconfirmed = says("Side discard was not confirmed");
    tells(&controller, &machine, FIRST, ("", "one"), unconfirmed).await;
    let refused = ask(state, SECOND, "two").unwrap();
    assert!(refused.contains("without a clear answer"), "{refused}");
    assert!(clear(state, PERSON, SECOND, "two"));

    // Its ending frees the turn too, and so does the loss of its worker.
    machine.stop_aside(AsideStop::Lost);
    assert_eq!(ask(state, FIRST, "one"), None);
    asked(&machine, 2).await;
    assert!(clear(state, PERSON, FIRST, "one"));
    ends(
        &controller,
        &machine,
        FIRST,
        "one",
        BtwEventPayload::Cancelled,
    )
    .await;
    assert_eq!(ask(state, FIRST, "one"), None);
    asked(&machine, 3).await;
    machine.lose_worker(FIRST);
    settles(|| state.hub.status(FIRST) == Some(crate::agent_model::Status::Crashed)).await;
    assert!(ask(state, SECOND, "two").is_some());
    assert!(free());
    assert!(clear(state, PERSON, SECOND, "two"));
    assert_eq!(ask(state, SECOND, "two"), None);
    asked(&machine, 4).await;
}

/// The answer to a Clear comes after the next question of the same name.
#[tokio::test]
async fn a_late_confirmation_frees_only_the_question_that_was_cleared() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = two_used(&machine, directory.path()).await;
    let state = controller.state();
    let has_turn = || side_question::has_turn_for_test(&state.accounts, FIRST);
    machine.stop_aside(AsideStop::Lost);
    assert!(clear(state, PERSON, FIRST, "one"), "nothing to clear yet");
    assert_eq!(ask(state, FIRST, "one"), None);
    asked(&machine, 1).await;
    assert!(clear(state, PERSON, FIRST, "one"));
    settles(|| machine.stopped_aside() == 2).await;
    ends(
        &controller,
        &machine,
        FIRST,
        "one",
        BtwEventPayload::Cancelled,
    )
    .await;
    assert_eq!(ask(state, FIRST, "one"), None);
    asked(&machine, 2).await;
    machine.answer_late_stops();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(has_turn(), "freed by an earlier Clear");
    assert!(ask(state, SECOND, "two").is_some());
    // Its own Clear frees it.
    assert!(clear(state, PERSON, FIRST, "one"));
    settles(|| machine.stopped_aside() == 3).await;
    machine.answer_late_stops();
    settles(|| !has_turn()).await;
}

/// The plugin is uninstalled while a question waits for the connection.
#[tokio::test]
async fn a_fenced_plugin_is_sent_no_question_that_waited() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = two_used(&machine, directory.path()).await;
    let state = controller.state();
    controller.add_session_of("codex", "other").await;
    machine.run_idle("other", Vec::new());
    settles(|| state.hub.status("other") == Some(crate::agent_model::Status::Running)).await;
    let mut events = state.hub.subscribe();
    let fences = &state.plugin_lifecycle_fences;
    for (session, provider) in [(FIRST, "claude-code"), ("other", "codex")] {
        let key = (MACHINE.to_owned(), provider.to_owned());
        for (fence, reason) in [
            (PluginFenceState::Uninstalling, "uninstalling"),
            (PluginFenceState::NeedsReconcile, "reconcile"),
        ] {
            assert_eq!(ask(state, session, "one"), None);
            fences.write().insert(key.clone(), fence);
            let refused = hears(&mut events, "one").await;
            assert!(refused.contains(reason), "{provider}: {refused}");
            assert!(!side_question::has_turn_for_test(&state.accounts, session));
            fences.write().remove(&key);
        }
    }
    machine.settled().await;
    assert_eq!(machine.asked_aside(), 0);
}

/// The question was written, and the connection ends without an answer.
#[tokio::test]
async fn an_uncertain_question_is_told_and_keeps_its_turn() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let mut controller = two_used(&machine, directory.path()).await;
    let mut events = controller.state().hub.subscribe();
    machine.silence_aside();
    assert_eq!(ask(controller.state(), FIRST, "one"), None);
    asked(&machine, 1).await;
    controller.reconnect(&machine).await;
    let told = hears(&mut events, "one").await;
    assert!(told.contains("uncertain"), "{told}");
    let accounts = &controller.state().accounts;
    assert!(side_question::has_turn_for_test(accounts, FIRST));
    assert!(ask(controller.state(), SECOND, "two").is_some());
    machine.settled().await;
    assert_eq!(machine.asked_aside(), 1, "sent again");
}

#[tokio::test]
async fn a_refused_stop_leaves_the_question_its_turn() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = two_used(&machine, directory.path()).await;
    let state = controller.state();
    assert_eq!(ask(state, FIRST, "one"), None);
    asked(&machine, 1).await;
    machine.stop_aside(AsideStop::Refused);
    let mut events = state.hub.subscribe();
    let stop = serde_json::json!({
        "type": "btw_cancel", "session_id": FIRST, "request_id": "one",
        "conversation_id": "one",
    });
    client_ws::side_question(state, PERSON, serde_json::from_value(stop).unwrap()).unwrap();
    let told = hears(&mut events, "one").await;
    assert!(told.contains("did not confirm the stop"), "{told}");
    assert!(ask(state, FIRST, "two").is_some());
    assert!(ask(state, SECOND, "two").is_some());
    ends(
        &controller,
        &machine,
        FIRST,
        "one",
        BtwEventPayload::Cancelled,
    )
    .await;
    assert_eq!(ask(state, SECOND, "two"), None);
    asked(&machine, 2).await;
}

/// Another client asks all the time while the ending arrives.
#[tokio::test]
async fn no_question_passes_between_an_ending_and_what_it_says() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = two_used(&machine, directory.path()).await;
    let state = controller.state();
    for round in 1..=40 {
        assert_eq!(ask(state, FIRST, "one"), None);
        asked(&machine, round).await;
        let accounts = Arc::clone(&state.accounts);
        let asking = tokio::task::spawn_blocking(move || {
            loop {
                match side_question::begin(&accounts, SECOND, "two", "two") {
                    Err(refused) if refused.contains("still running") => {}
                    decided => return decided,
                }
            }
        });
        let unclear = says("The provider could not answer.");
        ends(&controller, &machine, FIRST, "one", unclear).await;
        let decided = asking.await.unwrap();
        assert!(decided.is_err(), "asked in round {round}");
        assert!(clear(state, PERSON, SECOND, "two"));
    }
}

#[tokio::test]
async fn a_question_keeps_its_turn_until_the_hold_is_stored() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = two_used(&machine, directory.path()).await;
    let state = controller.state();
    assert_eq!(ask(state, FIRST, "one"), None);
    asked(&machine, 1).await;
    let stalled = controller.stall_account_writes().await;
    let rejected = says("This provider needs you to sign in again.");
    ends(&controller, &machine, FIRST, "one", rejected).await;
    // Neither Clear nor another ending frees it.
    assert!(clear(state, PERSON, FIRST, "one"));
    ends(
        &controller,
        &machine,
        FIRST,
        "one",
        BtwEventPayload::Cancelled,
    )
    .await;
    settles(|| machine.stopped_aside() == 1).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let has_turn = || side_question::has_turn_for_test(&state.accounts, FIRST);
    assert!(has_turn(), "free before the hold is stored");
    drop(stalled);
    settles(|| !has_turn()).await;
    controller.end(End::Crash).await;
    let controller = HubController::start(directory.path(), &machine).await;
    assert!(claude_hold(&controller.state().accounts, FIRST).is_some());
}

/// Whatever ended the last one: an answer, a stop, Clear or an error.
#[tokio::test]
async fn an_account_is_asked_at_a_limited_rate() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = two_used(&machine, directory.path()).await;
    let state = controller.state();
    let limit = |between, after_error, per_hour| {
        side_question::limit_for_test(&state.accounts, between, after_error, per_hour);
    };
    let limited = |session| {
        let refused = ask(state, session, "two").expect("not limited");
        assert!(refused.contains("Ask again in"), "{refused}");
    };
    let answered = || BtwEventPayload::Completed {
        answer: "because".into(),
        synthetic: false,
    };
    limit(0, 0, 2);
    for (done, ending) in [answered(), BtwEventPayload::Cancelled]
        .into_iter()
        .enumerate()
    {
        assert_eq!(ask(state, FIRST, "one"), None);
        asked(&machine, done + 1).await;
        ends(&controller, &machine, FIRST, "one", ending).await;
    }
    limited(FIRST);
    limited(SECOND);

    limit(0, 3000, usize::MAX);
    assert_eq!(ask(state, FIRST, "one"), None);
    asked(&machine, 3).await;
    let used_up = says("The usage limit is reached. Try again later.");
    ends(&controller, &machine, FIRST, "one", used_up).await;
    limited(FIRST);
    limited(SECOND);

    limit(60 * 1000, 0, usize::MAX);
    settles(|| ask(state, FIRST, "one").is_none()).await;
    asked(&machine, 4).await;
    ends(&controller, &machine, FIRST, "one", answered()).await;
    limited(FIRST);
    limited(SECOND);
    assert_eq!(machine.asked_aside(), 4);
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

#[tokio::test]
async fn bound_claude_refuses_a_stale_side_question_without_asking_the_machine() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = two_used(&machine, directory.path()).await;
    let state = controller.state();
    let runtime = state.runtime_router.runtime(MACHINE).unwrap();
    let mut worker = runtime.worker_snapshot(FIRST).unwrap();
    let mut meta = state.hub.session_info(FIRST).unwrap().meta;
    meta.id = "bound".into();
    let mut binding = crate::execution_environment::fixture().decode().unwrap();
    binding.runtime.machine_id.clone_from(&meta.machine_id);
    binding.runtime.cwd.clone_from(&meta.cwd);
    binding.environment.machine_id = "executor".into();
    let mut behavior = crate::provider_behavior::legacy_behavior("claude-code");
    let execution = serde_json::json!({
        "interface": "jsonrpc_v1",
        "executor_digests": [binding.environment.executor_digest],
    });
    behavior.execution = Some(serde_json::from_value(execution).unwrap());
    meta.provider_behavior = Some(behavior);
    meta.execution_binding = Some(crate::execution_environment::ExecutionBinding::from_record(
        serde_json::to_value(binding).unwrap(),
    ));
    meta.require_runtime_launch().unwrap();
    worker.session_id.clone_from(&meta.id);
    let launch = worker.launch.as_mut().unwrap();
    launch.session_id.clone_from(&meta.id);
    launch.execution_binding.clone_from(&meta.execution_binding);
    launch.provider_behavior.clone_from(&meta.provider_behavior);
    assert!(state.hub.project_persisted_session(meta));
    assert!(state.hub.matches_runtime_snapshot_binding(&worker));
    let bound = crate::remote_runtime::RemoteRuntime::for_test(state.hub.clone(), vec![worker]);
    bound.connect_for_test();
    state.runtime_router.install(MACHINE.into(), bound);
    assert_eq!(
        ask(state, "bound", "one").as_deref(),
        Some("Side questions do not work in this session.")
    );
    assert_eq!(machine.asked_aside(), 0);
}
