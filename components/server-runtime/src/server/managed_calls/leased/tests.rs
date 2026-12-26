//! Calls of a session actor over the real Store and a real ledger. A crash is a step
//! that never ends: the next process knows nothing of it and finds only what is stored.
use std::{sync::Arc, time::Duration};

use serde_json::json;

use super::*;
use crate::{
    core::SessionMark,
    managed_calls::lifecycle::State,
    matrix_session_rules::work::{Answer, Command},
    server::{
        client_commands::actor::tests::{ACTOR, Desk, HUB},
        managed_calls::{moved_session, runner::outcome::notify_parent},
        session_actor::commands::Fault,
    },
    store::session_fence::HAS_MOVED,
};

pub(in crate::server) const CHILD: &str = "child-of-the-call";

/// The parent wants to hear of the end.
pub(in crate::server) fn request(id: &str, child: Option<&str>) -> Request {
    let conversation = child.map_or_else(
        || json!({"mode": "fresh"}),
        |child| json!({"mode": "continue", "child_session_id": child}),
    );
    let request = json!({
        "schema": 1, "request_id": id, "purpose": "analysis", "instruction": "check",
        "context": {"scope": "current-worktree"}, "access": "read-only",
        "conversation": conversation, "labels": {"notify": "parent"},
    });
    Request::parse(request.to_string().as_bytes()).unwrap()
}

pub(in crate::server) fn record(
    call: &str,
    parent: &str,
    child: &str,
    request: &Request,
) -> Record {
    let record = json!({
        "schema": 1, "call_id": call, "request_id": request.request_id,
        "request_digest": request.digest(), "provider": "codex", "purpose": "analysis",
        "access": "read-only", "labels": request.labels,
        "placement": {"service_id": "s", "parent_session_id": parent, "parent_revision": "r",
            "machine_id": "host-a", "workspace_id": "w", "cwd": "/w"},
        "child_session_id": child, "state": "queued", "revision": 1,
        "created_at_ms": now_ms(), "updated_at_ms": now_ms(),
    });
    serde_json::from_value(record).unwrap()
}

