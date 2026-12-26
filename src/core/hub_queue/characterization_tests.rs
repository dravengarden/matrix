//! What the send queue does today, seen from outside: which prompt leaves,
//! when, how many and on whose authority. These cases hold the behaviour still
//! while the rules move into `components/session-rules`; they use only the
//! Hub's entry points and the dispatch channel, never a provider.
//!
//! A case marked "Known gap" records behaviour that looks wrong. It is written
//! down so that a later fix is a decision, not an accident of a refactoring.

use super::*;
use crate::prompt_origin::{DeliveryOrigin, RequestCaller};
use crate::store::InFlightPromptOp;
use tokio::sync::mpsc;

const S: &str = "s";

fn wired() -> (Hub, mpsc::Receiver<DispatchReq>) {
    let hub = Hub::new();
    let (tx, rx) = mpsc::channel(64);
    hub.set_dispatch_tx(tx);
    session(&hub, S);
    (hub, rx)
}

/// A session that is still starting: everything sent to it is queued.
fn session(hub: &Hub, id: &str) {
    hub.create_local_session(
        id.to_owned(),
        "claude-code".to_owned(),
        "/tmp".to_owned(),
        "t".to_owned(),
        SessionOrigin::Web,
        false,
    );
    hub.set_status(id, Status::Starting, None);
}

/// The owner sends `text`; its message id is the text itself.
fn send(hub: &Hub, text: &str) -> PromptAdmission {
    hub.submit(
        S,
        text.to_owned(),
        vec![],
        Some(text.to_owned()),
        &RequestCaller::Person,
    )
}

fn sent(rx: &mut mpsc::Receiver<DispatchReq>) -> DispatchReq {
    rx.try_recv().expect("a prompt was dispatched")
}

fn nothing_sent(rx: &mut mpsc::Receiver<DispatchReq>) {
    if let Ok(req) = rx.try_recv() {
        panic!("{:?} was dispatched", req.text);
    }
}

fn queued(hub: &Hub) -> Vec<String> {
    let (queue, _) = hub.queue_and_drafts(S, |_| true).unwrap();
    queue.into_iter().map(|row| row.text).collect()
}

fn drafts(hub: &Hub) -> Vec<String> {
    let (_, drafts) = hub.queue_and_drafts(S, |_| true).unwrap();
    drafts.into_iter().map(|row| row.text).collect()
}

fn row_id(hub: &Hub, text: &str) -> String {
    let (queue, _) = hub.queue_and_drafts(S, |_| true).unwrap();
    queue.into_iter().find(|row| row.text == text).unwrap().id
}

/// The worker took `req` and finished its turn.
fn finish_turn(hub: &Hub, req: DispatchReq) {
    drop(req);
    hub.set_status(S, Status::Busy, None);
    hub.set_status(S, Status::Running, None);
}

/// Everything automatic that may look at a queue again.
fn poke(hub: &Hub) {
    hub.set_status(S, Status::Running, None);
    hub.context_state_changed(S);
    hub.retry_resource_wait(S);
}

// Order and grouping.

#[test]
fn queued_prompts_leave_one_per_turn_in_order_and_never_merged() {
    let (hub, mut rx) = wired();
    for text in ["a", "b", "c"] {
        assert_eq!(
            send(&hub, text),
            PromptAdmission::Accepted { interrupt: false }
        );
    }
    nothing_sent(&mut rx);
    hub.set_status(S, Status::Running, None);
    for text in ["a", "b", "c"] {
        let req = sent(&mut rx);
        assert_eq!((req.text.as_str(), req.cmid.as_deref()), (text, Some(text)));
        nothing_sent(&mut rx);
        finish_turn(&hub, req);
    }
    nothing_sent(&mut rx);
}

#[test]
fn a_turn_reported_finished_twice_releases_one_prompt() {
    let (hub, mut rx) = wired();
    for text in ["a", "b", "c"] {
        send(&hub, text);
    }
    hub.set_status(S, Status::Running, None);
    drop(sent(&mut rx));
    hub.set_status(S, Status::Busy, None);
    // The turn's own end frees the session, but a busy worker takes nothing.
    hub.complete_turn(S);
    nothing_sent(&mut rx);
    hub.set_status(S, Status::Running, None);
    let second = sent(&mut rx);
    assert_eq!(second.text, "b");
    drop(second);
    hub.complete_turn(S);
    hub.set_status(S, Status::Running, None);
    nothing_sent(&mut rx);
    assert_eq!(queued(&hub), ["c"]);
}

#[test]
fn forced_and_context_prompts_go_first_and_others_keep_their_order() {
    let (hub, mut rx) = wired();
    send(&hub, "a");
    send(&hub, "b");
    let person = RequestCaller::Person;
    hub.submit_context(S, "context".into(), vec![], "context".into(), &person);
    assert_eq!(queued(&hub), ["context", "a", "b"]);
    assert_eq!(
        hub.force_submit_once(S, "f".into(), vec![], Some("f".into()), true, &person),
        Some(true)
    );
    assert_eq!(queued(&hub), ["f", "context", "a", "b"]);
    hub.reorder_queue(S, &[row_id(&hub, "b"), row_id(&hub, "a")]);
    assert_eq!(queued(&hub), ["b", "a", "f", "context"]);
    nothing_sent(&mut rx);
}

