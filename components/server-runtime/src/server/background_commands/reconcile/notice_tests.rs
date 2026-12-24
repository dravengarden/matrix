use super::*;
use crate::server::capability_exposure::test_support::Fixture;
use crate::server::peer_notices::tests::{attach_store_hub, fixture};
use crate::store::DispatchClaim;
use crate::store::background_commands::{AdmitBackgroundCommand, AdmitBackgroundCommandOutcome};

const PARENT: &str = "parent";
const STAMP: i64 = 5_000;

/// A paused session, so that a notice stays in its queue.
async fn parent() -> (Fixture, watch::Sender<bool>) {
    let mut fixture = fixture().await;
    fixture.add(PARENT, "claude-code", false).await;
    let (stop, _writer) = attach_store_hub(&mut fixture);
    let hub = &fixture.state.hub;
    hub.set_status(PARENT, crate::core::Status::Exited, None);
    hub.set_paused(PARENT, true);
    (fixture, stop)
}

/// A finished command with a notice that was not handed over.
async fn finished(state: &AppState, id: &str) -> String {
    let store = state.store.as_ref().unwrap();
    let admitted = store.admit_background_command(AdmitBackgroundCommand {
        command_id: id.into(),
        session_id: PARENT.into(),
        owner_user_id: "system".into(),
        provider_account_id: String::new(),
        target_machine_id: "hawk".into(),
        operation_id: format!("operation-{id}"),
        args_hash: "digest".into(),
        expected_clear_generation: Some(0),
        command_preview: "fixture".into(),
        cwd: "/workspace".into(),
        deadline_ms: 2_000,
        now_ms: 1_000,
    });
    let admitted = admitted.await.unwrap();
    assert!(matches!(
        admitted,
        AdmitBackgroundCommandOutcome::Admitted(_)
    ));
    let settled = store.settle_background_command(
        crate::store::background_commands::SettleBackgroundCommand {
            command_id: id.into(),
            state: BackgroundCommandState::Completed,
            cleanup_state: BackgroundCleanupState::Confirmed,
            exit_code: Some(0),
            reason: None,
            output_preview: None,
            output_total_bytes: 0,
            output_truncated: false,
            finished_at_ms: 1_100,
            now_ms: 1_100,
            enqueue_notice: true,
            notice_text: Some("finished".into()),
        },
    );
    settled.await.unwrap().unwrap();
    completion_id_for_bg_command(id)
}

async fn state_of(state: &AppState, cid: &str) -> (NoticeDeliveryState, Option<String>) {
    let store = state.store.as_ref().unwrap();
    let notice = store.background_command_notice(PARENT, cid).await;
    let notice = notice.unwrap().unwrap();
    (notice.state, notice.reason)
}

async fn claim(state: &AppState, cid: &str, command: &str) {
    let store = state.store.as_ref().unwrap();
    let claim = store.begin_call_notice_dispatch(PARENT, cid, command, STAMP);
    assert!(matches!(claim.await.unwrap(), DispatchClaim::Claimed(_)));
}

#[tokio::test]
async fn a_notice_that_this_controller_is_sending_is_left_alone() {
    let (fixture, _stop) = parent().await;
    let state = &fixture.state;
    let sending = finished(state, "sending").await;
    claim(state, &sending, "now").await;
    let hub = &state.hub;
    hub.record_notice_claim(PARENT, &sending, STAMP, "now".into());
    let lost = finished(state, "lost").await;
    claim(state, &lost, "earlier").await;

    recover_unsettled_notices(state).await;
    let untouched = (NoticeDeliveryState::Enqueued, None);
    assert_eq!(state_of(state, &sending).await, untouched);
    let unconfirmed = Some("dispatch_unconfirmed".to_owned());
    let settled = (NoticeDeliveryState::Unknown, unconfirmed);
    assert_eq!(state_of(state, &lost).await, settled);
}

#[tokio::test]
async fn a_notice_of_an_unreadable_session_is_queued_once_when_it_can_be_read() {
    let (fixture, _stop) = parent().await;
    let state = &fixture.state;
    let store = state.store.as_ref().unwrap();
    let id = finished(state, "command").await;
    let queued = || {
        let pending = state.hub.queue_and_drafts(PARENT, |_| true);
        pending.unwrap().0.len()
    };

    store.hide_transcript(PARENT, true).await.unwrap();
    let mut waiting = recover_unsettled_notices(state).await;
    for _ in 0..2 {
        assert_eq!(waiting, [(PARENT.to_owned(), id.clone())]);
        assert_eq!(queued(), 0);
        waiting = retry_notices(state, waiting).await;
    }
    let untouched = (NoticeDeliveryState::Enqueued, None);
    assert_eq!(state_of(state, &id).await, untouched);

    store.hide_transcript(PARENT, false).await.unwrap();
    assert!(retry_notices(state, waiting).await.is_empty());
    assert_eq!(queued(), 1);
    assert!(recover_unsettled_notices(state).await.is_empty());
    assert_eq!(queued(), 1);
}
