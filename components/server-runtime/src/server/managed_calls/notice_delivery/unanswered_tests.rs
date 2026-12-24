use super::super::recovery_tests::{dispatched, own};
use super::super::tests::{TestController, insert_parent, setup_store};
use super::super::{DispatchGate, before_notice_dispatch_in};
use super::*;
use crate::agent_model::{Event, Status};
use crate::server::peer_notices::tests::fixture;
use serde_json::json;

const PARENT: &str = "parent";
/// Long after every wait for an answer.
const LATER: i64 = 3_600_000;
const PEER_ROW: &str = "session-notice:first";
/// The peer notice was bound to a fresh delivery ID.
const NOTICES: [(&str, &str); 4] = [
    ("call-notice:call", "managed_call"),
    ("session-notice:fresh", "session_notice"),
    ("approval-notice:approval:declined", "approval_notice"),
    ("subagent-notice:sub:1", "subagent"),
];

async fn insert_notices(store: &Store) {
    let [call, peer, approval, subagent] = NOTICES.map(|(cmid, _)| cmid);
    store
        .execute_for_test(&format!(
            "PRAGMA foreign_keys=OFF; \
             INSERT INTO managed_call_notices (completion_id, call_id, parent_session_id, state, \
                 created_at_ms, updated_at_ms) \
             VALUES ('{call}', 'call', '{PARENT}', 'enqueued', 1, 1); \
             INSERT INTO peer_notices (completion_id, parent_session_id, notice_kind, state, \
                 notice_text, delivery_cmid, created_at_ms, updated_at_ms) \
             VALUES ('{PEER_ROW}', '{PARENT}', 'single', 'enqueued', '', '{peer}', 1, 1); \
             INSERT INTO approval_notices (completion_id, approval_id, parent_session_id, outcome, \
                 state, notice_text, created_at_ms, updated_at_ms) \
             VALUES ('{approval}', 'approval', '{PARENT}', 'declined', 'enqueued', '', 1, 1); \
             INSERT INTO subagent_notices (completion_id, subagent_id, turn_seq, \
                 parent_session_id, clear_generation, state, notice_text, created_at_ms, \
                 updated_at_ms) \
             VALUES ('{subagent}', 'sub', 1, '{PARENT}', 0, 'enqueued', '', 1, 1); \
             PRAGMA foreign_keys=ON"
        ))
        .await
        .unwrap();
}

/// Hands every notice to a worker. None of them shows up.
async fn hand_over(hub: &Hub, store: &Store) {
    for (cmid, source) in NOTICES {
        dispatched(store, PARENT, cmid, own(source)).await;
        let gate = before_notice_dispatch_in(hub, Some(store), PARENT, Some(cmid)).await;
        assert!(
            matches!(gate, DispatchGate::Proceed(Some(_))),
            "{cmid}: {gate:?}"
        );
    }
}

async fn stored(store: &Store) -> Vec<(NoticeDeliveryState, Option<String>)> {
    let mut all = Vec::new();
    for (cmid, _) in NOTICES {
        let row = store.call_notice_by_parent_completion_id(PARENT, cmid);
        let row = row.await.unwrap().unwrap();
        all.push((row.state, row.reason));
    }
    all
}

fn each(
    state: NoticeDeliveryState,
    reason: Option<&str>,
) -> Vec<(NoticeDeliveryState, Option<String>)> {
    vec![(state, reason.map(str::to_owned)); NOTICES.len()]
}

fn waiting() -> Vec<(NoticeDeliveryState, Option<String>)> {
    each(NoticeDeliveryState::Enqueued, None)
}

fn unconfirmed() -> Vec<(NoticeDeliveryState, Option<String>)> {
    each(NoticeDeliveryState::Unknown, Some("dispatch_unconfirmed"))
}

/// A running Controller with an idle session.
async fn running(tag: &str) -> (Store, std::path::PathBuf, TestController) {
    let (store, root) = setup_store(tag).await;
    insert_parent(&store, PARENT, "exited").await;
    insert_notices(&store).await;
    let running = TestController::start(&store).await;
    running.hub.set_status(PARENT, Status::Running, None);
    (store, root, running)
}

#[tokio::test]
async fn unanswered_notices_end_unknown_and_a_late_echo_corrects_them() {
    let (store, root, mut running) = running("unanswered-late").await;
    hand_over(&running.hub, &store).await;
    let hub = &running.hub;
    settle_unanswered(hub, &store, now_ms(), |_| false).await;
    assert_eq!(stored(&store).await, waiting(), "the answer may still come");
    for n in 1..=3 {
        settle_unanswered(hub, &store, now_ms() + n * LATER, |_| false).await;
        assert_eq!(stored(&store).await, unconfirmed());
    }
    for (cmid, _) in NOTICES {
        assert!(!hub.has_queued_cmid(PARENT, cmid));
        let echo = json!({"sessionUpdate": "user_message_chunk",
            "content": {"type": "text", "text": "[Matrix]"}});
        hub.push_tagged(PARENT, Event::Update { update: echo }, Some(cmid.into()));
        let end = Event::TurnEnd {
            stop_reason: "end_turn".into(),
            usage: None,
        };
        hub.push(PARENT, end);
    }
    assert!(running.dispatch_rx.try_recv().is_err(), "nothing is sent");
    running.stop().await;
    let consumed = each(NoticeDeliveryState::Consumed, Some("turn_completed"));
    assert_eq!(stored(&store).await, consumed);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn a_notice_waits_while_its_session_or_worker_may_still_answer() {
    let (store, root, mut running) = running("unanswered-waits").await;
    hand_over(&running.hub, &store).await;
    let hub = &running.hub;
    let later = now_ms() + LATER;
    settle_unanswered(hub, &store, later, |_| true).await;
    assert_eq!(stored(&store).await, waiting());
    hub.set_status(PARENT, Status::Busy, None);
    settle_unanswered(hub, &store, later, |_| false).await;
    assert_eq!(stored(&store).await, waiting());
    hub.set_status(PARENT, Status::Running, None);
    settle_unanswered(hub, &store, later, |_| false).await;
    assert_eq!(stored(&store).await, unconfirmed());
    assert!(running.dispatch_rx.try_recv().is_err(), "nothing is sent");
    running.stop().await;
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn a_notice_that_was_never_handed_over_is_left_alone() {
    let (store, root, mut running) = running("unanswered-unsent").await;
    settle_unanswered(&running.hub, &store, now_ms() + LATER, |_| false).await;
    assert_eq!(stored(&store).await, waiting());
    assert!(running.dispatch_rx.try_recv().is_err(), "nothing is sent");
    running.stop().await;
    let _ = std::fs::remove_dir_all(&root);
}

/// The Machine is away: its worker may have the notice.
#[tokio::test]
async fn a_worker_on_an_absent_machine_may_still_have_a_notice() {
    let fixture = fixture().await;
    fixture.add(PARENT, "codex", false).await;
    let hub = &fixture.state.hub;
    hub.set_status(PARENT, Status::Running, None);
    assert!(worker_may_have_prompt(&fixture.state, PARENT, false));
    assert!(!worker_may_have_prompt(&fixture.state, PARENT, true));
    assert!(worker_may_have_prompt(&fixture.state, "nobody", true));
}