#[test]
fn a_prompt_already_accepted_is_never_taken_again() {
    let (hub, mut rx) = wired();
    send(&hub, "a");
    assert_eq!(send(&hub, "a"), PromptAdmission::Duplicate);
    hub.set_status(S, Status::Running, None);
    let req = sent(&mut rx);
    assert_eq!(send(&hub, "a"), PromptAdmission::Duplicate);
    finish_turn(&hub, req);
    assert_eq!(send(&hub, "a"), PromptAdmission::Duplicate);
    assert_eq!(
        hub.force_submit_once(
            S,
            "a".into(),
            vec![],
            Some("a".into()),
            true,
            &RequestCaller::Person
        ),
        None
    );
    nothing_sent(&mut rx);
    assert!(queued(&hub).is_empty());
}

#[test]
fn a_returned_prompt_is_first_again_and_not_doubled() {
    let (hub, mut rx) = wired();
    for text in ["a", "b"] {
        send(&hub, text);
    }
    hub.set_status(S, Status::Running, None);
    let req = sent(&mut rx);
    for _ in 0..2 {
        hub.requeue_prompt(
            S,
            req.text.clone(),
            vec![],
            req.cmid.clone(),
            req.origin.clone(),
            req.initiator.clone(),
        );
    }
    assert_eq!(queued(&hub), ["a", "b"]);
    nothing_sent(&mut rx);
    drop(req);
    poke(&hub);
    assert_eq!(sent(&mut rx).text, "a");
}

// Holds.

/// The dispatcher returns a prompt an account or quota gate refused.
#[test]
fn a_prompt_an_account_gate_returned_waits_and_leaves_once() {
    let (hub, mut rx) = wired();
    hub.set_status(S, Status::Running, None);
    send(&hub, "a");
    let req = sent(&mut rx);
    assert!(req.explicit, "the owner's own send");
    send(&hub, "b");
    hub.set_resource_wait(S, Some("account limit".into()));
    hub.edit_resource_wait(S, |now| Some(next_wait(now.as_ref(), "account limit")));
    hub.requeue_dispatch(
        S,
        req.text.clone(),
        vec![],
        req.cmid.clone(),
        req.origin.clone(),
        req.initiator.clone(),
        true,
    );
    drop(req);
    // No status edge, context change or ordinary retry takes a held head.
    for _ in 0..3 {
        poke(&hub);
        nothing_sent(&mut rx);
    }
    assert!(hub.explicit_wait(S));
    hub.retry_explicit_wait(S);
    let again = sent(&mut rx);
    assert_eq!((again.text.as_str(), again.explicit), ("a", true));
    hub.retry_explicit_wait(S);
    nothing_sent(&mut rx);
    finish_turn(&hub, again);
    assert_eq!(sent(&mut rx).text, "b");
}

/// Known gap, safe only because the dispatcher asks the account gate again: an
/// ordinary (not explicit) head under an account wait is retried by any drain.
#[test]
fn an_account_wait_alone_does_not_stop_an_ordinary_head() {
    let (hub, mut rx) = wired();
    send(&hub, "a");
    hub.set_resource_wait(S, Some("account limit".into()));
    hub.edit_resource_wait(S, |now| Some(next_wait(now.as_ref(), "account limit")));
    hub.set_status(S, Status::Running, None);
    assert_eq!(sent(&mut rx).text, "a");
}

#[test]
fn a_machine_wait_ends_only_by_the_retry_that_found_the_machine() {
    let (hub, mut rx) = wired();
    send(&hub, "a");
    hub.edit_resource_wait(S, |now| Some(next_wait(now.as_ref(), TARGET_WAIT_REASON)));
    // A second blocker keeps the retry right of the first.
    hub.edit_resource_wait(S, |now| Some(next_wait(now.as_ref(), "memory")));
    for _ in 0..3 {
        poke(&hub);
        nothing_sent(&mut rx);
    }
    hub.retry_connected_head(S, Some("another row"));
    nothing_sent(&mut rx);
    hub.retry_connected_wait(S);
    assert_eq!(sent(&mut rx).text, "a");
}

#[test]
fn a_delivery_hold_stops_even_the_owner_until_it_ends() {
    let (hub, mut rx) = wired();
    send(&hub, "a");
    send(&hub, "b");
    hub.publish_delivery_hold(S, Some("op".into()));
    poke(&hub);
    hub.drain_now(S, &RequestCaller::Person);
    nothing_sent(&mut rx);
    hub.publish_delivery_hold(S, None);
    assert_eq!(sent(&mut rx).text, "a");
    nothing_sent(&mut rx);
}

/// A turn that waits for a permission answer is still running.
#[test]
fn nothing_overtakes_a_turn_that_waits_for_a_permission() {
    let (hub, mut rx) = wired();
    hub.set_status(S, Status::Running, None);
    send(&hub, "a");
    drop(sent(&mut rx));
    hub.set_status(S, Status::Busy, None);
    send(&hub, "b");
    hub.submit_automatic(S, "wake".into(), "__wake__s-1".into(), "schedule");
    hub.drain_now(S, &RequestCaller::Person);
    hub.request_send_queued(S, &row_id(&hub, "b"), &RequestCaller::Person);
    hub.retry_resource_wait(S);
    nothing_sent(&mut rx);
    assert_eq!(queued(&hub), ["b", "wake"]);
}