pub(in crate::server) async fn until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    let wait = async {
        while !done().await {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let limit = Duration::from_secs(20);
    tokio::time::timeout(limit, wait).await.expect(what);
}

/// The next state of a call, as its runner stores it. `false`: somebody was faster.
async fn step(state: &Arc<AppState>, call: &Record, to: State) -> bool {
    let mut next = call.clone();
    (next.state, next.revision) = (to, call.revision + 1);
    next.updated_at_ms = now_ms().max(call.updated_at_ms);
    if to.terminal() {
        next.finished_at_ms = Some(next.updated_at_ms);
    }
    let store = state.store.as_ref().unwrap();
    let stored = store.advance_managed_call(call, &next).await.unwrap();
    if stored && to.terminal() {
        notify_parent(state, &next).await;
    }
    stored
}

/// A call that the runner has started, in a session of the Hub or of an actor.
pub(in crate::server) async fn run_in(state: &Arc<AppState>, parent: &str, call: &str) {
    let request = request(call, None);
    let new = record(call, parent, &format!("child-{call}"), &request);
    let store = state.store.as_ref().unwrap();
    if admit(state, &new, &request, None).await.unwrap().is_none() {
        store.admit_managed_call(&new, &request).await.unwrap();
    }
    starts_in(state, parent, call).await;
}

pub(in crate::server) async fn starts_in(state: &Arc<AppState>, parent: &str, call: &str) {
    let store = state.store.as_ref().unwrap();
    let queued = store.managed_call(parent, call).await.unwrap().unwrap();
    assert!(may_start(state, store, &queued).await.unwrap());
    assert!(step(state, &queued, State::Starting).await);
}

pub(in crate::server) async fn ends_in(state: &Arc<AppState>, parent: &str, call: &str) {
    let store = state.store.as_ref().unwrap();
    let running = store.managed_call(parent, call).await.unwrap().unwrap();
    assert!(step(state, &running, State::Failed).await);
}

pub(in crate::server) async fn reads(state: &AppState, parent: &str, call: &str) {
    result_read(state, parent, call).await;
}

pub(in crate::server) struct Case {
    pub desk: Desk,
}

impl Case {
    pub(in crate::server) async fn new() -> Self {
        let mut desk = Desk::new("codex").await;
        // What is for the session stays in its queue.
        let pause = json!({"type": "set_paused", "paused": true});
        assert!(desk.ask(ACTOR, &pause).await);
        let store = desk.fixture.state.store.as_ref().unwrap();
        store.fence_session_for_test(ACTOR).await.unwrap();
        let moved = "UPDATE settings SET value='{\"state\":\"moved\",\"generation\":1}' \
                     WHERE substr(key, 1, 15)='session_ledger:'";
        store.execute_for_test(moved).await.unwrap();
        Self { desk }
    }

    pub(in crate::server) fn state(&self) -> &Arc<AppState> {
        &self.desk.fixture.state
    }

    pub(in crate::server) fn store(&self) -> &Store {
        self.state().store.as_ref().unwrap()
    }

    /// The ordinary call: a new child, and the actor's session is the parent.
    async fn admit(&self, call: &str) -> Result<Option<Record>> {
        let request = request("operation", None);
        let new = record(call, ACTOR, CHILD, &request);
        admit(self.state(), &new, &request, None).await
    }

    async fn queued_call(&self) -> Record {
        self.admit("call-1").await.unwrap().unwrap()
    }

    async fn dies(&self, faults: &[Fault]) {
        self.desk.fail(faults);
        let died = self.desk.commands.died.notified();
        let state = Arc::clone(self.state());
        let admission = tokio::spawn(async move {
            let request = request("operation", None);
            let new = record("call-1", ACTOR, CHILD, &request);
            admit(&state, &new, &request, None).await.map(drop)
        });
        tokio::time::timeout(Duration::from_secs(20), died)
            .await
            .expect("it dies");
        admission.abort();
        let admitting = &self.state().managed_calls.admitting;
        until("its task ends", async || admitting.lock().is_empty()).await;
    }

    pub(in crate::server) async fn call(&self, parent: &str, call: &str) -> Option<Record> {
        self.store().managed_call(parent, call).await.unwrap()
    }

    /// What the runner of a queued call does at first. Whether the call started.
    pub(in crate::server) async fn runs(&self, parent: &str, call: &str) -> bool {
        let Some(queued) = self.call(parent, call).await else {
            return false;
        };
        if queued.state != State::Queued || waits(self.state(), &queued) {
            return false;
        }
        match may_start(self.state(), self.store(), &queued).await {
            Ok(true) => step(self.state(), &queued, State::Starting).await,
            Ok(false) => {
                step(self.state(), &queued, State::Failed).await;
                false
            }
            Err(_) => false,
        }
    }

    pub(in crate::server) async fn ends(&self, parent: &str, call: &str) {
        ends_in(self.state(), parent, call).await;
    }

    /// What the next process does first, and again 30 s later. The number of starts.
    async fn next_process(&self) -> usize {
        let mut starts = 0;
        for _ in 0..2 {
            starts += usize::from(self.runs(ACTOR, "call-1").await);
            follow_all(self.state()).await;
        }
        starts
    }

    pub(in crate::server) fn leases(&self) -> i64 {
        self.desk
            .scalar("SELECT COUNT(*) FROM core_session_leases WHERE state<>'ended'")
    }

    pub(in crate::server) async fn no_lease(&self) {
        until("the lease ends", async || self.leases() == 0).await;
    }

    pub(in crate::server) fn queued(&self) -> Vec<String> {
        let value = self.desk.value(ACTOR);
        let rows = value["queue"].as_array().unwrap().iter();
        rows.map(|row| row["cmid"].as_str().unwrap().to_owned())
            .collect()
    }

    /// The notice of an end comes with the commit that ends the lease, and clients see
    /// it just after that.
    pub(in crate::server) async fn told(&self) -> Vec<String> {
        until("the notice is shown", async || !self.queued().is_empty()).await;
        self.queued()
    }

    async fn notice(&self) -> Option<(NoticeDeliveryState, Option<String>)> {
        let notice = self.store().call_notice_delivery(ACTOR, "call-1").await;
        notice.unwrap().map(|notice| (notice.state, notice.reason))
    }
}

#[tokio::test]
async fn a_call_starts_with_a_lease_and_its_end_is_told_once() {
    let case = Case::new().await;
    assert_eq!(case.queued_call().await.call_id, "call-1");
    assert_eq!(case.leases(), 1);
    // The same request again is the same call.
    let again = case.admit("call-2").await.unwrap().unwrap();
    assert_eq!(again.call_id, "call-1");
    until("only its lease is left", async || case.leases() == 1).await;
    assert_eq!(case.next_process().await, 1);
    assert_eq!((case.next_process().await, case.leases()), (0, 1));

    case.ends(ACTOR, "call-1").await;
    case.no_lease().await;
    case.next_process().await;
    assert_eq!(case.told().await, [completion_id_for_call("call-1")]);
    let waits = Some((NoticeDeliveryState::Enqueued, None));
    assert_eq!(case.notice().await, waits);
}

/// Before and after each commit of an admission, also between the row and the lease. A
/// call that is recorded starts later, as it does in the Hub.
#[tokio::test]
async fn a_crash_at_any_step_of_an_admission_starts_a_call_at_most_once() {
    use Fault::{DiesAfter, DiesBefore, Nothing};
    for (faults, recorded) in [
        (&[DiesBefore][..], false),
        (&[DiesAfter], false),
        (&[Nothing, DiesBefore], true),
        (&[Nothing, DiesAfter], true),
    ] {
        let case = Case::new().await;
        case.dies(faults).await;
        let row = case.call(ACTOR, "call-1").await;
        assert_eq!(row.is_some(), recorded, "{faults:?}");
        assert_eq!(
            case.next_process().await,
            usize::from(recorded),
            "{faults:?}"
        );
        assert_eq!(case.next_process().await, 0, "{faults:?}");
        assert_eq!(case.leases(), i64::from(recorded), "{faults:?}");
        assert!(case.queued().is_empty());
        if recorded {
            case.ends(ACTOR, "call-1").await;
            case.no_lease().await;
            assert_eq!(case.told().await.len(), 1);
        }
    }
}

/// Before and after the commit in which the session takes the notice.
#[tokio::test]
async fn a_crash_while_the_end_of_a_call_is_told_tells_it_once() {
    for fault in [
        Fault::DiesBefore,
        Fault::DiesAfter,
        Fault::Before,
        Fault::After,
    ] {
        let case = Case::new().await;
        case.queued_call().await;
        assert!(case.runs(ACTOR, "call-1").await);
        case.desk.fail(&[fault]);
        case.ends(ACTOR, "call-1").await;
        let tried = async || case.desk.commands.faults.lock().is_empty();
        until("the step is tried", tried).await;
        assert_eq!(case.next_process().await, 0);
        case.no_lease().await;
        let told = [completion_id_for_call("call-1")];
        assert_eq!(case.told().await, told, "{fault:?}");
    }
}

/// Nothing starts and nothing is told for a session that nobody has.
#[tokio::test]
async fn a_call_waits_while_its_session_is_held_or_moves() {
    for mark in [
        SessionMark::Moving,
        SessionMark::Unavailable("somebody has to look".into()),
    ] {
        let case = Case::new().await;
        case.queued_call().await;
        let hub = &case.state().hub;
        hub.mark_session(ACTOR, mark.clone());
        assert_eq!(case.next_process().await, 0);
        let refused = case.admit("call-2").await.err().unwrap();
        assert_eq!(refused.to_string(), WAITS);
        assert_eq!(busy()["error"]["retryable"], true);

        hub.mark_session(ACTOR, SessionMark::Moved);
        assert_eq!(case.next_process().await, 1);
        hub.mark_session(ACTOR, mark);
        case.ends(ACTOR, "call-1").await;
        assert_eq!(case.next_process().await, 0);
        assert!(case.queued().is_empty());
        let kept = Some((NoticeDeliveryState::Enqueued, None));
        assert_eq!((case.leases(), case.notice().await), (1, kept.clone()));

        hub.mark_session(ACTOR, SessionMark::Moved);
        case.next_process().await;
        case.no_lease().await;
        assert_eq!((case.told().await.len(), case.notice().await), (1, kept));
    }
}

/// The start cannot read the ledger, so nobody knows whose session it is.
#[tokio::test]
async fn no_call_starts_while_every_session_is_held() {
    let case = Case::new().await;
    case.queued_call().await;
    case.state()
        .hub
        .hold_every_session("the ledger is gone".into());
    assert_eq!(case.next_process().await, 0);
    let row = case.call(ACTOR, "call-1").await.unwrap();
    assert_eq!((row.state, case.leases()), (State::Queued, 1));
}

/// The session gave the lease up at its deadline, for example.
#[tokio::test]
async fn a_queued_call_without_its_lease_fails_and_does_not_start() {
    let case = Case::new().await;
    let request = request("operation", None);
    let new = record("call-1", ACTOR, CHILD, &request);
    let leased = Leased {
        parent: true,
        ..Leased::default()
    };
    let recorded = case
        .store()
        .admit_leased_managed_call(&new, &request, None, leased);
    recorded.await.unwrap();
    assert_eq!(case.next_process().await, 0);
    let row = case.call(ACTOR, "call-1").await.unwrap();
    assert_eq!(row.state, State::Failed);
    case.no_lease().await;
    assert_eq!(case.told().await.len(), 1);
}

#[tokio::test]
async fn a_result_that_was_read_takes_the_notice_of_the_call_back() {
    let case = Case::new().await;
    case.queued_call().await;
    assert!(case.runs(ACTOR, "call-1").await);
    case.ends(ACTOR, "call-1").await;
    case.no_lease().await;
    result_read(case.state(), ACTOR, "call-1").await;
    let read = (NoticeDeliveryState::Consumed, Some("result_read".into()));
    assert_eq!(case.notice().await, Some(read));
    case.next_process().await;
    assert!(case.queued().is_empty());
}

/// A child of an earlier call that has moved since. It hears of the end, and the Hub
/// tells its parent as before.
#[tokio::test]
async fn a_child_with_an_actor_grants_a_lease_of_its_own() {
    let case = Case::new().await;
    case.state().hub.set_paused(HUB, true);
    let request = request("operation", Some(ACTOR));
    let new = record("call-1", HUB, ACTOR, &request);
    let admitted = admit(case.state(), &new, &request, None).await;
    assert_eq!(admitted.unwrap().unwrap().call_id, "call-1");
    assert_eq!(case.leases(), 1);
    assert!(case.runs(HUB, "call-1").await);
    follow_all(case.state()).await;
    assert_eq!(case.leases(), 1);
    case.ends(HUB, "call-1").await;
    case.no_lease().await;
    assert!(case.queued().is_empty());
    let told = completion_id_for_call("call-1");
    assert!(case.state().hub.has_queued_cmid(HUB, &told));
}

#[tokio::test]
async fn a_call_of_the_hub_has_no_lease_and_takes_the_ordinary_way() {
    let case = Case::new().await;
    // What is for the session stays in its queue.
    case.state().hub.set_paused(HUB, true);
    let request = request("operation", None);
    let new = record("call-1", HUB, CHILD, &request);
    assert!(!concerns(case.state(), HUB, &request));
    let admitted = admit(case.state(), &new, &request, None).await.unwrap();
    assert!(admitted.is_none());
    let store = case.store();
    store.admit_managed_call(&new, &request).await.unwrap();
    assert!(case.runs(HUB, "call-1").await);
    case.ends(HUB, "call-1").await;
    assert_eq!(case.leases(), 0);
    let told = completion_id_for_call("call-1");
    assert!(case.state().hub.has_queued_cmid(HUB, &told));

    // Nobody but its actor records a call of a moved session.
    let new = record("call-2", ACTOR, CHILD, &request);
    let refused = store.admit_managed_call(&new, &request).await;
    assert_eq!(refused.err().unwrap().to_string(), HAS_MOVED);
}

/// A call that has not started yet ends at once, and nobody hears of it.
#[tokio::test]
async fn a_deletion_cancels_the_calls_and_drops_their_notices() {
    let case = Case::new().await;
    case.queued_call().await;
    crate::server::background_commands::leased::give_up(case.state(), ACTOR)
        .await
        .unwrap();
    let row = case.call(ACTOR, "call-1").await.unwrap();
    assert_eq!(row.state, State::Cancelled);
    case.no_lease().await;
    assert_eq!(case.next_process().await, 0);
    // It never reached the queue, or it was taken out of it again.
    let (state, reason) = case.notice().await.unwrap();
    let reason = reason.unwrap();
    assert!(
        matches!(
            (state, reason.as_str()),
            (NoticeDeliveryState::Consumed, "session_deleted")
                | (NoticeDeliveryState::Unknown, "withdrawn")
        ),
        "{state:?} {reason}"
    );
    assert!(case.queued().is_empty());
}

/// The other order of the test above, by force: the session gives the notice back, and
/// before the deletion ends the row, somebody else follows it.
#[tokio::test]
async fn a_notice_given_back_before_its_row_ends_is_settled_once_and_not_sent() {
    let case = Case::new().await;
    case.queued_call().await;
    assert_eq!(case.next_process().await, 1);
    case.ends(ACTOR, "call-1").await;
    case.next_process().await;
    let notice = completion_id_for_call("call-1");
    assert_eq!(case.told().await, std::slice::from_ref(&notice));

    let back = Command::Untell { notice };
    let answer = moved_session::Desk::give(&desk(case.state()), ACTOR, back).await;
    assert_eq!(answer.unwrap(), Some(Answer::Withdrawn));
    follow_all(case.state()).await;
    let settled = Some((NoticeDeliveryState::Unknown, Some("withdrawn".into())));
    assert_eq!(case.notice().await, settled);

    crate::server::background_commands::leased::give_up(case.state(), ACTOR)
        .await
        .unwrap();
    assert_eq!(case.next_process().await, 0);
    assert_eq!(case.notice().await, settled, "the first word stays");
    assert!(case.queued().is_empty());
}
