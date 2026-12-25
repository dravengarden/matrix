//! The Machine refuses a start because it still has the session's earlier
//! worker, on another Provider release. The prompt waits for a person, who sees
//! why, and nothing asks the Machine again by itself.
use std::time::Duration;

use super::hub::HubController;
use super::machine::Machine;
use super::{Controller, End};
use crate::agent_model::Status;
use crate::core::wait_reason::OTHER_RELEASE;
use crate::model::ResourceWaitAction;

const SESSION: &str = "claude-1";
/// Several rounds of maintenance, and longer than the time between two starts.
const LONGER_THAN_A_TURN: Duration = Duration::from_secs(25);

/// What every client is told, also one that has just loaded the page.
fn waits(controller: &HubController) -> (Option<String>, Option<ResourceWaitAction>) {
    let mut sessions = controller.hub().session_list().into_iter();
    let meta = sessions.find(|meta| meta.id == SESSION).unwrap();
    assert_eq!(meta.resource_wait_kind, None, "no kind is true");
    (meta.resource_wait, meta.resource_wait_action)
}

#[tokio::test]
async fn a_refused_start_says_why_and_starts_only_when_a_person_reloads() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let before = HubController::start(directory.path(), &machine).await;
    before.add_session(SESSION).await;
    before.submit(SESSION, "first", "first").await;
    assert!(machine.wait_for(1).await, "{}", before.explain().await);
    machine.finish(SESSION);
    machine.settled().await;
    before.end(End::Release).await;
    machine.started_on(SESSION, "0.0.1");

    let controller = HubController::start(directory.path(), &machine).await;
    controller.start_without_gap();
    let hub = controller.hub();
    assert_eq!(hub.status(SESSION), Some(Status::Exited));
    assert_eq!(waits(&controller), (None, None));
    controller.submit(SESSION, "second", "second").await;
    let shown = (Some(OTHER_RELEASE.into()), Some(ResourceWaitAction::Reload));
    let refused = tokio::time::timeout(Duration::from_secs(30), async {
        while waits(&controller) != shown {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    assert!(refused.await.is_ok(), "{}", controller.explain().await);
    tokio::time::sleep(LONGER_THAN_A_TURN).await;
    assert_eq!(waits(&controller), shown);
    assert_eq!(controller.seen(SESSION, "second"), (1, 0, 0));
    assert_eq!((machine.refused_for_release(), machine.launches()), (1, 1));
    controller.end(End::Crash).await;

    let controller = HubController::start(directory.path(), &machine).await;
    controller.start_without_gap();
    tokio::time::sleep(LONGER_THAN_A_TURN).await;
    assert_eq!(waits(&controller), shown, "after a restart");
    assert_eq!(controller.seen(SESSION, "second"), (1, 0, 0));
    assert_eq!((machine.refused_for_release(), machine.launches()), (1, 1));
    assert_eq!(machine.delivered().len(), 1);

    let supervisor = &controller.state().supervisor;
    supervisor.recycle_session(SESSION).unwrap();
    assert!(machine.wait_for(2).await, "{}", controller.explain().await);
    let sent: Vec<_> = machine
        .settled()
        .await
        .into_iter()
        .map(|it| it.id)
        .collect();
    assert_eq!(sent, ["first", "second"]);
    assert_eq!((machine.refused_for_release(), machine.launches()), (1, 2));
    assert_eq!(waits(&controller), (None, None));
}