#[test]
fn a_pause_holds_everything_but_the_row_the_owner_sends() {
    let (hub, mut rx) = wired();
    hub.set_status(S, Status::Running, None);
    hub.set_paused(S, true);
    send(&hub, "a");
    send(&hub, "b");
    hub.submit_automatic(S, "wake".into(), "__wake__s-1".into(), "schedule");
    poke(&hub);
    nothing_sent(&mut rx);
    hub.request_send_queued(S, &row_id(&hub, "b"), &RequestCaller::Person);
    let req = sent(&mut rx);
    assert_eq!((req.text.as_str(), req.explicit), ("b", true));
    finish_turn(&hub, req);
    nothing_sent(&mut rx);
    assert_eq!(queued(&hub), ["a", "wake"]);
    hub.set_paused(S, false);
    assert_eq!(sent(&mut rx).text, "a");
    nothing_sent(&mut rx);
}

#[test]
fn a_trashed_session_keeps_its_queue() {
    let (hub, mut rx) = wired();
    send(&hub, "a");
    {
        let mut sessions = hub.inner.sessions.lock();
        sessions.get_mut(S).unwrap().meta.trashed_at_ms = Some(1);
    }
    poke(&hub);
    hub.drain_now(S, &RequestCaller::Person);
    hub.submit_automatic(S, "wake".into(), "__wake__s-1".into(), "schedule");
    nothing_sent(&mut rx);
    assert_eq!(queued(&hub), ["a", "wake"]);
    assert_eq!(send(&hub, "b"), PromptAdmission::Rejected);
}

// A send whose fate is unknown.

/// A restart that finds a prompt both queued and handed to a worker keeps it
/// as a draft: it may have reached the provider, so only a person sends it.
#[test]
fn a_restart_parks_a_prompt_that_may_have_been_sent() {
    let hub = Hub::new();
    let (tx, mut rx) = mpsc::channel(64);
    hub.set_dispatch_tx(tx);
    hub.mirror_in_flight_op_memory_only(
        S,
        &InFlightPromptOp::Upsert {
            command_id: "command".into(),
            prompt: serde_json::json!({"cmid": "uncertain"}),
            update_pending_queue: false,
        },
    );
    let row = |id: &str, text: &str| QueuedMessage {
        id: id.into(),
        text: text.into(),
        content: vec![],
        cmid: Some(text.into()),
        schedule: None,
        origin: Some(DeliveryOrigin::Owner),
        initiator: Some(DeliveryOrigin::Owner),
        explicit: None,
    };
    let mut restored = crate::core::runtime_reconciliation_tests::restored_busy(S);
    restored.meta.status = Status::Exited;
    restored.queue = vec![row("q1", "uncertain"), row("q2", "unsent")];
    hub.restore_reconciling_runtime(vec![restored]);
    nothing_sent(&mut rx);
    assert_eq!(queued(&hub), ["unsent"]);
    assert_eq!(drafts(&hub), ["uncertain"]);
    assert_eq!(send(&hub, "uncertain"), PromptAdmission::Duplicate);

    hub.set_status(S, Status::Starting, None);
    hub.set_status(S, Status::Running, None);
    let req = sent(&mut rx);
    assert_eq!((req.text.as_str(), req.explicit), ("unsent", false));
    finish_turn(&hub, req);
    poke(&hub);
    nothing_sent(&mut rx);
    assert_eq!(drafts(&hub), ["uncertain"]);
}

/// A worker that dies during a turn takes the prompt with it: neither that
/// prompt nor the next one is sent by the death itself.
#[test]
fn a_worker_that_dies_in_a_turn_sends_nothing() {
    for status in [Status::Crashed, Status::Exited, Status::Interrupted] {
        let (hub, mut rx) = wired();
        hub.set_status(S, Status::Running, None);
        send(&hub, "a");
        drop(sent(&mut rx));
        hub.set_status(S, Status::Busy, None);
        send(&hub, "b");
        hub.set_status(S, status, Some("gone".into()));
        hub.context_state_changed(S);
        hub.complete_turn(S);
        nothing_sent(&mut rx);
        assert_eq!(queued(&hub), ["b"]);
        assert_eq!(send(&hub, "a"), PromptAdmission::Duplicate);
        // Restarted by someone, it continues with the next prompt only.
        hub.set_status(S, Status::Starting, None);
        hub.set_status(S, Status::Running, None);
        assert_eq!(sent(&mut rx).text, "b");
        nothing_sent(&mut rx);
    }
}

#[test]
fn a_prompt_still_on_its_way_blocks_the_next_one() {
    let (hub, mut rx) = wired();
    hub.set_status(S, Status::Running, None);
    send(&hub, "a");
    let on_its_way = sent(&mut rx);
    send(&hub, "b");
    // Neither a stale turn end nor a worker restart releases it.
    hub.complete_turn(S);
    hub.set_status(S, Status::Exited, None);
    hub.set_status(S, Status::Starting, None);
    hub.set_status(S, Status::Running, None);
    hub.reconcile_runtime_idle(S, on_its_way.ownership.epoch());
    hub.drain_now(S, &RequestCaller::Person);
    nothing_sent(&mut rx);
    finish_turn(&hub, on_its_way);
    assert_eq!(sent(&mut rx).text, "b");
}

