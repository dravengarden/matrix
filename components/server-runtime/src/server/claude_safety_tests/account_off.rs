//! An account is switched off while a turn of it runs. What the turn still reports is
//! kept, until it ends or its worker is gone, and nothing leaves because of it.
use std::path::Path;
use std::time::Duration;

use serde_json::json;

use super::hub::HubController;
use super::machine::Machine;
use super::{Controller, End, login};
use crate::acp::AgentCommand;
use crate::core::{ACCOUNT_OFF_DETAIL, Event, Status};
use crate::prompt_origin::RequestCaller;
use crate::runtime_wire::RuntimeEvent;
use crate::server::capability_exposure::test_support::OWNER_ID;
use crate::server::client_commands::force_push_queued;
use crate::server::client_ws::side_question;
use crate::server::provider_accounts;
use crate::store::provider_accounts::{Change, Mutation};

const PROVIDERS: [&str; 3] = ["claude-code", "codex", "antigravity"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Off {
    Disabled,
    Revoked,
}

#[derive(Clone, Copy, Debug)]
struct Case {
    provider: &'static str,
    off: Off,
}

fn cases() -> impl Iterator<Item = Case> {
    let both = |provider| [Off::Disabled, Off::Revoked].map(|off| Case { provider, off });
    PROVIDERS.into_iter().flat_map(both)
}

async fn change(controller: &HubController, change: Change) -> bool {
    let accounts = controller.store().provider_accounts(OWNER_ID).await;
    let mutation = Mutation {
        expected_revision: accounts.unwrap().revision,
        change,
    };
    let operation = uuid::Uuid::new_v4().to_string();
    let state = &controller.state().accounts;
    let done = provider_accounts::update_value(state, OWNER_ID, &operation, &mutation).await;
    done.is_ok()
}

async fn switch(controller: &HubController, off: Option<Off>) -> bool {
    let id = controller.hub().session_info("s").unwrap();
    let id = id.meta.provider_account_id;
    let wanted = match off {
        None => Change::SetEnabled { id, enabled: true },
        Some(Off::Disabled) => Change::SetEnabled { id, enabled: false },
        Some(Off::Revoked) => Change::BeginRevocation { id },
    };
    change(controller, wanted).await
}

/// The Service admits the account of Antigravity that this database has.
async fn admit(controller: &HubController) {
    let accounts = controller.store().provider_accounts(OWNER_ID).await;
    let accounts = accounts.unwrap().accounts;
    let account = accounts.iter().find(|one| one.provider_id == "antigravity");
    let Some(account) = account else { return };
    let text = format!(
        "schema = 1\n[accounts]\nantigravity_admitted = [\"{}\"]\n",
        account.id.as_str()
    );
    let report = crate::config::check_text(crate::config::Scope::Service, &text, None);
    let state = controller.state();
    state.service_config.reload(&report).unwrap();
}

async fn add_session(controller: &HubController, provider: &str) {
    let store = controller.store();
    let profile = match provider {
        "codex" => login::sign_in_to_codex(&store).await,
        "antigravity" => login::sign_in_to_antigravity(&store).await,
        _ => return controller.add_session("s").await,
    };
    admit(controller).await;
    let named = |meta: &mut crate::core::SessionMeta| {
        meta.provider_account_id = profile.account_id.clone();
        meta.provider_auth_generation = Some(profile.generation);
    };
    controller.add_changed_session(provider, "s", named).await;
}

/// The worker runs "a", "b" waits behind it, and the account is switched off.
async fn running(directory: &Path, machine: &Machine, case: Case) -> HubController {
    let controller = HubController::start(directory, machine).await;
    controller.start_without_gap();
    add_session(&controller, case.provider).await;
    controller.submit("s", "a", "first").await;
    let started = machine.wait_for(1).await;
    assert!(started, "{case:?}: {}", controller.explain().await);
    machine.echo("s", "a", "first");
    controller.submit("s", "b", "second").await;
    machine.settled().await;
    assert!(switch(&controller, Some(case.off)).await, "{case:?}");
    controller
}

async fn has(controller: &HubController, text: &str) -> bool {
    let hub = controller.hub();
    hub.ensure_resident("s", "test").await.unwrap();
    let (log, _) = hub.snapshot("s").unwrap();
    let said = |event: &Event| serde_json::to_string(event).unwrap().contains(text);
    log.iter().filter(|row| said(&row.event)).count() == 1
}

/// The text is in the transcript, once.
async fn shows(controller: &HubController, text: &str) {
    for _ in 0..500 {
        if has(controller, text).await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{text} is lost\n{}", controller.explain().await);
}

/// A process that comes later finds the text in the Store.
async fn stored(controller: &HubController, text: &str) {
    let store = controller.store();
    for _ in 0..500 {
        let rows = store.durable_session_events_after("s", -1, 1_000).await;
        if (rows.unwrap().iter()).any(|row| format!("{row:?}").contains(text)) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{text} is not stored\n{}", controller.explain().await);
}

async fn until(controller: &HubController, status: Status) {
    for _ in 0..1_500 {
        if controller.hub().status("s") == Some(status) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("never {status:?}\n{}", controller.explain().await);
}

fn reason(controller: &HubController) -> Option<String> {
    let (log, _) = controller.hub().snapshot("s").unwrap();
    log.iter().rev().find_map(|entry| match &entry.event {
        Event::Lifecycle { detail, .. } => Some(detail.clone()),
        _ => None,
    })?
}

fn queued(controller: &HubController) -> Vec<String> {
    let (queue, _) = controller.hub().queue_and_drafts("s", |_| true).unwrap();
    queue.into_iter().map(|row| row.text).collect()
}

/// The session is idle for this reason, what waits is there, and nothing was sent.
async fn stopped(controller: &HubController, machine: &Machine, case: Case) {
    until(controller, Status::Interrupted).await;
    let _ = controller.state().supervisor.open("s");
    let sent = machine.settled().await;
    assert_eq!((sent.len(), machine.launches()), (1, 1), "{case:?}");
    assert_eq!(controller.hub().status("s"), Some(Status::Interrupted));
    assert_eq!(reason(controller).as_deref(), Some(ACCOUNT_OFF_DETAIL));
    assert_eq!(queued(controller), ["second"], "{case:?}");
}

#[tokio::test]
async fn what_a_running_turn_reports_is_kept_and_nothing_leaves() {
    for case in cases() {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let mut controller = running(directory.path(), &machine, case).await;
        let before = machine.commands();
        machine.say("s", "one", "the answer");
        shows(&controller, "the answer").await;
        let question = RuntimeEvent::PermissionRequest {
            request_id: "question".into(),
            tool_call: json!({"toolCallId": "tool", "title": "the tool"}),
            options: json!([{"optionId": "allow", "name": "Allow", "kind": "allow_once"}]),
        };
        machine.tell("s", question);
        shows(&controller, "the tool").await;
        machine.settled().await;
        assert_eq!(controller.hub().status("s"), Some(Status::Busy));
        assert_eq!(machine.commands(), before, "{case:?}");

        controller.disconnect();
        machine.say("s", "two", "said while apart");
        controller.reconnect(&machine).await;
        shows(&controller, "said while apart").await;
        machine.say("s", "three", "the last word");
        machine.finish("s");
        stopped(&controller, &machine, case).await;
        shows(&controller, "the last word").await;
        assert_eq!(machine.unread("s"), 0, "{case:?}");

        let on = switch(&controller, None).await;
        assert_eq!(on, case.off == Off::Disabled, "{case:?}");
        assert_eq!(machine.settled().await.len(), 1, "{case:?}");
        assert_eq!(queued(&controller), ["second"], "{case:?}");
        controller.end(End::Release).await;
    }
}

#[tokio::test]
async fn another_controller_goes_on_with_what_the_turn_reports() {
    for case in cases() {
        for how in [End::Release, End::Crash] {
            let directory = tempfile::tempdir().unwrap();
            let machine = Machine::default();
            let controller = running(directory.path(), &machine, case).await;
            machine.say("s", "one", "the answer");
            shows(&controller, "the answer").await;
            stored(&controller, "the answer").await;
            controller.end(how).await;
            machine.say("s", "two", "said without a Controller");
            let controller = HubController::start(directory.path(), &machine).await;
            admit(&controller).await;
            shows(&controller, "said without a Controller").await;
            shows(&controller, "the answer").await;
            machine.finish("s");
            stopped(&controller, &machine, case).await;
            controller.end(End::Release).await;
        }
    }
}

#[tokio::test]
async fn a_worker_that_is_gone_ends_the_turn_for_this_reason() {
    type Leaves = fn(&Machine);
    let ways: [Leaves; 3] = [
        |machine| machine.crash_worker("s"),
        |machine| machine.lose_worker("s"),
        |machine| machine.fail("s", "it broke"),
    ];
    for case in cases() {
        for leave in ways {
            let directory = tempfile::tempdir().unwrap();
            let machine = Machine::default();
            let mut controller = running(directory.path(), &machine, case).await;
            leave(&machine);
            stopped(&controller, &machine, case).await;
            controller.reconnect(&machine).await;
            stopped(&controller, &machine, case).await;
            controller.end(End::Release).await;
        }
    }
}

/// Only the turn that ran then: no turn after it, and no other worker.
#[tokio::test]
async fn nothing_of_another_turn_or_worker_comes_in() {
    for case in cases() {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let controller = running(directory.path(), &machine, case).await;
        machine.say("s", "one", "the answer");
        shows(&controller, "the answer").await;
        machine.finish("s");
        stopped(&controller, &machine, case).await;
        machine.tell(
            "s",
            RuntimeEvent::TurnStarted {
                turn_id: "foreign".into(),
                command_id: "foreign".into(),
            },
        );
        machine.say("s", "two", "of a later turn");
        machine.settled().await;
        assert!(!has(&controller, "of a later turn").await, "{case:?}");
        stopped(&controller, &machine, case).await;
        controller.end(End::Release).await;

        // Another worker, with the same turn or with one of its own.
        for same in [true, false] {
            let directory = tempfile::tempdir().unwrap();
            let machine = Machine::default();
            let controller = running(directory.path(), &machine, case).await;
            machine.say("s", "one", "the answer");
            shows(&controller, "the answer").await;
            let its = machine.turn("s").unwrap();
            machine.run_another("s", if same { &its } else { "foreign" });
            machine.say("s", "two", "of another worker");
            machine.finish("s");
            machine.settled().await;
            assert!(!has(&controller, "of another worker").await, "{case:?}");
            assert_eq!(controller.hub().status("s"), Some(Status::Busy));
            assert_eq!(queued(&controller), ["second"], "{case:?}");
            controller.end(End::Release).await;
        }
    }
}

#[tokio::test]
async fn a_person_stops_the_turn() {
    for case in cases() {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let controller = running(directory.path(), &machine, case).await;
        let supervisor = &controller.state().supervisor;
        supervisor.send("s", AgentCommand::Cancel).unwrap();
        machine.settled().await;
        let stop = |command: &String| command.starts_with("cancel ");
        let stops = machine.commands().into_iter().filter(stop);
        assert_eq!(stops.count(), 1, "{case:?}");
        machine.say("s", "one", "stopped here");
        machine.finish("s");
        stopped(&controller, &machine, case).await;
        shows(&controller, "stopped here").await;
        controller.end(End::Release).await;
    }
}

/// What the Machine was sent, without the stops of a turn.
fn asked(machine: &Machine) -> Vec<String> {
    let mut sent = machine.commands();
    sent.retain(|command| !command.starts_with("cancel"));
    sent
}

/// Everything by which a person can ask the worker for something.
async fn ask_for_all(controller: &HubController, prompt: &str) {
    let (state, person) = (controller.state(), &RequestCaller::Person);
    controller.submit("s", prompt, prompt).await;
    for id in ["b", prompt] {
        let (queue, _) = controller.hub().queue_and_drafts("s", |_| true).unwrap();
        if let Some(row) = queue.iter().find(|row| row.cmid.as_deref() == Some(id)) {
            let _ = force_push_queued(state, person, "s", &row.id, Some("now"), None);
        }
    }
    let (queue, _) = controller.hub().queue_and_drafts("s", |_| true).unwrap();
    if queue.iter().any(|row| row.cmid.as_deref() == Some(prompt)) {
        controller.steer("s", prompt).await;
    }
    let ask = json!({
        "type": "btw_ask", "session_id": "s", "request_id": prompt,
        "conversation_id": prompt, "question": "aside", "history": [],
    });
    let _ = side_question(state, person, serde_json::from_value(ask).unwrap());
    let answer = AgentCommand::Permission {
        request_id: "question".into(),
        option_id: Some("allow".into()),
    };
    let _ = state.supervisor.send("s", answer);
}

/// No prompt, steer, queue step, side question, answer or repeated send, while the turn
/// runs, after it, and over a new connection and a new Controller.
#[tokio::test]
async fn an_account_that_is_off_sends_nothing_that_is_asked_for() {
    for case in cases() {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let mut controller = running(directory.path(), &machine, case).await;
        let question = RuntimeEvent::PermissionRequest {
            request_id: "question".into(),
            tool_call: json!({"toolCallId": "tool", "title": "the tool"}),
            options: json!([{"optionId": "allow", "name": "Allow", "kind": "allow_once"}]),
        };
        machine.tell("s", question);
        shows(&controller, "the tool").await;
        let before = asked(&machine);
        ask_for_all(&controller, "third").await;
        machine.settled().await;
        assert_eq!(asked(&machine), before, "{case:?}: in the turn");
        // Longer than a turn has to stop for a message that is sent now.
        tokio::time::sleep(Duration::from_secs(12)).await;
        assert_eq!(controller.hub().status("s"), Some(Status::Busy), "{case:?}");
        machine.say("s", "one", "the answer");
        machine.finish("s");
        until(&controller, Status::Interrupted).await;
        shows(&controller, "the answer").await;
        ask_for_all(&controller, "fourth").await;
        machine.settled().await;
        assert_eq!(asked(&machine), before, "{case:?}: after the turn");

        let sent = |machine: &Machine| {
            let others = [machine.steered(), machine.asked_aside(), machine.launches()];
            (machine.delivered().len(), others)
        };
        controller.reconnect(&machine).await;
        machine.settled().await;
        assert_eq!(sent(&machine), (1, [0, 0, 1]), "{case:?}: a new connection");
        controller.end(End::Release).await;
        let controller = HubController::start(directory.path(), &machine).await;
        admit(&controller).await;
        ask_for_all(&controller, "fifth").await;
        machine.settled().await;
        assert_eq!(
            sent(&machine),
            (1, [0, 0, 1]),
            "{case:?}: another Controller"
        );
        let hub = controller.hub();
        hub.ensure_resident("s", "test").await.unwrap();
        let (queue, drafts) = hub.queue_and_drafts("s", |_| true).unwrap();
        for text in ["second", "third", "fourth", "fifth"] {
            let rows = queue.iter().chain(&drafts);
            let kept = rows.filter(|row| row.text == text).count();
            assert_eq!(kept, 1, "{case:?}: {text} in {queue:?} and {drafts:?}");
        }
        controller.end(End::Release).await;
    }
}
