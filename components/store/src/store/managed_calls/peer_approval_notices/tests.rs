use super::*;
use crate::agent_model::Event;
use crate::model::Envelope;
use crate::prompt_origin::PromptDispatchRecord;
use crate::store::fixtures::session;
use crate::store::{DispatchClaim, PeerWatchKey as Key};
use std::collections::HashMap;

async fn open(url: &str) -> (Store, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect(url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    (store, dir)
}

fn notice(id: &str, kind: PeerNoticeKind) -> NewPeerNotice {
    NewPeerNotice {
        completion_id: format!("{PEER_NOTICE_PREFIX}{id}"),
        parent_session_id: "sender".into(),
        notice_kind: kind,
        membership_available: kind != PeerNoticeKind::SignalDigest,
        member_keys: if kind == PeerNoticeKind::SignalDigest {
            Vec::new()
        } else {
            vec!["target:p".into()]
        },
        startup_failure_json: None,
        clear_generation: 0,
        notice_text: format!("notice {id}"),
        now_ms: 1_000,
    }
}

fn queued(cmid: &str) -> QueuedMessage {
    serde_json::from_value(serde_json::json!({
        "id": format!("row-{cmid}"),
        "text": "notice",
        "cmid": cmid,
        "origin": {"kind": "cowboy", "source": "session_notice"},
    }))
    .unwrap()
}

async fn echo(store: &Store, seq: u64, cmid: &str) {
    echo_with(store, seq, cmid, serde_json::Value::Null).await;
}

async fn echo_with(store: &Store, seq: u64, cmid: &str, prompt_origin: serde_json::Value) {
    let mut update = serde_json::json!({"sessionUpdate": "user_message_chunk"});
    if !prompt_origin.is_null() {
        update["promptOrigin"] = prompt_origin;
    }
    let envelope = Envelope {
        session_id: "sender".into(),
        seq,
        event: Event::Update { update },
        cmid: Some(cmid.into()),
    };
    store
        .upsert_event_batch(&[envelope], &HashMap::new())
        .await
        .unwrap();
}

async fn dispatch(store: &Store, cmid: &str, origin: DeliveryOrigin) {
    store
        .record_prompt_dispatch(&PromptDispatchRecord {
            session_id: "sender".into(),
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

async fn state(store: &Store, cmid: &str) -> NoticeDeliveryState {
    store
        .peer_notice("sender", cmid)
        .await
        .unwrap()
        .unwrap()
        .ledger
        .state
}

#[allow(clippy::too_many_lines)] // One ledger walk-through per backend.
async fn commit_and_withdraw(store: &Store) {
    let watch = crate::store::agent_api_operations::peer_watches::PeerWatch {
        sender: "sender".into(),
        target: "target".into(),
        prompt: "p".into(),
        owner: None,
        kind: "submit".into(),
        started_at_ms: 1,
        generation: "g".into(),
        sender_created_at_ms: None,
        target_created_at_ms: None,
        terminal: None,
        reminders: "[]".into(),
    };
    store.insert_peer_watch(&watch).await.unwrap();
    let single = notice("target:p", PeerNoticeKind::Single);
    let row = queued(&single.completion_id);
    let key = Key {
        sender: "sender".into(),
        target: "target".into(),
        prompt: "p".into(),
        generation: "g".into(),
    };
    let pending = PendingSnapshot {
        queue: std::slice::from_ref(&row),
        drafts: &[],
    };
    rejects_unsafe_watch_retirement(store, &single, &key).await;
    assert_eq!(
        store
            .commit_peer_notice_and_retire_watches(
                &single,
                std::slice::from_ref(&key),
                Some(pending)
            )
            .await
            .unwrap(),
        PeerNoticeCommit::Inserted
    );
    assert!(
        !store
            .peer_watch_exists("sender", "target", "p", "g")
            .await
            .unwrap()
    );
    assert_eq!(
        store
            .commit_peer_notice_and_retire_watches(&single, &[key], Some(pending))
            .await
            .unwrap(),
        PeerNoticeCommit::AlreadyExists
    );
    let reminder = notice("target:p:r1", PeerNoticeKind::Reminder);
    assert_eq!(
        store
            .insert_peer_reminder_notice(&reminder, None)
            .await
            .unwrap(),
        PeerNoticeCommit::Inserted
    );
    let digest = notice("signal-digest:0001", PeerNoticeKind::SignalDigest);
    assert_eq!(
        store
            .insert_signal_digest_notice(&digest, None)
            .await
            .unwrap(),
        PeerNoticeCommit::Inserted
    );
    let empty = PendingSnapshot {
        queue: &[],
        drafts: &[],
    };
    assert!(
        store
            .withdraw_unclaimed_peer_reminder("sender", &reminder.completion_id, empty, 2_000)
            .await
            .unwrap()
    );
    let withdrawn = store
        .peer_notice("sender", &reminder.completion_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(withdrawn.ledger.state, NoticeDeliveryState::Unknown);
    assert_eq!(withdrawn.ledger.reason.as_deref(), Some("withdrawn"));
    // A claimed reminder is never withdrawn.
    let claimed = notice("target:p:r2", PeerNoticeKind::Reminder);
    store
        .insert_peer_reminder_notice(&claimed, None)
        .await
        .unwrap();
    assert!(matches!(
        store
            .begin_call_notice_dispatch("sender", &claimed.completion_id, "cmd", 3_000)
            .await
            .unwrap(),
        DispatchClaim::Claimed(_)
    ));
    assert!(
        !store
            .withdraw_unclaimed_peer_reminder("sender", &claimed.completion_id, empty, 3_000)
            .await
            .unwrap()
    );
    let page = store.unsettled_peer_notices_page(None, 10).await.unwrap();
    let ids: Vec<_> = page
        .iter()
        .map(|row| row.ledger.completion_id.as_str())
        .collect();
    assert_eq!(ids.len(), 3);
    assert!(!ids.contains(&reminder.completion_id.as_str()));
    let digest_row = page
        .iter()
        .find(|row| row.notice_kind == PeerNoticeKind::SignalDigest)
        .unwrap();
    assert!(!digest_row.membership_available);
}

/// Watch retirement needs the trusted queue copy and only the recipient's
/// own watches; every refusal leaves the ledger and the watch untouched.
async fn rejects_unsafe_watch_retirement(store: &Store, single: &NewPeerNotice, key: &Key) {
    let watches = std::slice::from_ref(key);
    assert!(
        store
            .commit_peer_notice_and_retire_watches(single, watches, None)
            .await
            .is_err()
    );
    let mut untrusted = queued(&single.completion_id);
    untrusted.origin = Some(DeliveryOrigin::Owner);
    let snapshot = PendingSnapshot {
        queue: std::slice::from_ref(&untrusted),
        drafts: &[],
    };
    assert!(
        store
            .commit_peer_notice_and_retire_watches(single, watches, Some(snapshot))
            .await
            .is_err()
    );
    let other = queued("session-notice:other");
    let snapshot = PendingSnapshot {
        queue: std::slice::from_ref(&other),
        drafts: &[],
    };
    assert!(
        store
            .commit_peer_notice_and_retire_watches(single, watches, Some(snapshot))
            .await
            .is_err()
    );
    let foreign = Key {
        sender: "target".into(),
        ..key.clone()
    };
    let row = queued(&single.completion_id);
    let snapshot = PendingSnapshot {
        queue: std::slice::from_ref(&row),
        drafts: &[],
    };
    assert!(
        store
            .commit_peer_notice_and_retire_watches(single, &[foreign], Some(snapshot))
            .await
            .is_err()
    );
    assert!(
        store
            .peer_notice("sender", &single.completion_id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .peer_watch_exists("sender", "target", "p", "g")
            .await
            .unwrap()
    );
}

/// An echo whose own recorded `promptOrigin` conflicts never settles a
/// peer notice, even with an authoritative Cowboy dispatch row.
async fn conflicting_echo_origin(store: &Store) {
    let cmid = "session-notice:target:q";
    store
        .commit_peer_notice_and_retire_watches(
            &notice("target:q", PeerNoticeKind::Single),
            &[],
            None,
        )
        .await
        .unwrap();
    dispatch(store, cmid, DeliveryOrigin::cowboy("session_notice")).await;
    echo_with(
        store,
        3,
        cmid,
        serde_json::json!({"actor": "human", "source": "composer"}),
    )
    .await;
    echo_with(
        store,
        4,
        cmid,
        serde_json::json!({"actor": "cowboy", "source": "agent_message"}),
    )
    .await;
    assert_eq!(state(store, cmid).await, NoticeDeliveryState::Enqueued);
    assert_eq!(
        store
            .call_notice_echo_outcome("sender", cmid)
            .await
            .unwrap(),
        crate::store::NoticeEchoEvidence::Absent
    );
    // They say nothing about the notice, so its text is still to be shown.
    let shown = store.shows_notice("sender", cmid).await;
    assert_eq!(shown.unwrap(), Some(false));
    echo_with(
        store,
        5,
        cmid,
        serde_json::json!({"actor": "cowboy", "source": "session_notice"}),
    )
    .await;
    assert_eq!(state(store, cmid).await, NoticeDeliveryState::Accepted);
    assert!(matches!(
        store
            .call_notice_echo_outcome("sender", cmid)
            .await
            .unwrap(),
        crate::store::NoticeEchoEvidence::Echoed { echo_seq: 5, .. }
    ));
    let shown = store.shows_notice("sender", cmid).await;
    assert_eq!(shown.unwrap(), Some(true));
}

async fn trusted_echo_and_rebind(store: &Store) {
    let single = "session-notice:target:p";
    // A prefix-matched echo without an authoritative Cowboy dispatch (a
    // pre-S3 client message) never settles the notice.
    dispatch(store, single, DeliveryOrigin::Owner).await;
    echo(store, 1, single).await;
    assert_eq!(state(store, single).await, NoticeDeliveryState::Enqueued);
    // Nor does it say that the notice is lost.
    let shown = store.shows_notice("sender", single).await;
    assert_eq!(shown.unwrap(), None);
    assert_eq!(
        store
            .notice_dispatch_provenance("sender", single)
            .await
            .unwrap(),
        NoticeDispatchProvenance::Foreign
    );
    // Rebind to a reserved delivery cmid and deliver under it.
    let rebound = format!("{}0001", rebind_prefix(NoticeKind::Peer).unwrap());
    assert_eq!(
        store
            .rebind_notice_delivery_cmid("sender", single, &rebound, 4_000)
            .await
            .unwrap()
            .as_deref(),
        Some(rebound.as_str())
    );
    assert!(matches!(
        store
            .begin_call_notice_dispatch("sender", &rebound, "cmd-r", 4_100)
            .await
            .unwrap(),
        DispatchClaim::Claimed(_)
    ));
    assert_eq!(
        store
            .notice_dispatch_provenance("sender", &rebound)
            .await
            .unwrap(),
        NoticeDispatchProvenance::Absent
    );
    dispatch(store, &rebound, DeliveryOrigin::cowboy("session_notice")).await;
    assert_eq!(
        store
            .notice_dispatch_provenance("sender", &rebound)
            .await
            .unwrap(),
        NoticeDispatchProvenance::Trusted {
            undelivered_retired: false
        }
    );
    echo(store, 2, &rebound).await;
    assert_eq!(state(store, single).await, NoticeDeliveryState::Accepted);
    let record = store
        .peer_notice("sender", &rebound)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.ledger.effective_cmid(), rebound);
    assert_eq!(record.ledger.echo_seq, Some(2));
}

async fn irrecoverable_retirement(store: &Store) {
    let digest = "session-notice:signal-digest:0001";
    store
        .execute_for_test(&format!(
            "UPDATE peer_notices SET state = 'unknown', reason = 'dispatch_unconfirmed' \
             WHERE completion_id = '{digest}'"
        ))
        .await
        .unwrap();
    let page = store
        .dispatch_unconfirmed_notices(NoticeKind::Peer, None, 10)
        .await
        .unwrap();
    assert_eq!(page.len(), 1);
    assert_eq!(page[0].effective_cmid, digest);
    assert!(
        store
            .retire_irrecoverable_dispatch_unconfirmed(
                "sender",
                digest,
                IrrecoverableReason::DispatchIrrecoverable,
                5_000,
            )
            .await
            .unwrap()
    );
    assert!(
        store
            .dispatch_unconfirmed_notices(NoticeKind::Peer, None, 10)
            .await
            .unwrap()
            .is_empty()
    );
    // The retired attempt no longer pins restore.
    assert!(
        !store
            .session_work("sender")
            .await
            .unwrap()
            .iter()
            .any(|row| row.work_id == digest)
    );
}

async fn contract(url: &str) {
    let (store, _dir) = open(url).await;
    for id in ["sender", "target"] {
        store.insert_session(&session(id)).await.unwrap();
    }
    commit_and_withdraw(&store).await;
    trusted_echo_and_rebind(&store).await;
    conflicting_echo_origin(&store).await;
    irrecoverable_retirement(&store).await;
    store.delete_session("target").await.unwrap();
    store.delete_session("sender").await.unwrap();
    assert_eq!(
        store
            .commit_peer_notice_and_retire_watches(
                &notice("late", PeerNoticeKind::Single),
                &[],
                None
            )
            .await
            .unwrap(),
        PeerNoticeCommit::RecipientUnavailable
    );
}

#[tokio::test]
async fn sqlite_peer_and_approval_notice_ledgers() {
    contract("sqlite::memory:").await;
}