/// The end of a turn may be reported again after the next prompt left. That
/// prompt keeps its stored copy until the worker has it, so a crash before
/// that does not lose it.
#[test]
fn a_repeated_turn_end_keeps_the_stored_copy_of_the_next_prompt() {
    let stored = |hub: &Hub| -> Vec<String> {
        let sessions = hub.inner.sessions.lock();
        let queue = Hub::durable_queue_snapshot(sessions.get(S).unwrap());
        queue.into_iter().map(|row| row.text).collect()
    };
    let again = |hub: &Hub| {
        hub.complete_turn(S);
        let stop_reason = "end_turn".to_owned();
        let usage = None;
        hub.push(S, Event::TurnEnd { stop_reason, usage });
    };
    let (hub, mut rx) = wired();
    hub.set_status(S, Status::Running, None);
    send(&hub, "a");
    send(&hub, "b");
    let first = sent(&mut rx);
    finish_turn(&hub, first);
    let on_its_way = sent(&mut rx);
    again(&hub);
    assert_eq!(stored(&hub), ["b"], "still with the dispatcher");
    drop(on_its_way);
    again(&hub);
    assert_eq!(stored(&hub), ["b"], "with the transport, not yet sent");
    nothing_sent(&mut rx);
    // Its own turn has the prompt.
    hub.set_status(S, Status::Busy, None);
    hub.complete_turn(S);
    assert!(stored(&hub).is_empty());
}

// Cancel and withdraw against dispatch.

#[test]
fn a_cancelled_queued_prompt_is_never_sent() {
    let (hub, mut rx) = wired();
    for text in ["a", "b", "c", "d"] {
        send(&hub, text);
    }
    assert!(hub.withdraw_queued_by_cmid(S, "a"));
    assert!(hub.remove_queued_by_cmid(S, "b"));
    assert!(hub.remove_queued(S, &row_id(&hub, "c")));
    hub.set_status(S, Status::Running, None);
    let req = sent(&mut rx);
    assert_eq!(req.text, "d");
    finish_turn(&hub, req);
    nothing_sent(&mut rx);
}

#[test]
fn a_cancel_that_lost_the_race_reports_it_and_changes_nothing() {
    let (hub, mut rx) = wired();
    hub.set_status(S, Status::Running, None);
    send(&hub, "a");
    send(&hub, "b");
    let req = sent(&mut rx);
    assert!(!hub.withdraw_queued_by_cmid(S, "a"));
    assert!(!hub.remove_queued_by_cmid(S, "a"));
    nothing_sent(&mut rx);
    assert_eq!(queued(&hub), ["b"]);
    finish_turn(&hub, req);
    assert_eq!(sent(&mut rx).text, "b");
}

#[test]
fn a_late_return_leaves_a_newer_turn_alone() {
    let (hub, mut rx) = wired();
    hub.set_status(S, Status::Running, None);
    send(&hub, "a");
    let first = sent(&mut rx);
    let epoch = first.ownership.epoch();
    send(&hub, "b");
    finish_turn(&hub, first);
    let second = sent(&mut rx);
    assert_eq!(second.text, "b");
    hub.requeue_prompt_for_epoch(
        S,
        "a".into(),
        vec![],
        Some("a".into()),
        None,
        None,
        Some(epoch),
    );
    drop(second);
    poke(&hub);
    nothing_sent(&mut rx);
    assert_eq!(
        hub.current_in_flight_epoch(S),
        Some(epoch + 1),
        "b still runs"
    );
    assert_eq!(queued(&hub), ["a"]);
}

#[test]
fn a_row_being_steered_is_neither_sent_nor_edited() {
    let (hub, mut rx) = wired();
    send(&hub, "a");
    let source = SteerSource {
        kind: SteerSourceKind::Queued,
        id: row_id(&hub, "a"),
    };
    hub.reserve_steer_source(S, "op", &source, "a", &[])
        .unwrap();
    hub.set_status(S, Status::Running, None);
    hub.drain_now(S, &RequestCaller::Person);
    nothing_sent(&mut rx);
    assert!(!hub.edit_queued(S, &source.id, "x".into(), vec![], &RequestCaller::Person));
    assert!(!hub.remove_queued_by_cmid(S, "a"));
    assert!(!hub.withdraw_queued_by_cmid(S, "a"));
    assert_eq!(queued(&hub), ["a"]);
}

// After an outage.

#[test]
fn a_reconnected_session_sends_one_prompt_however_often_it_is_asked() {
    let (hub, mut rx) = wired();
    for n in 0..5 {
        send(&hub, &format!("p{n}"));
    }
    for _ in 0..3 {
        poke(&hub);
        hub.retry_connected_wait(S);
        hub.drain_now(S, &RequestCaller::Person);
        hub.submit_automatic(S, "wake".into(), "__wake__s-1".into(), "schedule");
    }
    let first = sent(&mut rx);
    assert_eq!(first.text, "p0");
    nothing_sent(&mut rx);
    drop(first);
    poke(&hub);
    nothing_sent(&mut rx);
    assert_eq!(queued(&hub), ["p1", "p2", "p3", "p4", "wake"]);
}

/// The Hub's limit is one prompt per session. Sessions of one account that come
/// back together each hand over their head at once; for Claude the dispatcher's
/// account gate lets them start in turn.
#[test]
fn sessions_of_one_account_do_not_wait_for_each_other() {
    let (hub, mut rx) = wired();
    let ids = ["one", "two", "three"];
    for id in ids {
        session(&hub, id);
        for n in 0..2 {
            let text = format!("{id}-{n}");
            hub.submit(id, text.clone(), vec![], Some(text), &RequestCaller::Person);
        }
    }
    for id in ids {
        hub.set_status(id, Status::Running, None);
    }
    for id in ids {
        assert_eq!(sent(&mut rx).text, format!("{id}-0"));
    }
    nothing_sent(&mut rx);
}

