//! What recovery does with an unsettled notice, recorded over every
//! combination of the facts it looks at.
use super::tests::{TestController, admit_and_complete_call, insert_parent, setup_store};
use super::*;
use crate::agent_model::Event;
use crate::core::Envelope;
use crate::prompt_origin::{DeliveryOrigin, PromptDispatchRecord};
use crate::store::{NewPeerNotice, PeerNoticeKind};
use serde_json::json;
use std::collections::HashMap;
use std::fmt::Write as _;

const ECHO_SEQ: u64 = 7;
const STAMP: i64 = 5_000;

pub(super) fn user_chunk(parent: &str, seq: u64, cmid: &str) -> Envelope {
    Envelope {
        session_id: parent.into(),
        seq,
        cmid: Some(cmid.into()),
        event: Event::Update {
            update: json!({"sessionUpdate": "user_message_chunk"}),
        },
    }
}

fn turn_end(parent: &str, seq: u64, stop_reason: &str) -> Envelope {
    Envelope {
        session_id: parent.into(),
        seq,
        cmid: None,
        event: Event::TurnEnd {
            stop_reason: stop_reason.into(),
            usage: None,
        },
    }
}

fn evidence(name: &str, parent: &str, cmid: &str) -> Vec<Envelope> {
    let echo = user_chunk(parent, ECHO_SEQ, cmid);
    match name {
        "absent" => Vec::new(),
        "open" => vec![echo],
        "completed" => vec![echo, turn_end(parent, ECHO_SEQ + 1, "end_turn")],
        "failed" => vec![echo, turn_end(parent, ECHO_SEQ + 1, "cancelled")],
        "superseded" => vec![echo, user_chunk(parent, ECHO_SEQ + 1, "typed-by-owner")],
        other => unreachable!("{other}"),
    }
}

/// Bring a fresh `enqueued` notice into the state of the case.
pub(super) async fn bring_to(store: &Store, parent: &str, cmid: &str, state: &str) {
    match state {
        "enqueued" => {}
        "claimed" | "owned" => {
            assert!(matches!(
                store
                    .begin_call_notice_dispatch(parent, cmid, "cmd-1", STAMP)
                    .await
                    .unwrap(),
                DispatchClaim::Claimed(_)
            ));
        }
        "accepted" => {
            store
                .mark_call_notice_accepted(parent, cmid, 3, STAMP)
                .await
                .unwrap();
        }
        "unknown" => {
            store
                .mark_call_notice_unknown(parent, cmid, "turn_unconfirmed", None, STAMP)
                .await
                .unwrap();
        }
        other => unreachable!("{other}"),
    }
}

pub(super) fn queue_row(cmid: &str, origin: &DeliveryOrigin) -> crate::core::QueuedMessage {
    serde_json::from_value(json!({
        "id": format!("row-{}", uuid::Uuid::new_v4()), "text": "notice", "cmid": cmid,
        "origin": origin, "initiator": origin,
    }))
    .unwrap()
}

pub(super) fn queued(hub: &Hub, parent: &str, cmid: &str) -> usize {
    hub.queue_and_drafts(parent, |_| true)
        .map_or(0, |(rows, _)| {
            rows.iter()
                .filter(|row| row.cmid.as_deref() == Some(cmid))
                .count()
        })
}

/// `state/reason@echo` of a notice.
pub(super) async fn stored(store: &Store, parent: &str, cmid: &str) -> String {
    let row = store
        .call_notice_by_parent_completion_id(parent, cmid)
        .await
        .unwrap()
        .unwrap();
    format!(
        "{:?}/{}@{}",
        row.state,
        row.reason.as_deref().unwrap_or("-"),
        row.echo_seq
            .map_or_else(|| "-".to_owned(), |seq| seq.to_string()),
    )
}

/// Compare with the record, and show the whole answer when it differs.
fn assert_recorded(actual: &str, recorded: &str) {
    assert!(
        actual.trim() == recorded.trim(),
        "recovery decides otherwise than recorded; it now answers:\n{actual}"
    );
}

