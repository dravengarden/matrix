use super::*;
use crate::core::{OwnerNoticeWithdrawalOp, OwnerQueueMutation, PromptSalvageRequest};
use crate::prompt_origin::RequestCaller;
use crate::store::InFlightPromptOp;

const S: &str = "s";
const CANCELLED: &str = PROMPT_CANCELLED;
const UNCERTAIN: &str = PROMPT_CANCEL_UNCERTAIN;

type Sent = mpsc::Receiver<DispatchReq>;

/// A running session whose prompt "a" is with the dispatcher; "b" is queued.
fn on_its_way() -> (Hub, Sent, DispatchReq) {
    let hub = Hub::new();
    let (tx, mut rx) = mpsc::channel(64);
    hub.set_dispatch_tx(tx);
    hub.create_local_session(
        S.to_owned(),
        "claude-code".to_owned(),
        "/tmp".to_owned(),
        "t".to_owned(),
        SessionOrigin::Web,
        false,
    );
    hub.set_status(S, Status::Running, None);
    for text in ["a", "b"] {
        let id = Some(text.to_owned());
        hub.submit(S, text.into(), vec![], id, &RequestCaller::Person);
    }
    let req = rx.try_recv().unwrap();
    (hub, rx, req)
}

fn cancel(hub: &Hub, cmid: &str) -> OwnerQueueMutation {
    let op = OwnerNoticeWithdrawalOp::CancelSubmitted { cmid };
    hub.apply_or_preview_owner_notice_withdrawal(S, &op)
}

/// What the client was told about its cancels.
fn told(hub: &Hub) -> Vec<(String, String)> {
    let sessions = hub.inner.sessions.lock();
    let log = &sessions.get(S).unwrap().log;
    log.iter()
        .filter_map(|row| match &row.event {
            Event::Update { update } => Some(update),
            _ => None,
        })
        .filter_map(|update| Some((update["sessionUpdate"].as_str()?, update["cmid"].as_str()?)))
        .filter(|(kind, _)| [CANCELLED, UNCERTAIN].contains(kind))
        .map(|(kind, cmid)| (kind.to_owned(), cmid.to_owned()))
        .collect()
}

fn answer(kind: &str) -> Vec<(String, String)> {
    vec![(kind.to_owned(), "a".to_owned())]
}

fn next(rx: &mut Sent) -> Option<String> {
    rx.try_recv().ok().map(|req| req.text)
}

fn queued(hub: &Hub) -> Vec<String> {
    let (queue, _) = hub.queue_and_drafts(S, |_| true).unwrap();
    queue.into_iter().map(|row| row.text).collect()
}

#[test]
fn a_cancelled_prompt_that_returns_is_dropped_and_the_next_one_goes() {
    for by_epoch in [false, true] {
        let (hub, mut rx, req) = on_its_way();
        assert!(matches!(
            cancel(&hub, "a"),
            OwnerQueueMutation::AppliedSync(false)
        ));
        assert!(told(&hub).is_empty(), "its fate is open");
        assert_eq!(next(&mut rx), None);
        let epoch = Some(req.ownership.epoch());
        if by_epoch {
            hub.requeue_prompt_for_epoch(S, "a".into(), vec![], req.cmid, None, None, epoch);
        } else {
            hub.requeue_dispatch(S, "a".into(), vec![], req.cmid, None, None, true);
        }
        assert_eq!(told(&hub), answer(CANCELLED));
        assert_eq!(next(&mut rx).as_deref(), Some("b"));
        assert!(queued(&hub).is_empty());
        assert!(!hub.holds_cancels(S));
    }
}

#[test]
fn a_prompt_nobody_cancelled_is_queued_again() {
    let (hub, _rx, req) = on_its_way();
    cancel(&hub, "unknown");
    hub.requeue_dispatch(S, "a".into(), vec![], req.cmid, None, None, true);
    assert_eq!(queued(&hub), ["a", "b"]);
    assert!(told(&hub).is_empty() && !hub.holds_cancels(S));
}

#[test]
fn a_late_return_of_a_cancelled_prompt_leaves_a_newer_turn_alone() {
    let (hub, mut rx, req) = on_its_way();
    let epoch = req.ownership.epoch();
    cancel(&hub, "a");
    drop(req);
    hub.set_status(S, Status::Busy, None);
    hub.set_status(S, Status::Running, None);
    assert_eq!(next(&mut rx).as_deref(), Some("b"));
    let id = Some("a".to_owned());
    hub.requeue_prompt_for_epoch(S, "a".into(), vec![], id, None, None, Some(epoch));
    assert_eq!(told(&hub), answer(CANCELLED));
    assert_eq!(hub.current_in_flight_epoch(S), Some(epoch + 1));
    assert_eq!(next(&mut rx), None);
}