#[test]
fn only_a_clean_stop_revives_by_itself() {
    let revives = |status, detail: Option<&str>| {
        let (hub, mut rx) = wired();
        send(&hub, "a");
        hub.set_status(S, status, detail.map(str::to_owned));
        let sent = rx.try_recv().is_ok();
        assert_eq!(queued(&hub).is_empty(), sent);
        sent
    };
    assert!(revives(Status::Exited, Some("hibernated")));
    assert!(revives(
        Status::Exited,
        Some(crate::acp_wrap_up::CLEAN_RECYCLE_EXIT_DETAIL)
    ));
    assert!(!revives(Status::Exited, None));
    assert!(!revives(Status::Exited, Some("stopped")));
    assert!(!revives(Status::Crashed, Some("hibernated")));
    assert!(!revives(Status::Interrupted, None));
}

#[test]
fn a_clean_stop_after_a_failure_does_not_revive() {
    let (hub, mut rx) = wired();
    send(&hub, "a");
    hub.set_status(S, Status::Crashed, Some("refused".into()));
    let recycled = crate::acp_wrap_up::CLEAN_RECYCLE_EXIT_DETAIL;
    hub.set_status(S, Status::Exited, Some(recycled.into()));
    nothing_sent(&mut rx);
    assert_eq!(hub.status(S), Some(Status::Crashed));
    hub.set_paused(S, true);
    hub.set_paused(S, false);
    nothing_sent(&mut rx);
}

// Whose prompt it is.

#[test]
fn only_a_request_of_someone_is_an_explicit_send() {
    let (hub, mut rx) = wired();
    hub.set_status(S, Status::Running, None);
    send(&hub, "a");
    let owner = sent(&mut rx);
    assert!(owner.explicit && owner.dispatch_origin.is_owner());
    finish_turn(&hub, owner);
    hub.submit_automatic(S, "wake".into(), "__wake__s-1".into(), "schedule");
    let own = sent(&mut rx);
    assert!(!own.explicit);
    let origin = serde_json::to_value(&own.dispatch_origin).unwrap();
    assert_eq!(origin["source"], "schedule");
    assert_eq!(own.trigger, own.dispatch_origin);
}

#[test]
fn a_queued_prompt_keeps_its_own_authority() {
    let (hub, mut rx) = wired();
    hub.submit_automatic(S, "wake".into(), "__wake__s-1".into(), "schedule");
    send(&hub, "a");
    let agent = RequestCaller::agent("peer");
    hub.submit(S, "p".into(), vec![], Some("p".into()), &agent);
    hub.set_status(S, Status::Running, None);
    // An automatic prompt has no priority and loses none: queue order holds,
    // and a drain adds no authority the row did not have.
    for (text, owner) in [("wake", false), ("a", true), ("p", false)] {
        let req = sent(&mut rx);
        assert_eq!((req.text.as_str(), req.explicit), (text, false));
        assert_eq!(req.dispatch_origin.is_owner(), owner, "{text}");
        finish_turn(&hub, req);
    }
    nothing_sent(&mut rx);
}

/// The owner's "send now" of another author's prompt does not make it the
/// owner's own words.
#[test]
fn sending_a_prompt_now_does_not_change_who_wrote_it() {
    let (hub, mut rx) = wired();
    let agent = RequestCaller::agent("peer");
    hub.submit(S, "p".into(), vec![], Some("p".into()), &agent);
    hub.set_status(S, Status::Exited, None);
    nothing_sent(&mut rx);
    hub.request_send_queued(S, &row_id(&hub, "p"), &RequestCaller::Person);
    let req = sent(&mut rx);
    assert!(req.explicit);
    assert_eq!(req.trigger, DeliveryOrigin::Owner);
    assert_eq!(req.dispatch_origin, DeliveryOrigin::peer("peer"));
}

/// With an empty queue an automatic prompt starts a stopped session, a crashed
/// one included, as the owner's own send does. After a failure a Claude session
/// allows this once, see `automatic_restart_tests.rs`.
#[test]
fn an_automatic_prompt_revives_a_stopped_session_with_an_empty_queue() {
    for status in [Status::Exited, Status::Crashed, Status::Interrupted] {
        let (hub, mut rx) = wired();
        hub.set_status(S, status, None);
        hub.submit_automatic(S, "wake".into(), "__wake__s-1".into(), "schedule");
        assert_eq!(sent(&mut rx).text, "wake");

        // Behind a queued prompt it waits like the rest.
        let (hub, mut rx) = wired();
        send(&hub, "a");
        hub.set_status(S, status, None);
        hub.submit_automatic(S, "wake".into(), "__wake__s-1".into(), "schedule");
        nothing_sent(&mut rx);
        assert_eq!(queued(&hub), ["a", "wake"]);
    }
}

#[test]
fn a_notice_wakes_only_a_cleanly_stopped_session_it_heads() {
    let notice = "call-notice:one";
    let with_notice = |first: bool, status| {
        let (hub, rx) = wired();
        if !first {
            send(&hub, "a");
        }
        hub.submit_automatic(S, "done".into(), notice.into(), "managed_call");
        hub.set_status(S, status, None);
        (hub, rx)
    };
    let (hub, mut rx) = with_notice(true, Status::Exited);
    assert!(!hub.wake_queued_call_notice(S, "call-notice:two"));
    assert!(hub.wake_queued_call_notice(S, notice));
    assert_eq!(sent(&mut rx).cmid.as_deref(), Some(notice));
    assert!(!hub.wake_queued_call_notice(S, notice), "once");
    for (first, status) in [
        (false, Status::Exited),
        (true, Status::Crashed),
        (true, Status::Interrupted),
    ] {
        let (hub, mut rx) = with_notice(first, status);
        assert!(!hub.wake_queued_call_notice(S, notice));
        nothing_sent(&mut rx);
    }
    let (hub, mut rx) = with_notice(true, Status::Exited);
    hub.set_paused(S, true);
    assert!(!hub.wake_queued_call_notice(S, notice));
    nothing_sent(&mut rx);
}

