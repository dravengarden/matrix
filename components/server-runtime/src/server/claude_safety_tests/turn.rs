//! What a person sees and gets while a session waits for its turn to start
//! (`claude_pace`): the prompt stays in the queue, the wait has the typed kind
//! of a normal wait, and both end by themselves.
use std::time::Duration;

use super::hub::HubController;
use super::machine::Machine;
use super::{Controller, End};
use crate::agent_model::Status;
use crate::core::Hub;
use crate::model::ResourceWaitKind;

const WAITING: [&str; 3] = ["claude-exited", "claude-interrupted", "claude-crashed"];

/// Load the sessions and leave them as a restart can: at rest, cut off in a
/// turn, crashed. A session that is not loaded would ignore the status.
async fn cut_off(hub: &Hub) {
    for (session, status) in
        WAITING
            .into_iter()
            .zip([Status::Exited, Status::Interrupted, Status::Crashed])
    {
        hub.ensure_resident(session, "session_prompt")
            .await
            .unwrap();
        hub.set_status(session, status, None);
        assert_eq!(hub.session_info(session).unwrap().meta.status, status);
    }
}

#[tokio::test]
async fn a_prompt_sent_after_a_restart_waits_visibly_and_goes_out_by_itself() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let before = HubController::start(directory.path(), &machine).await;
    for session in WAITING {
        before.add_session(session).await;
    }
    before.end(End::Release).await;

    let controller = HubController::start(directory.path(), &machine).await;
    let hub = controller.hub();
    cut_off(&hub).await;
    for session in WAITING {
        controller.submit(session, session, "go on").await;
    }
    let kind = |session: &str| {
        let meta = hub.session_info(session).unwrap().meta;
        meta.resource_wait.map(|_| meta.resource_wait_kind)
    };
    // Longer than one round of maintenance, shorter than the first turn.
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(machine.delivered().is_empty());
    for session in WAITING {
        assert_eq!(kind(session), Some(Some(ResourceWaitKind::StartTurn)));
        assert_eq!(controller.seen(session, "go on").0, 1, "{session} is kept");
    }
    for sent in 1..=WAITING.len() {
        assert!(
            machine.wait_for(sent).await,
            "{sent}: {}",
            controller.explain().await
        );
        assert_eq!(machine.settled().await.len(), sent, "one burst");
    }
    let mut sent: Vec<_> = machine.delivered().into_iter().map(|it| it.id).collect();
    sent.sort();
    assert_eq!(
        sent,
        ["claude-crashed", "claude-exited", "claude-interrupted"]
    );
    for session in WAITING {
        assert_eq!(kind(session), None, "{session} still says that it waits");
    }
}
