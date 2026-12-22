//! The readers outside the Hub give the same answers when a session has moved,
//! and an error when its transcript cannot be read.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::import::Old;
use super::{directory, open_home};
use crate::actor_ledger::Ledger;
use crate::model::Envelope;
use crate::prompt_origin::{DeliveryOrigin, PromptDispatchRecord};

use crate::store::{LegacyAdoptionOutcome, NoticeClaimRelease, NoticeDeliveryState, Store};
use crate::transcript::import::{Handover, finish};

const ID: &str = "s";
const NOTICE: &str = "session-notice:n";
const CALL: &str = "call-notice:c";

fn row(seq: u64, cmid: Option<&str>, event: Value) -> Envelope {
    Envelope {
        session_id: ID.into(),
        seq,
        event: serde_json::from_value(event).unwrap(),
        cmid: cmid.map(str::to_owned),
    }
}

fn update(seq: u64, cmid: Option<&str>, update: Value) -> Envelope {
    row(seq, cmid, json!({"kind": "update", "update": update}))
}

fn prompt(seq: u64, cmid: &str, more: Value) -> Envelope {
    let mut body = json!({"sessionUpdate": "user_message_chunk",
        "content": {"type": "text", "text": "hello"}});
    let more = more.as_object().unwrap().clone();
    body.as_object_mut().unwrap().extend(more);
    update(seq, Some(cmid), body)
}

fn answer(seq: u64, id: &str, more: Value) -> Envelope {
    let mut body = json!({"sessionUpdate": "agent_message_chunk", "messageId": id,
        "content": {"type": "text", "text": "answer"}});
    let more = more.as_object().unwrap().clone();
    body.as_object_mut().unwrap().extend(more);
    update(seq, None, body)
}

fn end(seq: u64, reason: &str) -> Envelope {
    row(
        seq,
        None,
        json!({"kind": "turn_end", "stop_reason": reason}),
    )
}

fn rows() -> Vec<Envelope> {
    let steer = json!({"_meta": {"cowboyDelivery": "current_turn"}});
    let notice = json!({"promptOrigin": {"actor": "cowboy", "source": "session_notice"}});
    vec![
        prompt(0, "first", json!({})),
        prompt(1, "steer", steer),
        update(
            2,
            None,
            json!({"sessionUpdate": "tool_call", "toolCallId": "t",
            "status": "completed", "rawOutput": "x".repeat(200_000)}),
        ),
        answer(3, "m", json!({"_cowboy": {"subagent": "child"}})),
        answer(4, "m", json!({})),
        end(5, "end_turn"),
        prompt(6, "cut", json!({})),
        prompt(7, NOTICE, notice),
        end(8, "cancelled"),
        prompt(9, CALL, json!({})),
        end(10, "end_turn"),
        prompt(11, "open", json!({})),
    ]
}

async fn fill(old: &Old) {
    old.db
        .execute_batch(
            "INSERT INTO users(id, username, password_algo, password_hash)
             VALUES ('owner','owner','fixture','fixture')",
        )
        .unwrap();
    let mut meta = crate::store::fixtures::session(ID);
    meta.owner_user_id = Some("owner".into());
    old.store.insert_session(&meta).await.unwrap();
    let next = HashMap::from([(ID.to_owned(), 12)]);
    old.store.upsert_event_batch(&rows(), &next).await.unwrap();
    let origin = DeliveryOrigin::cowboy("session_notice");
    let dispatch = PromptDispatchRecord {
        session_id: ID.into(),
        cmid: NOTICE.into(),
        origin: origin.clone(),
        trigger: origin,
        dispatched_at_ms: 1,
        undelivered_retired: false,
        dispatch_seq: 0,
    };
    old.store.record_prompt_dispatch(&dispatch).await.unwrap();
    old.db
        .execute_batch(
            "INSERT INTO managed_agent_calls (call_id, parent_session_id, request_id,
                 request_document, child_session_id, state, revision, document, document_sha256,
                 notice_finished_at_ms, notice_parent)
             VALUES ('c','s','c','{}','c','failed',1,'{}','',250,TRUE),
                    ('d','s','d','{}','d','failed',1,'{}','',250,TRUE)",
        )
        .unwrap();
}

/// Every answer, or the error of the first reader without one.
async fn answers(store: &Store) -> Vec<Result<String, String>> {
    let mut all = Vec::new();
    macro_rules! ask {
        ($($answer:expr),+ $(,)?) => {
            $(all.push(match $answer.await {
                Ok(answer) => Ok(format!("{answer:?}")),
                Err(error) => Err(format!("{error:#}")),
            });)+
        };
    }
    for cmid in ["first", "steer", "cut", NOTICE, "open", "absent"] {
        ask!(
            store.prompt_turn_evidence(ID, cmid),
            store.prompt_echoed(ID, cmid),
            store.has_peer_notice_echo(ID, cmid),
            store.startup_notice_consumed(ID, cmid),
            async {
                let found = store.automation_turn_evidence(ID, Some(cmid)).await?;
                anyhow::Ok((found.echo_seq, found.stop_reason, found.interrupted))
            },
        );
    }
    ask!(
        store.call_notice_echo_outcome(ID, CALL),
        store.call_notice_echo_outcome(ID, NOTICE),
        store.call_notice_echo_outcome(ID, "call-notice:d"),
        store.card_event_bounds(ID),
        store.card_positions(ID, 2, 9, 4),
        store.card_positions(ID, -1, 1, 32),
        store.pinned_doc_message_anchor("owner", ID, "m"),
        store.durable_session_events_after(ID, 3, 5),
        async {
            let found = store.reconcile_call_notice_echoes(200, 300).await?;
            anyhow::Ok((found.terminal_calls, found.durable_echoes))
        },
        async {
            let found = store.automation_turn_evidence(ID, None).await?;
            anyhow::Ok(found.stop_reason)
        },
    );
    all
}