#[test]
fn an_interrupting_prompt_replaces_the_turn_and_not_the_queue() {
    let (hub, mut rx) = wired();
    send(&hub, "a");
    hub.publish_delivery_hold(S, Some("op".into()));
    let person = RequestCaller::Person;
    let interrupt = |op: &str| hub.dispatch_interrupt_once(S, op, "now".into(), vec![], &person);
    assert!(!interrupt("op"), "the interrupted turn has not ended");
    hub.set_status(S, Status::Running, None);
    assert!(!interrupt("another"));
    assert!(interrupt("op"));
    let req = sent(&mut rx);
    assert_eq!((req.text.as_str(), req.explicit), ("now", true));
    assert!(!interrupt("op"), "it is on its way");
    finish_turn(&hub, req);
    assert!(interrupt("op"), "a replay is confirmed");
    nothing_sent(&mut rx);
    assert_eq!(queued(&hub), ["a"]);
}

// A restart before the send, and a send nobody could take.

/// Restart the Controller with what `hub` stored for the session, and a
/// stopped worker.
fn restarted(hub: &Hub) -> (Hub, mpsc::Receiver<DispatchReq>) {
    let mut restored = crate::core::runtime_reconciliation_tests::restored_busy(S);
    restored.meta.status = Status::Exited;
    {
        let sessions = hub.inner.sessions.lock();
        let s = sessions.get(S).unwrap();
        restored.queue = Hub::durable_queue_snapshot(s);
        restored.drafts = s.drafts.clone();
    }
    let next = Hub::new();
    let (tx, rx) = mpsc::channel(64);
    next.set_dispatch_tx(tx);
    *next.inner.settings.lock() = hub.inner.settings.lock().clone();
    next.restore_reconciling_runtime(vec![restored]);
    (next, rx)
}

/// The worker never had the prompt: no handover is on record. It is still
/// queued after the restart, first, and leaves once, when a worker runs.
#[test]
fn a_restart_keeps_a_prompt_that_reached_no_worker_queued() {
    let (hub, mut rx) = wired();
    hub.set_status(S, Status::Running, None);
    for text in ["a", "b", "c"] {
        send(&hub, text);
    }
    let _on_its_way = sent(&mut rx);
    let (hub, mut rx) = restarted(&hub);
    hub.context_state_changed(S);
    hub.complete_turn(S);
    nothing_sent(&mut rx);
    assert_eq!(queued(&hub), ["a", "b", "c"]);
    assert_eq!(send(&hub, "a"), PromptAdmission::Duplicate);
    hub.set_status(S, Status::Starting, None);
    hub.set_status(S, Status::Running, None);
    for text in ["a", "b", "c"] {
        let req = sent(&mut rx);
        assert_eq!((req.text.as_str(), req.explicit), (text, false));
        nothing_sent(&mut rx);
        finish_turn(&hub, req);
    }
    nothing_sent(&mut rx);
}

/// A held "send now" survives a restart, and a client that repeats the
/// command after it left sends nothing.
#[test]
fn a_held_request_survives_a_restart_and_is_sent_once() {
    let (hub, _rx) = wired();
    send(&hub, "a");
    send(&hub, "b");
    let person = RequestCaller::Person;
    hub.hold_queued(S, &row_id(&hub, "b"), &person, Some("now"), "account limit");
    assert_eq!(queued(&hub), ["b", "a"]);
    let (hub, mut rx) = restarted(&hub);
    hub.set_status(S, Status::Starting, None);
    for _ in 0..2 {
        poke(&hub);
        nothing_sent(&mut rx);
    }
    assert_eq!(hub.held_send_replay(S, "now"), Some(true));
    hub.retry_explicit_wait(S);
    let req = sent(&mut rx);
    assert_eq!((req.text.as_str(), req.explicit), ("b", true));
    drop(req);
    let (hub, mut rx) = restarted(&hub);
    assert_eq!(hub.held_send_replay(S, "now"), Some(false));
    hub.retry_explicit_wait(S);
    nothing_sent(&mut rx);
}

#[test]
fn a_prompt_the_full_channel_refused_waits_and_leaves_once() {
    let hub = Hub::new();
    let (tx, mut rx) = mpsc::channel(1);
    hub.set_dispatch_tx(tx);
    session(&hub, "other");
    session(&hub, S);
    hub.set_status("other", Status::Running, None);
    hub.set_status(S, Status::Running, None);
    let person = RequestCaller::Person;
    hub.submit("other", "x".into(), vec![], Some("x".into()), &person);
    send(&hub, "a");
    assert_eq!(queued(&hub), ["a"]);
    assert_eq!(sent(&mut rx).text, "x");
    poke(&hub);
    nothing_sent(&mut rx);
    hub.retry_explicit_wait(S);
    assert_eq!(sent(&mut rx).text, "a");
    hub.retry_explicit_wait(S);
    nothing_sent(&mut rx);
    assert!(queued(&hub).is_empty());
}

