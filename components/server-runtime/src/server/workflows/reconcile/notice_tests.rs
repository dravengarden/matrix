use super::*;
use crate::core::{DispatchReq, Status};
use crate::server::capability_exposure::test_support::Fixture;
use crate::server::managed_calls::{
    DispatchGate, after_notice_dispatch_error, before_notice_dispatch,
};
use crate::server::peer_notices::tests::{attach_store_hub, fixture};
use tokio::sync::mpsc::Receiver;

const PARENT: &str = "parent";
const NOTICE: &str = "workflow-notice:wf";
/// Long after every wait for an answer.
const LATER: i64 = 3_600_000;

struct Parent {
    fixture: Fixture,
    sent: Receiver<DispatchReq>,
    _stop: watch::Sender<bool>,
}

impl Parent {
    /// An idle session with the unsent notice of a finished workflow.
    async fn with_notice() -> Self {
        let fixture = fixture().await;
        fixture.add(PARENT, "claude-code", false).await;
        let store = fixture.state.store.as_ref().unwrap();
        store
            .execute_for_test(&format!(
                "PRAGMA foreign_keys=OFF; \
                 INSERT INTO workflow_notices (completion_id, workflow_id, parent_session_id, \
                     state, notice_text, created_at_ms, updated_at_ms) \
                 VALUES ('{NOTICE}', 'wf', '{PARENT}', 'enqueued', 'finished', 1, 1); \
                 PRAGMA foreign_keys=ON"
            ))
            .await
            .unwrap();
        Self::start(fixture)
    }

    fn start(mut fixture: Fixture) -> Self {
        let (stop, _writer) = attach_store_hub(&mut fixture);
        let hub = &fixture.state.hub;
        let (tx, sent) = mpsc::channel(8);
        hub.set_dispatch_tx(tx);
        hub.set_status(PARENT, Status::Running, None);
        Self {
            fixture,
            sent,
            _stop: stop,
        }
    }

    /// A new Controller on the same Store.
    fn restart(self) -> Self {
        Self::start(self.fixture)
    }

    fn state(&self) -> &Arc<AppState> {
        &self.fixture.state
    }

    async fn pass(&self, after: i64) {
        let store = self.state().store.as_ref().unwrap();
        reconcile_notices_and_agents(self.state(), store, now_ms() + after).await;
    }

    /// Passes to come. Counts the submissions.
    async fn passes(&mut self) -> usize {
        let mut submissions = 0;
        for n in 1..=4 {
            self.pass(LATER * n).await;
            while let Ok(request) = self.sent.try_recv() {
                assert_eq!(request.cmid.as_deref(), Some(NOTICE));
                self.hand_over().await;
                submissions += 1;
            }
        }
        submissions
    }

    /// Hands the notice to a worker that never shows it, and ends idle.
    async fn hand_over(&self) {
        let gate = before_notice_dispatch(self.state(), PARENT, Some(NOTICE)).await;
        assert!(matches!(gate, DispatchGate::Proceed(Some(_))), "{gate:?}");
        self.state().hub.complete_turn(PARENT);
        self.state().hub.set_status(PARENT, Status::Running, None);
    }

    async fn first_submission(&mut self) -> DispatchReq {
        self.pass(0).await;
        let request = self.sent.try_recv().expect("the notice is submitted");
        assert_eq!(request.cmid.as_deref(), Some(NOTICE));
        request
    }

    async fn notice(&self) -> (NoticeDeliveryState, Option<String>) {
        let store = self.state().store.as_ref().unwrap();
        let notice = store.workflow_notice(PARENT, NOTICE).await;
        let notice = notice.unwrap().unwrap();
        (notice.state, notice.reason)
    }
}

fn unconfirmed() -> (NoticeDeliveryState, Option<String>) {
    let reason = Some("dispatch_unconfirmed".to_owned());
    (NoticeDeliveryState::Unknown, reason)
}

#[tokio::test]
async fn an_unanswered_notice_is_submitted_once_and_ends_unknown() {
    let mut parent = Parent::with_notice().await;
    parent.first_submission().await;
    parent.hand_over().await;
    assert_eq!(parent.passes().await, 0);
    assert_eq!(parent.notice().await, unconfirmed());
}

#[tokio::test]
async fn an_unanswered_notice_is_not_submitted_again_after_a_restart() {
    let mut parent = Parent::with_notice().await;
    parent.first_submission().await;
    parent.hand_over().await;
    let mut parent = parent.restart();
    assert_eq!(parent.passes().await, 0);
    assert_eq!(parent.notice().await, unconfirmed());
    let mut parent = parent.restart();
    assert_eq!(parent.passes().await, 0);
    assert_eq!(parent.notice().await, unconfirmed());
}

#[tokio::test]
async fn a_notice_still_waits_for_its_answer_while_the_session_works() {
    let mut parent = Parent::with_notice().await;
    parent.first_submission().await;
    parent.hand_over().await;
    let waiting = (NoticeDeliveryState::Enqueued, None);
    parent.pass(0).await;
    assert_eq!(parent.notice().await, waiting);
    parent.state().hub.set_status(PARENT, Status::Busy, None);
    assert_eq!(parent.passes().await, 0);
    assert_eq!(parent.notice().await, waiting);
}

/// The hand-over failed before anything left this Controller.
#[tokio::test]
async fn a_refused_notice_goes_back_and_is_submitted_again() {
    let mut parent = Parent::with_notice().await;
    let request = parent.first_submission().await;
    let gate = before_notice_dispatch(parent.state(), PARENT, Some(NOTICE)).await;
    let DispatchGate::Proceed(Some(token)) = gate else {
        panic!("{gate:?}");
    };
    after_notice_dispatch_error(parent.state(), PARENT, Some(NOTICE), Some(&token)).await;
    parent.state().hub.requeue_dispatch(
        PARENT,
        request.text,
        request.content,
        request.cmid,
        request.origin,
        request.initiator,
        request.explicit,
    );
    parent
        .state()
        .hub
        .set_status(PARENT, Status::Running, None);
    assert_eq!(
        parent.notice().await,
        (NoticeDeliveryState::Enqueued, None),
        "a refusal is not an unknown delivery"
    );
    assert_eq!(parent.passes().await, 1, "sent once more, and not again");
    assert_eq!(parent.notice().await, unconfirmed());
}