#[tokio::test]
async fn the_readers_follow_a_session_to_the_ledger() {
    let old = Old::new().await;
    let home = directory();
    let ledger = Ledger::start(open_home(home.path()));
    fill(&old).await;
    let before = answers(&old.store).await;
    let text = |index: usize| before[index].as_deref().unwrap();
    assert!(text(0).contains("tool_calls: 1") && text(0).contains(r#"final_text: "answeranswer""#));
    assert!(text(10).contains("Interrupted") && text(20).contains("Open"));
    assert_eq!(
        [text(17), text(18)],
        ["true", "true"],
        "the notice and its end"
    );
    assert_eq!(
        text(before.len() - 10),
        "Echoed { echo_seq: 9, turn_completed: Some(true), superseded_by_user_turn: false }"
    );
    assert_eq!(
        text(before.len() - 9),
        "Echoed { echo_seq: 7, turn_completed: Some(false), superseded_by_user_turn: false }"
    );
    assert_eq!(text(before.len() - 8), "Absent");
    assert_eq!(text(before.len() - 7), "(Some(0), Some(11))");
    assert_eq!(text(before.len() - 6), "[3, 4, 5, 6]");
    assert_eq!(text(before.len() - 5), "[0, 1]");
    assert_eq!(text(before.len() - 4), "Some(4)");
    assert_eq!(text(before.len() - 2), "(2, 1)");
    let stranger = old.store.pinned_doc_message_anchor("other", ID, "m");
    assert_eq!(stranger.await.unwrap(), None);

    let moved = finish(&old.gate, &old.store, &ledger, ID, Handover::default(), 5).await;
    assert!(moved.unwrap().is_some());
    for answer in answers(&old.store).await {
        assert!(answer.unwrap_err().contains("transcript_unavailable"));
    }
    // An ID that was dispatched is used, whatever the transcript says.
    let used = |cmid| old.store.operation_id_used_in_history(ID, cmid);
    assert!(used(NOTICE).await.unwrap());
    assert!(used("first").await.is_err());

    old.db.execute("DELETE FROM events", []).unwrap();
    old.store
        .locate_transcripts(home.path().to_owned())
        .await
        .unwrap();
    assert_eq!(answers(&old.store).await, before);
    assert!(used("first").await.unwrap());
    assert!(!used("absent").await.unwrap());
}

#[tokio::test]
async fn a_notice_of_a_moved_session_is_adopted_and_released_by_its_transcript() {
    let old = Old::new().await;
    let home = directory();
    let ledger = Ledger::start(open_home(home.path()));
    fill(&old).await;
    let moved = finish(&old.gate, &old.store, &ledger, ID, Handover::default(), 5).await;
    assert!(moved.unwrap().is_some());
    let store = &old.store;
    let adopt = |call: &'static str| async move {
        let id = format!("call-notice:{call}");
        let adopted = store.adopt_legacy_call_notice_atomic(ID, call, &id, "command", 400);
        adopted.await.map_err(|error| format!("{error:#}"))
    };
    let state = |call: &'static str| async move {
        let row = store.call_notice_delivery(ID, call).await.unwrap()?;
        Some((row.state, row.echo_seq, row.dispatch_started_at_ms))
    };
    let release = |call: &str| NoticeClaimRelease {
        completion_id: format!("call-notice:{call}"),
        expected_stamp: Some(400),
        expected_command_id: Some("command".into()),
        expected_worker_epoch: None,
        require_worker_epoch_match: false,
        receipt_key: "teardown:command".into(),
        reconcile_only: false,
    };
    let requeue = |call: &str| {
        let released = [release(call)];
        async move {
            store
                .update_pending_requiring_claim_release(ID, &[], &[], &released)
                .await
        }
    };

    // Unreadable: nothing is written, so nothing is sent.
    for call in ["c", "d"] {
        assert!(
            adopt(call)
                .await
                .unwrap_err()
                .contains("transcript_unavailable")
        );
        assert_eq!(state(call).await, None);
    }
    old.db.execute("DELETE FROM events", []).unwrap();
    old.store
        .locate_transcripts(home.path().to_owned())
        .await
        .unwrap();
    let settled = LegacyAdoptionOutcome::SettledFromEvidence;
    assert_eq!(adopt("c").await, Ok(settled));
    let consumed = Some((NoticeDeliveryState::Consumed, Some(9), None));
    assert_eq!(state("c").await, consumed);
    assert_eq!(adopt("d").await, Ok(LegacyAdoptionOutcome::Claimed(400)));

    // The echo is in the transcript, but the notice does not know it yet.
    old.db
        .execute(
            "UPDATE managed_call_notices SET state = 'enqueued', echo_seq = NULL, reason = NULL,
                 dispatch_started_at_ms = 400, dispatch_command_id = 'command'
             WHERE call_id = 'c'",
            [],
        )
        .unwrap();
    assert!(!requeue("c").await.unwrap());
    let claimed = Some((NoticeDeliveryState::Enqueued, None, Some(400)));
    assert_eq!(state("c").await, claimed);
    assert!(requeue("d").await.unwrap());
    let released = Some((NoticeDeliveryState::Enqueued, None, None));
    assert_eq!(state("d").await, released);
}