/// Whoever takes the lock first wins, and both sides agree on who it was.
#[test]
fn a_cancel_racing_a_drain_has_one_winner() {
    for round in 0..200 {
        let (hub, mut rx) = wired();
        send(&hub, "a");
        let start = std::sync::Barrier::new(2);
        let cancelled = std::thread::scope(|scope| {
            scope.spawn(|| {
                start.wait();
                hub.set_status(S, Status::Running, None);
            });
            let cancel = scope.spawn(|| {
                start.wait();
                if round % 2 == 0 {
                    hub.withdraw_queued_by_cmid(S, "a")
                } else {
                    hub.remove_queued_by_cmid(S, "a")
                }
            });
            cancel.join().unwrap()
        });
        assert_eq!(rx.try_recv().is_ok(), !cancelled, "round {round}");
        poke(&hub);
        nothing_sent(&mut rx);
        assert!(queued(&hub).is_empty());
    }
}

// Editors and drafts.

#[test]
fn an_open_editor_holds_the_queue_but_not_the_owner() {
    let (hub, mut rx) = wired();
    send(&hub, "a");
    send(&hub, "b");
    hub.set_queue_editing(S, Some(row_id(&hub, "b")));
    for _ in 0..2 {
        poke(&hub);
        nothing_sent(&mut rx);
    }
    hub.drain_now(S, &RequestCaller::Person);
    let req = sent(&mut rx);
    assert_eq!(req.text, "a");
    finish_turn(&hub, req);
    nothing_sent(&mut rx);
    hub.set_queue_editing(S, None);
    assert_eq!(sent(&mut rx).text, "b");
}

/// A draft leaves only when its owner or its schedule says so, and an elapsed
/// schedule obeys the queue: it does not pass a Pause or a queued prompt.
#[test]
fn a_scheduled_draft_fires_once_and_obeys_the_queue() {
    let (hub, mut rx) = wired();
    let person = RequestCaller::Person;
    let past = chrono::Utc::now().timestamp_millis() - 5_000;
    let schedule = |text: &str, delivery| {
        let (text, id) = (text.to_owned(), Some(text.to_owned()));
        hub.schedule_draft(S, None, id, text, vec![], past, delivery, &person);
    };
    hub.add_draft(S, "draft".into(), vec![], Some("draft".into()), &person);
    schedule("back", Delivery::Back);
    schedule("front", Delivery::Front);
    hub.set_status(S, Status::Running, None);
    hub.set_paused(S, true);
    send(&hub, "a");
    let (_, rows) = hub.queue_and_drafts(S, |_| true).unwrap();
    for _ in 0..2 {
        for row in &rows {
            if row.schedule.is_some() {
                hub.fire_scheduled_draft_at(S, &row.id, Some(past));
            }
        }
    }
    nothing_sent(&mut rx);
    assert_eq!(queued(&hub), ["front", "a", "back"]);
    assert_eq!(drafts(&hub), ["draft"]);
    hub.set_paused(S, false);
    for text in ["front", "a", "back"] {
        let req = sent(&mut rx);
        assert_eq!((req.text.as_str(), req.explicit), (text, false));
        finish_turn(&hub, req);
    }
    nothing_sent(&mut rx);
    assert_eq!(drafts(&hub), ["draft"]);
}

/// Like any automatic prompt, a scheduled draft starts a crashed session again
/// when nothing is queued; a Claude session allows this once.
#[test]
fn a_scheduled_draft_revives_a_crashed_session_with_an_empty_queue() {
    let (hub, mut rx) = wired();
    let past = chrono::Utc::now().timestamp_millis() - 5_000;
    let person = RequestCaller::Person;
    hub.schedule_draft(
        S,
        None,
        Some("d".into()),
        "d".into(),
        vec![],
        past,
        Delivery::Back,
        &person,
    );
    hub.set_status(S, Status::Crashed, None);
    let id = hub.queue_and_drafts(S, |_| true).unwrap().1[0].id.clone();
    hub.fire_scheduled_draft_at(S, &id, Some(past));
    let req = sent(&mut rx);
    assert_eq!((req.text.as_str(), req.explicit), ("d", false));
}

// An operation that owns the conversation, and the Trash.

/// A completion notice starts no worker while a Clear, a move or a fork owns
/// the conversation. It is held in the queue and asks once when that ends.
#[test]
fn a_notice_waits_until_a_clear_a_move_or_a_fork_has_ended() {
    type Set = fn(&mut Session, bool);
    let operations: [Set; 5] = [
        |s, on| s.clear_pending = on,
        |s, on| s.handoff_fences.transfer_pending = on,
        |s, on| s.handoff_fences.cancel_pending = on,
        |s, on| s.native_fork_staging = on,
        |s, on| s.history_unavailable = on,
    ];
    let notice = "call-notice:one";
    for set in operations {
        let (hub, mut rx) = wired();
        let running = |on| set(hub.inner.sessions.lock().get_mut(S).unwrap(), on);
        hub.submit_automatic(S, "done".into(), notice.into(), "managed_call");
        hub.set_status(S, Status::Exited, None);
        running(true);
        assert!(!hub.wake_queued_call_notice(S, notice));
        for _ in 0..2 {
            hub.context_state_changed(S);
            nothing_sent(&mut rx);
            assert_eq!(queued(&hub), ["done"]);
        }
        running(false);
        hub.context_state_changed(S);
        assert_eq!(sent(&mut rx).cmid.as_deref(), Some(notice));
        hub.context_state_changed(S);
        nothing_sent(&mut rx);
        assert!(queued(&hub).is_empty());
    }
}