/// The rows of its transcript, its state, its parent and its queue copy.
pub(super) type CallCase = (&'static str, &'static str, &'static str, &'static str);

pub(super) fn call_ids(index: usize) -> (String, String) {
    (
        format!("parent-{index}"),
        format!("{CALL_NOTICE_PREFIX}call-{index}"),
    )
}

pub(super) async fn call_cases(store: &Store) -> Vec<CallCase> {
    let mut cases = Vec::new();
    for evidence in ["absent", "open", "completed", "failed", "superseded"] {
        for state in ["enqueued", "claimed", "owned", "accepted", "unknown"] {
            for parent in ["exited", "busy", "closing"] {
                for copy in ["queued", "missing"] {
                    cases.push((evidence, state, parent, copy));
                }
            }
        }
    }
    for (index, (events, state, _, copy)) in cases.iter().enumerate() {
        let (parent, cmid) = call_ids(index);
        insert_parent(store, &parent, "exited").await;
        // The events come first, so that no live projection settles the row.
        let events = evidence(events, &parent, &cmid);
        if !events.is_empty() {
            store
                .upsert_event_batch(&events, &HashMap::new())
                .await
                .unwrap();
        }
        admit_and_complete_call(store, &parent, &format!("call-{index}"), 1_000).await;
        bring_to(store, &parent, &cmid, state).await;
        if *copy == "queued" {
            let row = queue_row(&cmid, &own("managed_call"));
            store.update_pending(&parent, &[row], &[]).await.unwrap();
        }
    }
    cases
}

pub(super) fn set_parent(hub: &Hub, parent: &str, status: &str) {
    match status {
        "busy" => hub.set_status(parent, Status::Busy, None),
        "closing" => hub.set_closing(parent, true),
        _ => hub.set_status(parent, Status::Exited, None),
    }
}

/// What was recorded for each case, by the names in the case.
pub(super) fn recorded(table: &str) -> HashMap<&str, &str> {
    table
        .lines()
        .filter_map(|line| line.split_once(": "))
        .collect()
}

#[tokio::test]
async fn recovery_of_a_call_notice_decides_as_recorded() {
    let (store, root) = setup_store("recorded-calls").await;
    let cases = call_cases(&store).await;
    let mut ctrl = TestController::start(&store).await;
    let mut actual = String::new();
    for (index, (events, state, status, copy)) in cases.iter().enumerate() {
        let (parent, cmid) = call_ids(index);
        set_parent(&ctrl.hub, &parent, status);
        if *state == "owned" {
            ctrl.hub
                .record_notice_claim(&parent, &cmid, STAMP, "cmd-1".into());
        }
        let notice = store
            .call_notice_by_parent_completion_id(&parent, &cmid)
            .await
            .unwrap()
            .unwrap();
        let retry = reconcile_one_notice(&ctrl.hub, &store, notice).await;
        let mut sent = 0;
        while ctrl.dispatch_rx.try_recv().is_ok() {
            sent += 1;
        }
        writeln!(
            actual,
            "{events} {state} {status} {copy}: {} queue={} sent={sent} retry={retry}",
            stored(&store, &parent, &cmid).await,
            queued(&ctrl.hub, &parent, &cmid),
        )
        .unwrap();
    }
    ctrl.stop().await;
    let _ = std::fs::remove_dir_all(&root);
    assert_recorded(&actual, CALL_NOTICES);
}

/// This service sent it.
pub(super) fn own(source: &str) -> DeliveryOrigin {
    DeliveryOrigin::cowboy(source)
}

pub(super) async fn dispatched(store: &Store, parent: &str, cmid: &str, origin: DeliveryOrigin) {
    store
        .record_prompt_dispatch(&PromptDispatchRecord {
            session_id: parent.into(),
            cmid: cmid.into(),
            origin: origin.clone(),
            trigger: origin,
            dispatched_at_ms: 1,
            undelivered_retired: false,
            dispatch_seq: 0,
        })
        .await
        .unwrap();
}

