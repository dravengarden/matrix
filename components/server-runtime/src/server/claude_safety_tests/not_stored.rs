//! The store took no record of a prompt, so the dispatcher gave it back: nobody but a
//! person sends it again, and the session says why it waits, also after a restart.
use std::time::Duration;

use super::hub::HubController;
use super::machine::Machine;
use super::{Controller, End};
use crate::core::wait_reason::NOT_STORED;
use crate::prompt_origin::RequestCaller;

/// Several rounds of maintenance.
const ROUNDS: Duration = Duration::from_secs(5);

/// The store refuses every record of a dispatch, or takes them again.
pub(super) async fn refuse_records(store: &crate::store::Store, refuse: bool) {
    let sql = if refuse {
        "CREATE TRIGGER no_records BEFORE INSERT ON prompt_dispatches \
         BEGIN SELECT RAISE(ABORT, 'no space'); END"
    } else {
        "DROP TRIGGER no_records"
    };
    store.execute_for_test(sql).await.unwrap();
}

fn reason(controller: &HubController) -> Option<String> {
    let info = controller.hub().session_info("s").unwrap();
    info.meta.resource_wait
}

async fn until_shown(controller: &HubController) {
    for _ in 0..500 {
        if reason(controller).as_deref() == Some(NOT_STORED) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{}", controller.explain().await);
}

#[tokio::test]
async fn a_prompt_that_was_not_recorded_says_so_and_waits_for_a_person() {
    let directory = tempfile::tempdir().unwrap();
    let directory = directory.path();
    let machine = Machine::default();
    let controller = HubController::start(directory, &machine).await;
    controller.add_session("s").await;
    refuse_records(&controller.store(), true).await;
    controller.submit("s", "typed", "typed").await;
    until_shown(&controller).await;
    refuse_records(&controller.store(), false).await;
    tokio::time::sleep(ROUNDS).await;
    assert_eq!(reason(&controller).as_deref(), Some(NOT_STORED));
    assert_eq!(controller.seen("s", "typed").0, 1);

    controller.end(End::Crash).await;
    let controller = HubController::start(directory, &machine).await;
    until_shown(&controller).await;
    tokio::time::sleep(ROUNDS).await;
    assert_eq!(reason(&controller).as_deref(), Some(NOT_STORED));
    assert!(machine.settled().await.is_empty(), "nobody sent it");
    assert!(machine.asked_to_start().is_empty());

    controller.hub().drain_now("s", &RequestCaller::Person);
    assert!(machine.wait_for(1).await, "{}", controller.explain().await);
    tokio::time::sleep(ROUNDS).await;
    assert_eq!(machine.settled().await.len(), 1);
    assert_eq!(reason(&controller), None);
}

/// With the prompt goes its reason.
#[tokio::test]
async fn the_reason_goes_with_the_prompt() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = HubController::start(directory.path(), &machine).await;
    controller.add_session("s").await;
    refuse_records(&controller.store(), true).await;
    controller.submit("s", "typed", "typed").await;
    until_shown(&controller).await;
    // The reason comes first: the queue shows only rows that are stored.
    let row = async {
        loop {
            let (queue, _) = controller.hub().queue_and_drafts("s", |_| true).unwrap();
            if let Some(row) = queue.into_iter().next() {
                return row;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let row = tokio::time::timeout(Duration::from_secs(60), row).await;
    let row = row.expect("the prompt is not in the queue");
    assert!(controller.hub().remove_queued("s", &row.id));
    tokio::time::sleep(ROUNDS).await;
    assert_eq!(reason(&controller), None);
}