/// The end of a Clear starts nothing by itself, and a held notice obeys what
/// the owner did meanwhile.
#[test]
fn the_end_of_a_clear_wakes_only_for_a_notice_it_held_back() {
    let notice = "call-notice:one";
    for (asked, pause, expected) in [
        (false, false, false),
        (true, true, false),
        (true, false, true),
    ] {
        let (hub, mut rx) = wired();
        hub.submit_automatic(S, "done".into(), notice.into(), "managed_call");
        hub.set_status(S, Status::Exited, None);
        let mut sessions = hub.inner.sessions.lock();
        sessions.get_mut(S).unwrap().clear_pending = true;
        drop(sessions);
        if asked {
            assert!(!hub.wake_queued_call_notice(S, notice));
        }
        hub.set_paused(S, pause);
        hub.end_clear_conversation(S);
        assert_eq!(rx.try_recv().is_ok(), expected, "asked {asked}, {pause}");
    }
}

/// An interrupting prompt is not sent into a session in the Trash or on its
/// way there, and the refusal is certain. A replay of one that was sent before
/// is not called undelivered.
#[test]
fn an_interrupting_prompt_respects_the_trash() {
    type Set = fn(&mut Session, bool);
    let trashes: [Set; 2] = [
        |s, on| s.meta.trashed_at_ms = on.then_some(1),
        |s, on| s.trash_pending = on,
    ];
    for set in trashes {
        let (hub, mut rx) = wired();
        hub.set_status(S, Status::Running, None);
        hub.publish_delivery_hold(S, Some("op".into()));
        let trashed = |on| set(hub.inner.sessions.lock().get_mut(S).unwrap(), on);
        let person = RequestCaller::Person;
        let interrupt = || hub.dispatch_interrupt_once(S, "op", "now".into(), vec![], &person);
        trashed(true);
        assert!(!interrupt());
        assert!(hub.trash_refuses_interrupt(S, "op"));
        nothing_sent(&mut rx);
        trashed(false);
        assert!(!hub.trash_refuses_interrupt(S, "op"));
        assert!(interrupt());
        assert_eq!(sent(&mut rx).text, "now");
        trashed(true);
        assert!(!hub.trash_refuses_interrupt(S, "op"), "it was sent");
    }
}

#[test]
fn a_dropped_dispatch_frees_only_its_own_slot() {
    let (hub, mut rx) = wired();
    for text in ["a", "b", "c"] {
        send(&hub, text);
    }
    hub.set_status(S, Status::Running, None);
    let first = sent(&mut rx);
    hub.clear_in_flight(S);
    let second = sent(&mut rx);
    hub.drop_dispatch(&first.ownership);
    nothing_sent(&mut rx);
    assert!(hub.session_has_in_flight_prompt(S));
    hub.drop_dispatch(&second.ownership);
    assert_eq!(sent(&mut rx).text, "c");
}

/// After a restore nobody passes the hold, and its release sends nothing either.
#[test]
fn delivery_a5_a_restored_session_sends_only_what_a_person_resumes_after_the_release() {
    let (hub, mut rx) = wired();
    let person = RequestCaller::Person;
    send(&hub, "old");
    hub.publish_delivery_hold(S, Some("restore:1".into()));
    hub.set_status(S, Status::Running, None);
    send(&hub, "new");
    let first = |interrupt| {
        let (text, id) = ("first".to_owned(), Some("first".to_owned()));
        hub.force_submit_once(S, text, vec![], id, interrupt, &person)
    };
    // It waits, so it ends no turn.
    assert_eq!(first(true), Some(false));
    hub.request_send_queued_as(S, &row_id(&hub, "new"), &person, Some("now"));
    hub.resume_for_person(S);
    hub.set_paused(S, false);
    hub.drain_now(S, &person);
    hub.schedule_wakeup_at(S, 0, "wake".into());
    poke(&hub);
    nothing_sent(&mut rx);
    assert_eq!(hub.delivery_hold(S).as_deref(), Some("restore:1"));
    assert!(hub.held_after_restore(S));

    let before = queued(&hub);
    hub.end_restore_hold(S, None);
    poke(&hub);
    hub.retry_explicit_wait(S);
    hub.retry_connected_wait(S);
    nothing_sent(&mut rx);
    assert_eq!(hub.delivery_hold(S), None);
    assert!(hub.waits_for_person(S));
    assert_eq!(queued(&hub), before);
    hub.set_paused(S, false);
    nothing_sent(&mut rx);
    hub.resume_for_person(S);
    assert_eq!(sent(&mut rx).text, before[0]);
}

/// The hold of a message that ended a turn is there again after the release.
#[test]
fn delivery_a5_an_earlier_hold_stays_after_the_release() {
    let (hub, mut rx) = wired();
    send(&hub, "old");
    hub.publish_delivery_hold(S, Some("restore:1".into()));
    hub.set_status(S, Status::Running, None);
    hub.end_restore_hold(S, Some("interrupt".into()));
    hub.resume_for_person(S);
    poke(&hub);
    nothing_sent(&mut rx);
    assert_eq!(hub.delivery_hold(S).as_deref(), Some("interrupt"));
    hub.publish_delivery_hold(S, None);
    assert_eq!(sent(&mut rx).text, "old");
}