async fn in_flight(store: &Store, parent: &str, cmid: &str) {
    let ours = own("session_notice");
    store
        .put_setting(
            &crate::store::in_flight_prompts::persisted_in_flight_key(parent),
            &json!({"prompts": [{"command_id": "cmd-1", "prompt": {
                "session_id": parent, "turn_id": "turn-1", "cmid": cmid,
                "content": [], "origin": ours, "initiator": ours, "model": null,
            }}], "seen_receipts": []}),
        )
        .await
        .unwrap();
}

async fn peer_notice(store: &Store, parent: &str, cmid: &str, kind: PeerNoticeKind) {
    let notice = NewPeerNotice {
        completion_id: cmid.into(),
        parent_session_id: parent.into(),
        notice_kind: kind,
        membership_available: true,
        member_keys: vec!["member".into()],
        startup_failure_json: None,
        clear_generation: 0,
        notice_text: "notice".into(),
        now_ms: 1_000,
    };
    if kind == PeerNoticeKind::Reminder {
        store
            .insert_peer_reminder_notice(&notice, None)
            .await
            .unwrap();
    } else {
        store
            .commit_peer_notice_and_retire_watches(&notice, &[], None)
            .await
            .unwrap();
    }
}

/// The kind of notice, its dispatch, the prompt in flight and its queue copy.
pub(super) type PeerCase = (&'static str, &'static str, &'static str, &'static str);

pub(super) fn peer_ids(index: usize, kind: &str) -> (String, String) {
    let end = if kind == "reminder" { ":r1" } else { "" };
    (
        format!("parent-{index}"),
        format!("session-notice:target-{index}:brief{end}"),
    )
}