#[test]
fn a_delivered_prompt_is_not_reported_as_cancelled() {
    let (hub, _rx, _req) = on_its_way();
    cancel(&hub, "a");
    let update = serde_json::json!({
        "sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "a"},
    });
    hub.push_tagged(S, Event::Update { update }, Some("a".into()));
    assert!(!hub.holds_cancels(S), "the echo settles it");
    cancel(&hub, "a");
    assert!(told(&hub).is_empty() && !hub.holds_cancels(S));
}

/// The Machine had the command and the worker proved that it never ran.
fn salvage(hub: &Hub, epoch: u64) -> crate::core::UndeliveredPromptSalvage {
    hub.preview_and_send_undelivered_prompt_salvage(PromptSalvageRequest {
        session_id: S.into(),
        text: "a".into(),
        content: vec![],
        cmid: Some("a".into()),
        origin: None,
        initiator: None,
        expected_in_flight_epoch: Some(epoch),
        command_id: "command".into(),
        receipt_key: "worker:1".into(),
        require_tracked: true,
    })
}

#[test]
fn a_cancelled_prompt_the_worker_returns_is_dropped() {
    let (hub, mut rx, req) = on_its_way();
    let handoff = InFlightPromptOp::Upsert {
        command_id: "command".into(),
        prompt: serde_json::json!({"cmid": "a"}),
        update_pending_queue: false,
    };
    hub.mirror_in_flight_op_memory_only(S, &handoff);
    cancel(&hub, "a");
    let outcome = salvage(&hub, req.ownership.epoch());
    drop(req);
    assert!(matches!(
        outcome,
        crate::core::UndeliveredPromptSalvage::NoStore { applied: true }
    ));
    assert_eq!(told(&hub), answer(CANCELLED));
    assert_eq!(next(&mut rx).as_deref(), Some("b"));
    assert!(queued(&hub).is_empty());
}

/// A return no command is on record for: a worker's word, after a restart.
#[test]
fn a_cancelled_prompt_returned_without_a_record_is_dropped() {
    let (hub, mut rx, req) = on_its_way();
    assert!(!hub.settle_cancelled_return(S, "a"));
    cancel(&hub, "a");
    assert!(hub.settle_cancelled_return(S, "a"));
    drop(req);
    assert_eq!(told(&hub), answer(CANCELLED));
    assert_eq!(next(&mut rx).as_deref(), Some("b"));
}

/// Its delivery is ambiguous, so it became a draft only a person can send.
#[test]
fn a_cancelled_prompt_that_may_have_arrived_is_reported_as_uncertain() {
    for cancel_first in [true, false] {
        let (hub, _rx, req) = on_its_way();
        if cancel_first {
            cancel(&hub, "a");
        }
        hub.park_recovery_draft(S, "a".into(), vec![], req.cmid);
        if !cancel_first {
            assert!(matches!(cancel(&hub, "a"), OwnerQueueMutation::TooLate));
            continue;
        }
        assert_eq!(told(&hub), answer(UNCERTAIN));
        assert!(!hub.holds_cancels(S));
        assert_eq!(hub.queue_and_drafts(S, |_| true).unwrap().1.len(), 1);
    }
}

/// A row being steered into the running turn cannot be withdrawn. The client is
/// told that it is too late, and hears of a cancel only if the steer proves
/// that nothing was delivered.
#[test]
fn a_cancel_of_a_steered_row_is_too_late_until_the_steer_fails() {
    for delivered in [true, false] {
        let (hub, mut rx, _req) = on_its_way();
        let id = hub.queue_and_drafts(S, |_| true).unwrap().0[0].id.clone();
        let kind = SteerSourceKind::Queued;
        let source = SteerSource { kind, id };
        hub.reserve_steer_source(S, "op", &source, "b", &[])
            .unwrap();
        assert!(matches!(cancel(&hub, "b"), OwnerQueueMutation::TooLate));
        assert_eq!(queued(&hub), ["b"]);
        assert!(told(&hub).is_empty(), "never as cancelled");
        if delivered {
            hub.commit_steer_reservation(S, "op");
            assert!(told(&hub).is_empty());
        } else {
            hub.release_steer_reservation(S, "op");
            assert_eq!(told(&hub), [(CANCELLED.to_owned(), "b".to_owned())]);
        }
        assert!(queued(&hub).is_empty() && !hub.holds_cancels(S));
        hub.set_status(S, Status::Busy, None);
        hub.set_status(S, Status::Running, None);
        assert_eq!(next(&mut rx), None);
    }
}

#[test]
fn remembered_cancels_are_bounded() {
    let (hub, _rx, _req) = on_its_way();
    for n in 0..LIMIT + 3 {
        hub.note_cancel(S, &format!("c{n}"));
    }
    assert_eq!(hub.cancelled_prompts(S).len(), LIMIT);
    assert!(hub.is_cancelled(S, Some(&format!("c{}", LIMIT + 2))));
}
