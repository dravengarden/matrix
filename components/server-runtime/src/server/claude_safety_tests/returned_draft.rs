//! A scheduled draft that came due, sent by a program to a session that fails:
//! from the drafts it went back to, from the queue, or as a retry. It is the one
//! automatic start or it waits.
use std::time::Duration;

use super::Controller;
use super::hub::HubController;
use super::machine::Machine;
use crate::agent_model::Status;
use crate::core::{Delivery, Hub};
use crate::prompt_origin::RequestCaller;
use crate::server::client_commands::{request_send_queued, retry_turn_command};

/// Longer than the time between two starts of one account.
const LONGER_THAN_A_TURN: Duration = Duration::from_secs(25);

/// The ID of the row with this text, once the owner sees it there.
async fn row(hub: &Hub, list: &str, text: &str) -> String {
    let shown = async {
        loop {
            let (queue, drafts) = hub.queue_and_drafts("claude", |_| true).unwrap();
            let rows = if list == "queue" { queue } else { drafts };
            if let Some(row) = rows.into_iter().find(|row| row.text == text) {
                return row.id;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let shown = tokio::time::timeout(Duration::from_secs(30), shown).await;
    shown.unwrap_or_else(|_| panic!("{text} is not in the {list}"))
}

/// It comes due while a turn runs.
async fn due(hub: &Hub, text: &str) -> String {
    let now = chrono::Utc::now().timestamp_millis();
    let person = &RequestCaller::Person;
    let (id, content) = (Some(text.to_owned()), Vec::new());
    let back = Delivery::Back;
    hub.schedule_draft("claude", None, id, text.into(), content, now, back, person);
    row(hub, "queue", text).await
}

/// The owner takes it out of the queue.
async fn returned(hub: &Hub, text: &str) {
    let queued = due(hub, text).await;
    hub.queued_to_draft("claude", &queued, &RequestCaller::Person);
    row(hub, "drafts", text).await;
}

async fn fails(controller: &HubController, machine: &Machine) {
    machine.fail("claude", "Internal error: no luck");
    let hub = &controller.hub();
    let failed = async {
        while hub.status("claude") != Some(Status::Crashed) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let limit = Duration::from_secs(30);
    tokio::time::timeout(limit, failed).await.unwrap();
}

#[tokio::test]
async fn a_program_does_not_restart_a_failing_session_again_and_again() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = HubController::start(directory.path(), &machine).await;
    controller.add_session("claude").await;
    controller.submit("claude", "hello", "hello").await;
    assert!(machine.wait_for(1).await, "{}", controller.explain().await);
    let hub = &controller.hub();
    for text in ["first", "second"] {
        returned(hub, text).await;
    }
    fails(&controller, &machine).await;

    let program = &RequestCaller::Automation;
    let first = row(hub, "drafts", "first").await;
    hub.activate_draft("claude", &first, None, program);
    assert!(machine.wait_for(2).await, "{}", controller.explain().await);
    fails(&controller, &machine).await;

    let launches = machine.launches();
    let second = row(hub, "drafts", "second").await;
    for id in [None, Some("new".to_owned())] {
        hub.activate_draft("claude", &second, id, program);
    }
    hub.activate_all_drafts("claude", program);
    tokio::time::sleep(LONGER_THAN_A_TURN).await;
    assert_eq!(
        (machine.launches(), machine.settled().await.len()),
        (launches, 2)
    );
    // The owner sees it as a draft and sends it.
    assert_eq!(controller.seen("claude", "second").1, 1);
    hub.activate_draft("claude", &second, None, &RequestCaller::Person);
    assert!(machine.wait_for(3).await, "{}", controller.explain().await);
    let sent = machine.settled().await;
    let texts: Vec<_> = sent.iter().map(|sent| sent.text.as_str()).collect();
    assert_eq!(texts, ["hello", "first", "second"]);
    assert_eq!(machine.overlapping(), 0);
}

#[tokio::test]
async fn a_program_does_not_restart_a_failing_session_from_its_queue() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = HubController::start(directory.path(), &machine).await;
    controller.add_session("claude").await;
    controller.submit("claude", "hello", "hello").await;
    assert!(machine.wait_for(1).await, "{}", controller.explain().await);
    let hub = &controller.hub();
    let first = due(hub, "first").await;
    due(hub, "second").await;
    // Only what is asked for leaves a paused queue.
    hub.set_paused("claude", true);
    fails(&controller, &machine).await;

    let program = &RequestCaller::Automation;
    let now = |id: &str, caller: &RequestCaller, command: &str| {
        let state = controller.state();
        request_send_queued(state, caller, "claude", id, Some(command), None)
    };
    now(&first, program, "one");
    assert!(machine.wait_for(2).await, "{}", controller.explain().await);
    fails(&controller, &machine).await;

    let launches = machine.launches();
    let second = row(hub, "queue", "second").await;
    for command in ["two", "three", "four"] {
        assert!(now(&second, program, command), "nothing more is to be done");
        hub.drain_now("claude", program);
    }
    tokio::time::sleep(LONGER_THAN_A_TURN).await;
    assert_eq!(
        (machine.launches(), machine.settled().await.len()),
        (launches, 2)
    );
    // The owner sees it in the queue and sends it.
    assert_eq!(row(hub, "queue", "second").await, second);
    now(&second, &RequestCaller::Person, "five");
    assert!(machine.wait_for(3).await, "{}", controller.explain().await);
    let sent = machine.settled().await;
    let texts: Vec<_> = sent.iter().map(|sent| sent.text.as_str()).collect();
    assert_eq!(texts, ["hello", "first", "second"]);
    assert_eq!(machine.overlapping(), 0);
}

/// The agent repeats the last prompt that it got, as every agent does.
async fn shows(controller: &HubController, machine: &Machine) {
    let last = machine.delivered().pop().unwrap();
    machine.echo("claude", &last.id, &last.text);
    let shown = async {
        while controller.hub().last_user_prompt_cmid("claude") != Some(last.id.clone()) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let limit = Duration::from_secs(30);
    tokio::time::timeout(limit, shown).await.unwrap();
}

#[tokio::test]
async fn a_program_does_not_retry_a_failing_automatic_prompt_again_and_again() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = HubController::start(directory.path(), &machine).await;
    controller.add_session("claude").await;
    controller.submit("claude", "hello", "hello").await;
    assert!(machine.wait_for(1).await, "{}", controller.explain().await);
    let hub = &controller.hub();
    fails(&controller, &machine).await;

    let retry = |caller: &RequestCaller| {
        let retried = retry_turn_command(controller.state(), caller, "claude", None);
        assert_eq!(retried, Ok(()));
    };
    // The agent did not show the prompt, so nothing is there to retry.
    let launches = machine.launches();
    for _ in 0..3 {
        retry(&RequestCaller::Automation);
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert_eq!(machine.launches(), launches, "no worker without a prompt");

    controller.submit("claude", "again", "again").await;
    assert!(machine.wait_for(2).await, "{}", controller.explain().await);
    due(hub, "timer").await;
    machine.finish("claude");
    assert!(machine.wait_for(3).await, "{}", controller.explain().await);
    shows(&controller, &machine).await;
    fails(&controller, &machine).await;

    // It asks again and again.
    let asks_until = async |caller: &RequestCaller, count: usize| {
        for _ in 0..600 {
            retry(caller);
            tokio::time::sleep(Duration::from_millis(100)).await;
            if machine.delivered().len() >= count {
                return;
            }
        }
        panic!("{}", controller.explain().await);
    };
    asks_until(&RequestCaller::Automation, 4).await;
    shows(&controller, &machine).await;
    fails(&controller, &machine).await;

    let launches = machine.launches();
    for _ in 0..3 {
        retry(&RequestCaller::Automation);
        tokio::time::sleep(LONGER_THAN_A_TURN / 3).await;
    }
    assert_eq!(
        (machine.launches(), machine.settled().await.len()),
        (launches, 4)
    );
    asks_until(&RequestCaller::Person, 5).await;
    let sent = machine.settled().await;
    let texts: Vec<_> = sent.iter().map(|sent| sent.text.as_str()).collect();
    assert_eq!(texts, ["hello", "again", "timer", "timer", "timer"]);
    assert_eq!(machine.overlapping(), 0);
}