pub(super) async fn peer_cases(store: &Store, dispatches: &[&'static str]) -> Vec<PeerCase> {
    let ours = own("session_notice");
    let client = DeliveryOrigin::peer("someone");
    let mut cases = Vec::new();
    for kind in ["single", "reminder"] {
        for dispatch in dispatches {
            for flight in ["landed", "flying"] {
                for copy in ["missing", "ours", "client", "both"] {
                    cases.push((kind, *dispatch, flight, copy));
                }
            }
        }
    }
    for (index, (kind, dispatch, flight, copy)) in cases.iter().enumerate() {
        let (parent, cmid) = peer_ids(index, kind);
        insert_parent(store, &parent, "exited").await;
        let notice_kind = if *kind == "reminder" {
            PeerNoticeKind::Reminder
        } else {
            PeerNoticeKind::Single
        };
        peer_notice(store, &parent, &cmid, notice_kind).await;
        match *dispatch {
            "sent" | "returned" => dispatched(store, &parent, &cmid, ours.clone()).await,
            "client" => dispatched(store, &parent, &cmid, client.clone()).await,
            _ => {}
        }
        let queue: Vec<_> = match *copy {
            "ours" => vec![queue_row(&cmid, &ours)],
            "client" => vec![queue_row(&cmid, &client)],
            "both" => vec![queue_row(&cmid, &client), queue_row(&cmid, &ours)],
            _ => Vec::new(),
        };
        let retired = (*dispatch == "returned").then(|| cmid.clone());
        store
            .update_pending_with_notice_ops(&parent, &queue, &[], &[], &[], retired.as_slice())
            .await
            .unwrap();
        if *flight == "flying" {
            in_flight(store, &parent, &cmid).await;
        }
    }
    cases
}

#[tokio::test]
async fn recovery_of_an_unclaimed_peer_notice_decides_as_recorded() {
    let (store, root) = setup_store("recorded-peers").await;
    let cases = peer_cases(&store, &["never", "sent", "returned", "client"]).await;

    let ctrl = TestController::start(&store).await;
    let mut actual = String::new();
    for (index, (kind, dispatch, flight, copy)) in cases.iter().enumerate() {
        let (parent, cmid) = peer_ids(index, kind);
        // Paused, so that a woken copy stays in the queue and can be counted.
        ctrl.hub.set_paused(&parent, true);
        let notice = store
            .call_notice_by_parent_completion_id(&parent, &cmid)
            .await
            .unwrap()
            .unwrap();
        let retry = reconcile_one_notice(&ctrl.hub, &store, notice).await;
        let row = store.peer_notice(&parent, &cmid).await.unwrap().unwrap();
        let fresh = row.ledger.delivery_cmid.unwrap_or_default();
        writeln!(
            actual,
            "{kind} {dispatch} {flight} {copy}: {:?}/{} old={} new={} retry={retry}",
            row.ledger.state,
            row.ledger.reason.as_deref().unwrap_or("-"),
            queued(&ctrl.hub, &parent, &cmid),
            if fresh.is_empty() {
                "-".to_owned()
            } else {
                queued(&ctrl.hub, &parent, &fresh).to_string()
            },
        )
        .unwrap();
    }
    ctrl.stop().await;
    let _ = std::fs::remove_dir_all(&root);
    assert_recorded(&actual, PEER_NOTICES);
}

pub(super) const CALL_NOTICES: &str = r"
absent enqueued exited queued: Enqueued/-@- queue=0 sent=1 retry=false
absent enqueued exited missing: Enqueued/-@- queue=0 sent=1 retry=false
absent enqueued busy queued: Enqueued/-@- queue=1 sent=0 retry=false
absent enqueued busy missing: Enqueued/-@- queue=1 sent=0 retry=false
absent enqueued closing queued: Unknown/parent_unavailable@- queue=1 sent=0 retry=false
absent enqueued closing missing: Unknown/parent_unavailable@- queue=0 sent=0 retry=false
absent claimed exited queued: Unknown/dispatch_unconfirmed@- queue=0 sent=0 retry=false
absent claimed exited missing: Unknown/dispatch_unconfirmed@- queue=0 sent=0 retry=false
absent claimed busy queued: Unknown/dispatch_unconfirmed@- queue=0 sent=0 retry=false
absent claimed busy missing: Unknown/dispatch_unconfirmed@- queue=0 sent=0 retry=false
absent claimed closing queued: Unknown/dispatch_unconfirmed@- queue=0 sent=0 retry=false
absent claimed closing missing: Unknown/dispatch_unconfirmed@- queue=0 sent=0 retry=false
absent owned exited queued: Enqueued/-@- queue=1 sent=0 retry=false
absent owned exited missing: Enqueued/-@- queue=0 sent=0 retry=false
absent owned busy queued: Enqueued/-@- queue=1 sent=0 retry=false
absent owned busy missing: Enqueued/-@- queue=0 sent=0 retry=false
absent owned closing queued: Enqueued/-@- queue=1 sent=0 retry=false
absent owned closing missing: Enqueued/-@- queue=0 sent=0 retry=false
absent accepted exited queued: Unknown/transcript_cleared@3 queue=1 sent=0 retry=false
absent accepted exited missing: Unknown/transcript_cleared@3 queue=0 sent=0 retry=false
absent accepted busy queued: Unknown/transcript_cleared@3 queue=1 sent=0 retry=false
absent accepted busy missing: Unknown/transcript_cleared@3 queue=0 sent=0 retry=false
absent accepted closing queued: Unknown/transcript_cleared@3 queue=1 sent=0 retry=false
absent accepted closing missing: Unknown/transcript_cleared@3 queue=0 sent=0 retry=false
absent unknown exited queued: Unknown/turn_unconfirmed@- queue=0 sent=0 retry=false
absent unknown exited missing: Unknown/turn_unconfirmed@- queue=0 sent=0 retry=false
absent unknown busy queued: Unknown/turn_unconfirmed@- queue=0 sent=0 retry=false
absent unknown busy missing: Unknown/turn_unconfirmed@- queue=0 sent=0 retry=false
absent unknown closing queued: Unknown/turn_unconfirmed@- queue=0 sent=0 retry=false
absent unknown closing missing: Unknown/turn_unconfirmed@- queue=0 sent=0 retry=false
open enqueued exited queued: Unknown/turn_unconfirmed@7 queue=0 sent=0 retry=false
open enqueued exited missing: Unknown/turn_unconfirmed@7 queue=0 sent=0 retry=false
open enqueued busy queued: Accepted/-@7 queue=0 sent=0 retry=false
open enqueued busy missing: Accepted/-@7 queue=0 sent=0 retry=false
open enqueued closing queued: Unknown/turn_unconfirmed@7 queue=0 sent=0 retry=false
open enqueued closing missing: Unknown/turn_unconfirmed@7 queue=0 sent=0 retry=false
open claimed exited queued: Unknown/turn_unconfirmed@7 queue=0 sent=0 retry=false
open claimed exited missing: Unknown/turn_unconfirmed@7 queue=0 sent=0 retry=false
open claimed busy queued: Accepted/-@7 queue=0 sent=0 retry=false
open claimed busy missing: Accepted/-@7 queue=0 sent=0 retry=false
open claimed closing queued: Unknown/turn_unconfirmed@7 queue=0 sent=0 retry=false
open claimed closing missing: Unknown/turn_unconfirmed@7 queue=0 sent=0 retry=false
open owned exited queued: Unknown/turn_unconfirmed@7 queue=0 sent=0 retry=false
open owned exited missing: Unknown/turn_unconfirmed@7 queue=0 sent=0 retry=false
open owned busy queued: Accepted/-@7 queue=0 sent=0 retry=false
open owned busy missing: Accepted/-@7 queue=0 sent=0 retry=false
open owned closing queued: Unknown/turn_unconfirmed@7 queue=0 sent=0 retry=false
open owned closing missing: Unknown/turn_unconfirmed@7 queue=0 sent=0 retry=false
open accepted exited queued: Unknown/turn_unconfirmed@3 queue=0 sent=0 retry=false
open accepted exited missing: Unknown/turn_unconfirmed@3 queue=0 sent=0 retry=false
open accepted busy queued: Accepted/-@3 queue=1 sent=0 retry=true
open accepted busy missing: Accepted/-@3 queue=0 sent=0 retry=true
open accepted closing queued: Unknown/turn_unconfirmed@3 queue=0 sent=0 retry=false
open accepted closing missing: Unknown/turn_unconfirmed@3 queue=0 sent=0 retry=false
open unknown exited queued: Unknown/turn_unconfirmed@- queue=0 sent=0 retry=false
open unknown exited missing: Unknown/turn_unconfirmed@- queue=0 sent=0 retry=false
open unknown busy queued: Unknown/turn_unconfirmed@- queue=0 sent=0 retry=false
open unknown busy missing: Unknown/turn_unconfirmed@- queue=0 sent=0 retry=false
open unknown closing queued: Unknown/turn_unconfirmed@- queue=0 sent=0 retry=false
open unknown closing missing: Unknown/turn_unconfirmed@- queue=0 sent=0 retry=false
completed enqueued exited queued: Consumed/turn_completed@7 queue=0 sent=0 retry=false
completed enqueued exited missing: Consumed/turn_completed@7 queue=0 sent=0 retry=false
completed enqueued busy queued: Consumed/turn_completed@7 queue=0 sent=0 retry=false
completed enqueued busy missing: Consumed/turn_completed@7 queue=0 sent=0 retry=false
completed enqueued closing queued: Consumed/turn_completed@7 queue=0 sent=0 retry=false
completed enqueued closing missing: Consumed/turn_completed@7 queue=0 sent=0 retry=false
completed claimed exited queued: Consumed/turn_completed@7 queue=0 sent=0 retry=false
completed claimed exited missing: Consumed/turn_completed@7 queue=0 sent=0 retry=false
completed claimed busy queued: Consumed/turn_completed@7 queue=0 sent=0 retry=false
completed claimed busy missing: Consumed/turn_completed@7 queue=0 sent=0 retry=false
completed claimed closing queued: Consumed/turn_completed@7 queue=0 sent=0 retry=false
completed claimed closing missing: Consumed/turn_completed@7 queue=0 sent=0 retry=false
completed owned exited queued: Consumed/turn_completed@7 queue=0 sent=0 retry=false
completed owned exited missing: Consumed/turn_completed@7 queue=0 sent=0 retry=false
completed owned busy queued: Consumed/turn_completed@7 queue=0 sent=0 retry=false
completed owned busy missing: Consumed/turn_completed@7 queue=0 sent=0 retry=false
completed owned closing queued: Consumed/turn_completed@7 queue=0 sent=0 retry=false
completed owned closing missing: Consumed/turn_completed@7 queue=0 sent=0 retry=false
completed accepted exited queued: Consumed/turn_completed@3 queue=0 sent=0 retry=false
completed accepted exited missing: Consumed/turn_completed@3 queue=0 sent=0 retry=false
completed accepted busy queued: Consumed/turn_completed@3 queue=0 sent=0 retry=false
completed accepted busy missing: Consumed/turn_completed@3 queue=0 sent=0 retry=false
completed accepted closing queued: Consumed/turn_completed@3 queue=0 sent=0 retry=false
completed accepted closing missing: Consumed/turn_completed@3 queue=0 sent=0 retry=false
completed unknown exited queued: Consumed/turn_completed@7 queue=0 sent=0 retry=false
completed unknown exited missing: Consumed/turn_completed@7 queue=0 sent=0 retry=false
completed unknown busy queued: Consumed/turn_completed@7 queue=0 sent=0 retry=false
completed unknown busy missing: Consumed/turn_completed@7 queue=0 sent=0 retry=false
completed unknown closing queued: Consumed/turn_completed@7 queue=0 sent=0 retry=false
completed unknown closing missing: Consumed/turn_completed@7 queue=0 sent=0 retry=false
failed enqueued exited queued: Unknown/turn_not_completed@7 queue=0 sent=0 retry=false
failed enqueued exited missing: Unknown/turn_not_completed@7 queue=0 sent=0 retry=false
failed enqueued busy queued: Unknown/turn_not_completed@7 queue=0 sent=0 retry=false
failed enqueued busy missing: Unknown/turn_not_completed@7 queue=0 sent=0 retry=false
failed enqueued closing queued: Unknown/turn_not_completed@7 queue=0 sent=0 retry=false
failed enqueued closing missing: Unknown/turn_not_completed@7 queue=0 sent=0 retry=false
failed claimed exited queued: Unknown/turn_not_completed@7 queue=0 sent=0 retry=false
failed claimed exited missing: Unknown/turn_not_completed@7 queue=0 sent=0 retry=false
failed claimed busy queued: Unknown/turn_not_completed@7 queue=0 sent=0 retry=false
failed claimed busy missing: Unknown/turn_not_completed@7 queue=0 sent=0 retry=false
failed claimed closing queued: Unknown/turn_not_completed@7 queue=0 sent=0 retry=false
failed claimed closing missing: Unknown/turn_not_completed@7 queue=0 sent=0 retry=false
failed owned exited queued: Unknown/turn_not_completed@7 queue=0 sent=0 retry=false
failed owned exited missing: Unknown/turn_not_completed@7 queue=0 sent=0 retry=false
failed owned busy queued: Unknown/turn_not_completed@7 queue=0 sent=0 retry=false
failed owned busy missing: Unknown/turn_not_completed@7 queue=0 sent=0 retry=false
failed owned closing queued: Unknown/turn_not_completed@7 queue=0 sent=0 retry=false
failed owned closing missing: Unknown/turn_not_completed@7 queue=0 sent=0 retry=false
failed accepted exited queued: Unknown/turn_not_completed@3 queue=0 sent=0 retry=false
failed accepted exited missing: Unknown/turn_not_completed@3 queue=0 sent=0 retry=false
failed accepted busy queued: Unknown/turn_not_completed@3 queue=0 sent=0 retry=false
failed accepted busy missing: Unknown/turn_not_completed@3 queue=0 sent=0 retry=false
failed accepted closing queued: Unknown/turn_not_completed@3 queue=0 sent=0 retry=false
failed accepted closing missing: Unknown/turn_not_completed@3 queue=0 sent=0 retry=false
failed unknown exited queued: Unknown/turn_unconfirmed@- queue=0 sent=0 retry=false
failed unknown exited missing: Unknown/turn_unconfirmed@- queue=0 sent=0 retry=false
failed unknown busy queued: Unknown/turn_unconfirmed@- queue=0 sent=0 retry=false
failed unknown busy missing: Unknown/turn_unconfirmed@- queue=0 sent=0 retry=false
failed unknown closing queued: Unknown/turn_unconfirmed@- queue=0 sent=0 retry=false
failed unknown closing missing: Unknown/turn_unconfirmed@- queue=0 sent=0 retry=false
superseded enqueued exited queued: Unknown/superseded_by_user_turn@7 queue=0 sent=0 retry=false
superseded enqueued exited missing: Unknown/superseded_by_user_turn@7 queue=0 sent=0 retry=false
superseded enqueued busy queued: Unknown/superseded_by_user_turn@7 queue=0 sent=0 retry=false
superseded enqueued busy missing: Unknown/superseded_by_user_turn@7 queue=0 sent=0 retry=false
superseded enqueued closing queued: Unknown/superseded_by_user_turn@7 queue=0 sent=0 retry=false
superseded enqueued closing missing: Unknown/superseded_by_user_turn@7 queue=0 sent=0 retry=false
superseded claimed exited queued: Unknown/superseded_by_user_turn@7 queue=0 sent=0 retry=false
superseded claimed exited missing: Unknown/superseded_by_user_turn@7 queue=0 sent=0 retry=false
superseded claimed busy queued: Unknown/superseded_by_user_turn@7 queue=0 sent=0 retry=false
superseded claimed busy missing: Unknown/superseded_by_user_turn@7 queue=0 sent=0 retry=false
superseded claimed closing queued: Unknown/superseded_by_user_turn@7 queue=0 sent=0 retry=false
superseded claimed closing missing: Unknown/superseded_by_user_turn@7 queue=0 sent=0 retry=false
superseded owned exited queued: Unknown/superseded_by_user_turn@7 queue=0 sent=0 retry=false
superseded owned exited missing: Unknown/superseded_by_user_turn@7 queue=0 sent=0 retry=false
superseded owned busy queued: Unknown/superseded_by_user_turn@7 queue=0 sent=0 retry=false
superseded owned busy missing: Unknown/superseded_by_user_turn@7 queue=0 sent=0 retry=false
superseded owned closing queued: Unknown/superseded_by_user_turn@7 queue=0 sent=0 retry=false
superseded owned closing missing: Unknown/superseded_by_user_turn@7 queue=0 sent=0 retry=false
superseded accepted exited queued: Unknown/superseded_by_user_turn@3 queue=0 sent=0 retry=false
superseded accepted exited missing: Unknown/superseded_by_user_turn@3 queue=0 sent=0 retry=false
superseded accepted busy queued: Unknown/superseded_by_user_turn@3 queue=0 sent=0 retry=false
superseded accepted busy missing: Unknown/superseded_by_user_turn@3 queue=0 sent=0 retry=false
superseded accepted closing queued: Unknown/superseded_by_user_turn@3 queue=0 sent=0 retry=false
superseded accepted closing missing: Unknown/superseded_by_user_turn@3 queue=0 sent=0 retry=false
superseded unknown exited queued: Unknown/turn_unconfirmed@- queue=0 sent=0 retry=false
superseded unknown exited missing: Unknown/turn_unconfirmed@- queue=0 sent=0 retry=false
superseded unknown busy queued: Unknown/turn_unconfirmed@- queue=0 sent=0 retry=false
superseded unknown busy missing: Unknown/turn_unconfirmed@- queue=0 sent=0 retry=false
superseded unknown closing queued: Unknown/turn_unconfirmed@- queue=0 sent=0 retry=false
superseded unknown closing missing: Unknown/turn_unconfirmed@- queue=0 sent=0 retry=false
";

pub(super) const PEER_NOTICES: &str = r"
single never landed missing: Enqueued/- old=1 new=- retry=false
single never landed ours: Enqueued/- old=1 new=- retry=false
single never landed client: Enqueued/- old=1 new=1 retry=false
single never landed both: Enqueued/- old=1 new=1 retry=false
single never flying missing: Enqueued/- old=0 new=- retry=false
single never flying ours: Enqueued/- old=1 new=- retry=false
single never flying client: Enqueued/- old=1 new=1 retry=false
single never flying both: Enqueued/- old=1 new=1 retry=false
single sent landed missing: Unknown/dispatch_unconfirmed old=0 new=- retry=false
single sent landed ours: Enqueued/- old=1 new=- retry=false
single sent landed client: Enqueued/- old=1 new=1 retry=false
single sent landed both: Enqueued/- old=1 new=1 retry=false
single sent flying missing: Enqueued/- old=0 new=- retry=false
single sent flying ours: Enqueued/- old=1 new=- retry=false
single sent flying client: Enqueued/- old=1 new=1 retry=false
single sent flying both: Enqueued/- old=1 new=1 retry=false
single returned landed missing: Unknown/undelivered_retired old=0 new=- retry=false
single returned landed ours: Enqueued/- old=1 new=- retry=false
single returned landed client: Enqueued/- old=1 new=1 retry=false
single returned landed both: Enqueued/- old=1 new=1 retry=false
single returned flying missing: Enqueued/- old=0 new=- retry=false
single returned flying ours: Enqueued/- old=1 new=- retry=false
single returned flying client: Enqueued/- old=1 new=1 retry=false
single returned flying both: Enqueued/- old=1 new=1 retry=false
single client landed missing: Enqueued/- old=0 new=1 retry=false
single client landed ours: Enqueued/- old=0 new=1 retry=false
single client landed client: Enqueued/- old=1 new=1 retry=false
single client landed both: Enqueued/- old=1 new=1 retry=false
single client flying missing: Enqueued/- old=0 new=1 retry=false
single client flying ours: Enqueued/- old=0 new=1 retry=false
single client flying client: Enqueued/- old=1 new=1 retry=false
single client flying both: Enqueued/- old=1 new=1 retry=false
reminder never landed missing: Unknown/withdrawn old=0 new=- retry=false
reminder never landed ours: Enqueued/- old=1 new=- retry=false
reminder never landed client: Enqueued/- old=1 new=1 retry=false
reminder never landed both: Enqueued/- old=1 new=1 retry=false
reminder never flying missing: Enqueued/- old=0 new=- retry=false
reminder never flying ours: Enqueued/- old=1 new=- retry=false
reminder never flying client: Enqueued/- old=1 new=1 retry=false
reminder never flying both: Enqueued/- old=1 new=1 retry=false
reminder sent landed missing: Unknown/dispatch_unconfirmed old=0 new=- retry=false
reminder sent landed ours: Enqueued/- old=1 new=- retry=false
reminder sent landed client: Enqueued/- old=1 new=1 retry=false
reminder sent landed both: Enqueued/- old=1 new=1 retry=false
reminder sent flying missing: Enqueued/- old=0 new=- retry=false
reminder sent flying ours: Enqueued/- old=1 new=- retry=false
reminder sent flying client: Enqueued/- old=1 new=1 retry=false
reminder sent flying both: Enqueued/- old=1 new=1 retry=false
reminder returned landed missing: Unknown/undelivered_retired old=0 new=- retry=false
reminder returned landed ours: Enqueued/- old=1 new=- retry=false
reminder returned landed client: Enqueued/- old=1 new=1 retry=false
reminder returned landed both: Enqueued/- old=1 new=1 retry=false
reminder returned flying missing: Enqueued/- old=0 new=- retry=false
reminder returned flying ours: Enqueued/- old=1 new=- retry=false
reminder returned flying client: Enqueued/- old=1 new=1 retry=false
reminder returned flying both: Enqueued/- old=1 new=1 retry=false
reminder client landed missing: Enqueued/- old=0 new=1 retry=false
reminder client landed ours: Enqueued/- old=0 new=1 retry=false
reminder client landed client: Enqueued/- old=1 new=1 retry=false
reminder client landed both: Enqueued/- old=1 new=1 retry=false
reminder client flying missing: Enqueued/- old=0 new=1 retry=false
reminder client flying ours: Enqueued/- old=0 new=1 retry=false
reminder client flying client: Enqueued/- old=1 new=1 retry=false
reminder client flying both: Enqueued/- old=1 new=1 retry=false
";
