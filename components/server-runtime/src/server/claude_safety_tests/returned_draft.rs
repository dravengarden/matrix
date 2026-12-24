//! A scheduled draft that came due and went back to the drafts, sent by a
//! program to a session that fails. It is the one automatic start or it waits.
use std::time::Duration;

use super::Controller;
use super::hub::HubController;
use super::machine::Machine;
use crate::agent_model::Status;
use crate::core::{Delivery, Hub};
use crate::prompt_origin::RequestCaller;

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

/// It comes due while a turn runs, and the owner takes it out of the queue.
async fn returned(hub: &Hub, text: &str) {
    let now = chrono::Utc::now().timestamp_millis();
    let person = &RequestCaller::Person;
    let (id, content) = (Some(text.to_owned()), Vec::new());
    let back = Delivery::Back;
    hub.schedule_draft("claude", None, id, text.into(), content, now, back, person);
    let queued = row(hub, "queue", text).await;
    hub.queued_to_draft("claude", &queued, person);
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
