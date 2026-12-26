//! Regression tests for Phase 0A native conversation GC:
//! H1 (soft delete retention & uninstall protection; hard delete eligibility),
//! H4 (transactional `'purging'` claim & reference-writer participation),
//! H8 (unbackfilled legacy `cowboy_subagent` events in `events`),
//! M17 (non-terminal `'deferred'` rows & explicit rearm on reference release),
//! M18 (root UUID ownership tracking across context renewal),
//! M19 (staging `session_fork:` settings before destination session creation).

use super::*;
use crate::agent_model::{Event, Status};
use crate::model::{Envelope, SessionMeta};
use crate::provider_account::ProviderAccountId;
use crate::store::session_metadata::{NullableFieldUpdate, SessionMetadataBatchEntry};
use crate::transcript_anchors::AnchorWrite;

async fn test_sqlite_store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store.sqlite");
    let url = format!("sqlite://{}?mode=rwc", db.display());
    let store = Store::connect(&url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    (dir, store)
}

fn agy_session(id: &str, account: &ProviderAccountId) -> SessionMeta {
    SessionMeta {
        active_agent_no: 1,
        agent_count: 1,
        id: id.to_owned(),
        provider: "antigravity".to_owned(),
        provider_account_id: account.clone(),
        machine_id: "hawk".to_owned(),
        status: Status::Exited,
        ..crate::store::fixtures::session(id)
    }
}

fn postgres_url() -> String {
    std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap()
}

/// The owner's Clear: the only release of a conversation while its session lives.
async fn clear(store: &Store, id: &str) {
    let fence = format!("session_cleared_native:{id}");
    let fence = Some((fence.as_str(), &serde_json::json!([])));
    store
        .clear_conversation(id, i64::MAX, fence, None, None)
        .await
        .unwrap();
}

#[tokio::test]
async fn h1_soft_delete_retains_conversation_until_hard_purge_and_uninstall_completes() {
    let (_dir, store) = test_sqlite_store().await;
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let root_uuid = uuid::Uuid::new_v4().to_string();
    let child_uuid = uuid::Uuid::new_v4().to_string();

    store
        .insert_session(&agy_session("sess-h1", &account))
        .await
        .unwrap();
    store
        .update_agent_session_id("sess-h1", Some(&root_uuid))
        .await
        .unwrap();
    store
        .upsert_subagent_events(&[crate::store::subagent_events::ObservedRow {
            session_id: "sess-h1".to_owned(),
            child_id: child_uuid.clone(),
            seq: 1,
            ts_ms: 1000,
            worker_epoch: "epoch-1".to_owned(),
            runtime_seq: 1,
            payload: serde_json::json!({"sessionUpdate": "cowboy_subagent"}),
        }])
        .await
        .unwrap();

    // Soft deletion must NOT enqueue purge work, and reference checks MUST retain
    // the recoverable soft-deleted session during the retention window.
    store.delete_session("sess-h1").await.unwrap();
    assert!(
        store
            .list_due_native_conversation_purges(i64::MAX, 32)
            .await
            .unwrap()
            .is_empty(),
        "soft delete must not enqueue native conversation purges"
    );
    assert_eq!(
        store
            .check_native_conversation_references(
                "hawk",
                "antigravity",
                account.as_str(),
                "sess-h1",
                &root_uuid,
            )
            .await
            .unwrap(),
        NativeConversationReferenceState::RetainedByLiveSession
    );
    assert_eq!(
        store
            .check_native_conversation_references(
                "hawk",
                "antigravity",
                account.as_str(),
                "sess-h1",
                &child_uuid,
            )
            .await
            .unwrap(),
        NativeConversationReferenceState::RetainedByLiveSession
    );

    // Still inside retention window: purge_deleted(3) removes nothing and enqueues nothing.
    assert_eq!(store.purge_deleted(3).await.unwrap(), 0);
    assert!(
        store
            .list_due_native_conversation_purges(i64::MAX, 32)
            .await
            .unwrap()
            .is_empty()
    );

    // Hard deletion past retention enqueues BOTH root and subagent, and marks unreferenced.
    assert_eq!(store.purge_deleted(-1).await.unwrap(), 1);
    let due = store
        .list_due_native_conversation_purges(i64::MAX, 32)
        .await
        .unwrap();
    let ids: BTreeSet<_> = due
        .iter()
        .map(|r| r.native_conversation_id.as_str())
        .collect();
    assert_eq!(
        ids,
        BTreeSet::from([root_uuid.as_str(), child_uuid.as_str()])
    );
    assert_eq!(
        store
            .check_native_conversation_references(
                "hawk",
                "antigravity",
                account.as_str(),
                "sess-h1",
                &root_uuid,
            )
            .await
            .unwrap(),
        NativeConversationReferenceState::Unreferenced
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn h4_transactional_purging_claim_blocks_reference_writers_until_reconciled() {
    let (_dir, store) = test_sqlite_store().await;
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let target_uuid = uuid::Uuid::new_v4().to_string();

    store
        .insert_session(&agy_session("sess-gone", &account))
        .await
        .unwrap();
    store
        .update_agent_session_id("sess-gone", Some(&target_uuid))
        .await
        .unwrap();
    store.delete_session("sess-gone").await.unwrap();
    assert_eq!(store.purge_deleted(-1).await.unwrap(), 1);

    let due = store
        .list_due_native_conversation_purges(i64::MAX, 32)
        .await
        .unwrap();
    assert_eq!(due.len(), 1);
    let op_id = due[0].operation_id.clone();

    let now = Utc::now().timestamp_millis();
    let claim = store
        .claim_native_conversation_purge(&op_id, now, PURGE_CLAIM_LEASE_MS)
        .await
        .unwrap();
    assert!(matches!(
        claim,
        NativeConversationPurgeClaim::Claimed { .. }
    ));

    // Surviving session cannot acquire the claimed UUID via ANY reference writer!
    store
        .insert_session(&agy_session("sess-live", &account))
        .await
        .unwrap();
    assert!(
        store
            .update_agent_session_id("sess-live", Some(&target_uuid))
            .await
            .is_err(),
        "update_agent_session_id must reject UUID claimed for purge"
    );
    assert!(
        store
            .apply_session_metadata_batch(&[SessionMetadataBatchEntry {
                session_id: "sess-live".to_owned(),
                agent_session_id: NullableFieldUpdate::Set(Some(target_uuid.clone())),
                ..SessionMetadataBatchEntry::default()
            }])
            .await
            .is_err(),
        "apply_session_metadata_batch must reject UUID claimed for purge"
    );
    assert!(
        store
            .upsert_subagent_events(&[crate::store::subagent_events::ObservedRow {
                session_id: "sess-live".to_owned(),
                child_id: target_uuid.clone(),
                seq: 1,
                ts_ms: now,
                worker_epoch: "ep-1".to_owned(),
                runtime_seq: 1,
                payload: serde_json::json!({"sessionUpdate": "cowboy_subagent"}),
            }])
            .await
            .is_err(),
        "upsert_subagent_events must reject UUID claimed for purge"
    );
    assert!(
        store
            .upsert_event_batch_with_anchors(
                &[Envelope {
                    session_id: "sess-live".to_owned(),
                    seq: 1,
                    cmid: None,
                    event: Event::Update {
                        update: serde_json::json!({
                            "sessionUpdate": "cowboy_subagent",
                            "sessionId": target_uuid,
                        }),
                    },
                }],
                &std::collections::HashMap::new(),
                &[AnchorWrite {
                    session_id: "sess-live".to_owned(),
                    key: format!("subagent:{target_uuid}"),
                    seq: 1,
                    rebase: false,
                }],
                &[],
            )
            .await
            .is_err(),
        "upsert_event_batch_with_anchors must reject UUID claimed for purge"
    );
    assert!(
        store
            .put_setting(
                "session_fork:sess-dest-staging",
                &serde_json::json!({
                    "source_session_id": "sess-live",
                    "source_agent_session_id": target_uuid,
                    "operation": "op-fork",
                    "state": "staging",
                }),
            )
            .await
            .is_err(),
        "staging fork setting must reject UUID claimed for purge"
    );

    // After lease expiry without Machine confirmation, the claim remains `'purging'`
    // and is surfaced by `list_due_native_conversation_purges` for reconciliation.
    let after_lease = now + PURGE_CLAIM_LEASE_MS + 1;
    let expired = store
        .list_due_native_conversation_purges(after_lease, 32)
        .await
        .unwrap();
    assert_eq!(expired.len(), 1);
    assert_eq!(expired[0].state, "purging");

    // R3-F1: Stale attempt CAS must NEVER release a newer claim fence.
    assert!(
        !store
            .release_purge_claim_to_pending(
                &op_id,
                expired[0].attempts + 99,
                after_lease + 60_000,
                Some("stale"),
                after_lease,
            )
            .await
            .unwrap(),
        "mismatched claim attempt must not release active purge fence"
    );
    // Once Machine reports `Busy` for the matching claim attempt, writers work again.
    assert!(
        store
            .release_purge_claim_to_pending(
                &op_id,
                expired[0].attempts,
                after_lease + 60_000,
                Some("busy"),
                after_lease,
            )
            .await
            .unwrap()
    );
    store
        .update_agent_session_id("sess-live", Some(&target_uuid))
        .await
        .unwrap();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn h8_m17_m18_m19_legacy_events_staging_forks_context_renewal_and_rearm() {
    let (_dir, store) = test_sqlite_store().await;
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let root_a = uuid::Uuid::new_v4().to_string();
    let root_b = uuid::Uuid::new_v4().to_string();
    let legacy_child = uuid::Uuid::new_v4().to_string();
    let staged_uuid = uuid::Uuid::new_v4().to_string();

    // H8: Surviving session has legacy `cowboy_subagent` in canonical `events`
    // with NO `subagent_events` and NO `transcript_anchors` backfill sentinel.
    store
        .insert_session(&agy_session("sess-legacy", &account))
        .await
        .unwrap();
    store
        .upsert_event_batch_with_anchors(
            &[Envelope {
                session_id: "sess-legacy".to_owned(),
                seq: 1,
                cmid: None,
                event: Event::Update {
                    update: serde_json::json!({
                        "sessionUpdate": "cowboy_subagent",
                        "sessionId": legacy_child,
                    }),
                },
            }],
            &std::collections::HashMap::new(),
            &[],
            &[],
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .check_native_conversation_references(
                "hawk",
                "antigravity",
                account.as_str(),
                "sess-other",
                &legacy_child,
            )
            .await
            .unwrap(),
        NativeConversationReferenceState::RetainedByLiveSession,
        "H8: legacy unbackfilled cowboy_subagent event must retain child UUID"
    );

    // M19: Staging fork setting written BEFORE destination session exists must retain!
    store
        .insert_session(&agy_session("sess-fork-src", &account))
        .await
        .unwrap();
    store
        .put_setting(
            "session_fork:sess-not-created-yet",
            &serde_json::json!({
                "source_session_id": "sess-fork-src",
                "source_agent_session_id": staged_uuid,
                "operation": "op-stage",
                "state": "staging",
            }),
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .check_native_conversation_references(
                "hawk",
                "antigravity",
                account.as_str(),
                "sess-del",
                &staged_uuid,
            )
            .await
            .unwrap(),
        NativeConversationReferenceState::RetainedByLiveSession,
        "M19: staging fork without destination row must retain source UUID"
    );

    // M18 + M17: Context renewal A -> B registers A; another session holding A defers
    // it (NOT terminal), and when both sessions are cleared, A is immediately
    // rearmed back to due `pending`!
    store
        .insert_session(&agy_session("sess-renew", &account))
        .await
        .unwrap();
    store
        .insert_session(&agy_session("sess-holder", &account))
        .await
        .unwrap();
    store
        .update_agent_session_id("sess-renew", Some(&root_a))
        .await
        .unwrap();
    store
        .update_agent_session_id("sess-holder", Some(&root_a))
        .await
        .unwrap();

    // Context renewal moves sess-renew from A to B -> registers A!
    store
        .update_agent_session_id("sess-renew", Some(&root_b))
        .await
        .unwrap();
    let due = store
        .list_due_native_conversation_purges(i64::MAX, 32)
        .await
        .unwrap();
    let op_a = due
        .iter()
        .find(|r| r.native_conversation_id == root_a)
        .expect("M18: replaced root A must be registered on context renewal")
        .operation_id
        .clone();

    // Claiming A sees sess-holder still owns A -> transitions to non-terminal `'deferred'`.
    let claim_now = Utc::now().timestamp_millis() + DEFERRED_RECHECK_MS + 1_000;
    let claim1 = store
        .claim_native_conversation_purge(&op_a, claim_now, PURGE_CLAIM_LEASE_MS)
        .await
        .unwrap();
    assert!(matches!(
        claim1,
        NativeConversationPurgeClaim::Deferred {
            state: NativeConversationReferenceState::RetainedByLiveSession,
            ..
        }
    ));
    // Deferred rows are NEVER pruned by `prune_settled_native_conversation_purges`.
    assert_eq!(
        store
            .prune_settled_native_conversation_purges(0)
            .await
            .unwrap(),
        0
    );
    // Deferred row is still eligible once DEFERRED_RECHECK_MS elapses.
    assert!(
        store
            .list_due_native_conversation_purges(claim_now + DEFERRED_RECHECK_MS + 1, 32)
            .await
            .unwrap()
            .iter()
            .any(|r| r.operation_id == op_a && r.state == "deferred")
    );

    // M17: When sess-holder releases A, op_a is IMMEDIATELY rearmed to `pending`!
    clear(&store, "sess-renew").await;
    clear(&store, "sess-holder").await;
    let rearmed = store
        .list_due_native_conversation_purges(Utc::now().timestamp_millis() + 1_000, 32)
        .await
        .unwrap();
    assert!(
        rearmed
            .iter()
            .any(|r| r.operation_id == op_a && r.state == "pending"),
        "M17: releasing last reference must immediately rearm deferred purge to pending"
    );
    let claim2 = store
        .claim_native_conversation_purge(
            &op_a,
            Utc::now().timestamp_millis() + 1_000,
            PURGE_CLAIM_LEASE_MS,
        )
        .await
        .unwrap();
    assert!(matches!(
        claim2,
        NativeConversationPurgeClaim::Claimed { .. }
    ));
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn sqlite_r2_nul_event_guard_numeric_sweep_fork_states_and_cross_scope_fencing() {
    let (_dir, store) = test_sqlite_store().await;
    let acct_a: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let acct_b: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let root_purging = uuid::Uuid::new_v4().to_string();
    let child_valid = uuid::Uuid::new_v4().to_string();
    let fork_uuid = uuid::Uuid::new_v4().to_string();

    // Seed sessions:
    // - sess-del (antigravity, acct_a) with root_purging, valid child event, AND numeric malformed sessionId event (F11)
    // - sess-surv (antigravity, acct_a) that will try to attach NUL-padded root_purging (F10)
    // - sess-dest-b (antigravity, acct_b) + sess-src-a (antigravity, acct_a) for cross-scope fork fencing (F13)
    store
        .insert_session(&agy_session("sess-del", &acct_a))
        .await
        .unwrap();
    store
        .update_agent_session_id("sess-del", Some(&root_purging))
        .await
        .unwrap();
    store
        .insert_session(&agy_session("sess-surv", &acct_a))
        .await
        .unwrap();
    store
        .insert_session(&agy_session("sess-src-a", &acct_a))
        .await
        .unwrap();
    store
        .insert_session(&agy_session("sess-dest-b", &acct_b))
        .await
        .unwrap();

    // F11: Insert BOTH a valid subagent event and a malformed numeric sessionId event on sess-del.
    let valid_ev = crate::model::Envelope {
        session_id: "sess-del".into(),
        seq: 1,
        event: crate::agent_model::Event::Update {
            update: serde_json::json!({
                "sessionUpdate": "cowboy_subagent",
                "sessionId": child_valid,
            }),
        },
        cmid: None,
    };
    let numeric_ev = crate::model::Envelope {
        session_id: "sess-del".into(),
        seq: 2,
        event: crate::agent_model::Event::Update {
            update: serde_json::json!({
                "sessionUpdate": "cowboy_subagent",
                "sessionId": 12345,
            }),
        },
        cmid: None,
    };
    store
        .upsert_event_batch_with_anchors(
            &[valid_ev, numeric_ev],
            &std::collections::HashMap::default(),
            &[],
            &[],
        )
        .await
        .unwrap();

    // Soft-delete & hard-purge sess-del: must NOT fail on numeric sessionId,
    // and must enqueue both root_purging and child_valid.
    store.delete_session("sess-del").await.unwrap();
    assert_eq!(store.purge_deleted(0).await.unwrap(), 1);

    let due = store
        .list_due_native_conversation_purges(i64::MAX, 32)
        .await
        .unwrap();
    let op_root = due
        .iter()
        .find(|r| r.native_conversation_id == root_purging)
        .expect("root_purging enqueued")
        .operation_id
        .clone();
    assert!(
        due.iter().any(|r| r.native_conversation_id == child_valid),
        "F11: valid child UUID must still be enqueued alongside malformed numeric event"
    );

    // Claim root_purging -> state = 'purging'.
    let now = Utc::now().timestamp_millis() + 1_000;
    assert!(matches!(
        store
            .claim_native_conversation_purge(&op_root, now, PURGE_CLAIM_LEASE_MS)
            .await
            .unwrap(),
        NativeConversationPurgeClaim::Claimed { .. }
    ));

    // F10 + F4: Attempting to write a cowboy_subagent event whose sessionId has
    // an embedded NUL byte must be caught AFTER strip_nul normalization and
    // rejected with typed NativeConversationPurgeConflictError!
    let nul_ev = crate::model::Envelope {
        session_id: "sess-surv".into(),
        seq: 1,
        event: crate::agent_model::Event::Update {
            update: serde_json::json!({
                "sessionUpdate": "cowboy_subagent",
                "sessionId": format!("{root_purging}\0"),
            }),
        },
        cmid: None,
    };
    let err = store
        .upsert_event_batch_with_anchors(&[nul_ev], &std::collections::HashMap::default(), &[], &[])
        .await
        .unwrap_err();
    assert!(
        is_native_conversation_purge_conflict(&err),
        "F10+F4: expected typed NativeConversationPurgeConflictError, got {err:#}"
    );
    assert!(crate::store::is_terminal_store_write_error(&err));

    // F13: Cross-scope fork setting where dest is in acct_b and source is in
    // acct_a (where root_purging is 'purging') MUST still be fenced!
    let fork_err = store
        .put_setting(
            "session_fork:sess-dest-b",
            &serde_json::json!({
                "source_session_id": "sess-src-a",
                "source_agent_session_id": root_purging,
                "state": "pending"
            }),
        )
        .await
        .unwrap_err();
    assert!(
        is_native_conversation_purge_conflict(&fork_err),
        "F13: cross-scope fork write referencing purging source scope must fail with typed conflict: {fork_err:#}"
    );

    // F12: Test real ForkState terminal values (`discarded`, `refused`) and null tombstones!
    store
        .insert_session(&agy_session("sess-fork-owner", &acct_a))
        .await
        .unwrap();
    store
        .update_agent_session_id("sess-fork-owner", Some(&fork_uuid))
        .await
        .unwrap();
    store
        .put_setting(
            "session_fork:sess-fork-dest-1",
            &serde_json::json!({
                "source_session_id": "sess-fork-owner",
                "source_agent_session_id": fork_uuid,
                "state": "staging"
            }),
        )
        .await
        .unwrap();
    clear(&store, "sess-fork-owner").await;
    let op_fork = store
        .list_due_native_conversation_purges(i64::MAX, 32)
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.native_conversation_id == fork_uuid)
        .expect("fork_uuid enqueued")
        .operation_id;

    // Staging fork keeps fork_uuid deferred.
    assert!(matches!(
        store
            .claim_native_conversation_purge(&op_fork, now, PURGE_CLAIM_LEASE_MS)
            .await
            .unwrap(),
        NativeConversationPurgeClaim::Deferred {
            state: NativeConversationReferenceState::RetainedByLiveSession,
            ..
        }
    ));

    // Transitioning fork to `discarded` MUST immediately rearm to `pending` and allow claim.
    store
        .put_setting(
            "session_fork:sess-fork-dest-1",
            &serde_json::json!({
                "source_session_id": "sess-fork-owner",
                "source_agent_session_id": fork_uuid,
                "state": "discarded"
            }),
        )
        .await
        .unwrap();
    assert!(
        store
            .list_due_native_conversation_purges(Utc::now().timestamp_millis() + 1_000, 32)
            .await
            .unwrap()
            .iter()
            .any(|r| r.operation_id == op_fork && r.state == "pending"),
        "F12: discarded fork must rearm deferred purge immediately"
    );

    // Re-pin with a second active fork, defer, then transition to `refused`.
    store
        .put_setting(
            "session_fork:sess-fork-dest-2",
            &serde_json::json!({
                "source_session_id": "sess-fork-owner",
                "source_agent_session_id": fork_uuid,
                "state": "pending"
            }),
        )
        .await
        .unwrap();
    let now2 = Utc::now().timestamp_millis() + 2_000;
    assert!(matches!(
        store
            .claim_native_conversation_purge(&op_fork, now2, PURGE_CLAIM_LEASE_MS)
            .await
            .unwrap(),
        NativeConversationPurgeClaim::Deferred { .. }
    ));
    store
        .put_setting(
            "session_fork:sess-fork-dest-2",
            &serde_json::json!({
                "source_session_id": "sess-fork-owner",
                "source_agent_session_id": fork_uuid,
                "state": "refused"
            }),
        )
        .await
        .unwrap();
    assert!(
        store
            .list_due_native_conversation_purges(Utc::now().timestamp_millis() + 2_000, 32)
            .await
            .unwrap()
            .iter()
            .any(|r| r.operation_id == op_fork && r.state == "pending"),
        "F12: refused fork must rearm deferred purge immediately"
    );

    // Re-pin with a third active fork, defer, then overwrite with Value::Null tombstone!
    store
        .put_setting(
            "session_fork:sess-fork-dest-3",
            &serde_json::json!({
                "source_session_id": "sess-fork-owner",
                "source_agent_session_id": fork_uuid,
                "state": "pending"
            }),
        )
        .await
        .unwrap();
    let now3 = Utc::now().timestamp_millis() + 3_000;
    assert!(matches!(
        store
            .claim_native_conversation_purge(&op_fork, now3, PURGE_CLAIM_LEASE_MS)
            .await
            .unwrap(),
        NativeConversationPurgeClaim::Deferred { .. }
    ));
    store
        .put_setting("session_fork:sess-fork-dest-3", &serde_json::Value::Null)
        .await
        .unwrap();
    assert!(
        store
            .list_due_native_conversation_purges(Utc::now().timestamp_millis() + 3_000, 32)
            .await
            .unwrap()
            .iter()
            .any(|r| r.operation_id == op_fork && r.state == "pending"),
        "F12: null tombstone replacing active fork must rearm from previous value"
    );
    // And claiming now succeeds because discarded, refused, and null are all terminal!
    assert!(matches!(
        store
            .claim_native_conversation_purge(&op_fork, now3 + 1_000, PURGE_CLAIM_LEASE_MS)
            .await
            .unwrap(),
        NativeConversationPurgeClaim::Claimed { .. }
    ));
}

#[tokio::test]
async fn sqlite_r4_f5_prune_retains_completed_row_while_source_session_survives() {
    let (_dir, store) = test_sqlite_store().await;
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let old_root = uuid::Uuid::new_v4().to_string();
    let new_root = uuid::Uuid::new_v4().to_string();
    let sess = agy_session("sess-context-renew", &account);
    store.insert_session(&sess).await.unwrap();
    store
        .update_agent_session_id(&sess.id, Some(&old_root))
        .await
        .unwrap();

    // The owner's Clear enqueues purge of old_root while session lives.
    clear(&store, &sess.id).await;
    store
        .update_agent_session_id(&sess.id, Some(&new_root))
        .await
        .unwrap();
    let past = Utc::now().timestamp_millis() - 10 * 86_400_000;
    let due = store
        .list_due_native_conversation_purges(i64::MAX, 10)
        .await
        .unwrap();
    assert_eq!(due.len(), 1);
    let op_old = due[0].operation_id.clone();

    let NativeConversationPurgeClaim::Claimed {
        record: claimed,
        recovered: false,
    } = store
        .claim_native_conversation_purge(
            &op_old,
            i64::MAX - PURGE_CLAIM_LEASE_MS - 10,
            PURGE_CLAIM_LEASE_MS,
        )
        .await
        .unwrap()
    else {
        panic!("expected fresh claim");
    };
    assert_eq!(claimed.attempts, 1);
    assert!(
        store
            .settle_native_conversation_purge(&op_old, claimed.attempts, "completed", None, past)
            .await
            .unwrap()
    );

    // Aging past retention while `sess-context-renew` still exists MUST NOT prune
    // the completed row, so hard-deleting the session later cannot reset attempts=0.
    let pruned_while_live = store
        .prune_settled_native_conversation_purges(SETTLED_RETENTION_DAYS)
        .await
        .unwrap();
    assert_eq!(
        pruned_while_live, 0,
        "R4-F5: completed purge for live session must not be pruned"
    );

    // Hard-deleting the session now enqueues new_root only; old_root stays completed.
    store.delete_session(&sess.id).await.unwrap();
    assert_eq!(store.purge_deleted(0).await.unwrap(), 1);
    let due_after_delete = store
        .list_due_native_conversation_purges(i64::MAX, 10)
        .await
        .unwrap();
    assert_eq!(due_after_delete.len(), 1);
    assert_eq!(due_after_delete[0].native_conversation_id, new_root);

    // Once source session & session_native_conversations rows are gone, old_root prunes cleanly.
    let pruned_after_delete = store
        .prune_settled_native_conversation_purges(SETTLED_RETENTION_DAYS)
        .await
        .unwrap();
    assert_eq!(pruned_after_delete, 1);
}

async fn switched_native_fixture(
    url: &str,
) -> (
    tempfile::TempDir,
    Store,
    ProviderAccountId,
    ProviderAccountId,
    String,
    String,
) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect(url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let first: ProviderAccountId = uuid::Uuid::new_v4().to_string().parse().unwrap();
    let second: ProviderAccountId = uuid::Uuid::new_v4().to_string().parse().unwrap();
    let root1 = uuid::Uuid::new_v4().to_string();
    let root2 = uuid::Uuid::new_v4().to_string();
    store
        .insert_session(&agy_session("switched", &first))
        .await
        .unwrap();
    store
        .update_agent_session_id("switched", Some(&root1))
        .await
        .unwrap();
    crate::store::fixtures::advance_agent(
        &store,
        "switched",
        2,
        "antigravity",
        second.as_str(),
        None,
    )
    .await;
    store
        .update_agent_session_id("switched", Some(&root2))
        .await
        .unwrap();
    (dir, store, first, second, root1, root2)
}
async fn agent_advance_is_not_a_native_release_contract(url: &str) {
    let (_dir, store, _, _, _, _) = switched_native_fixture(url).await;
    assert!(
        store
            .list_due_native_conversation_purges(i64::MAX, 100)
            .await
            .unwrap()
            .is_empty()
    );
}
async fn purge_scope_uses_each_agents_provider_and_account_contract(url: &str) {
    let (_dir, store, a, b, root1, root2) = switched_native_fixture(url).await;
    store.delete_session("switched").await.unwrap();
    assert_eq!(store.purge_deleted(-1).await.unwrap(), 1);
    let rows = store
        .list_due_native_conversation_purges(i64::MAX, 100)
        .await
        .unwrap();
    assert!(
        rows.iter()
            .any(|r| r.account_id == a.as_str() && r.native_conversation_id == root1)
    );
    assert!(
        rows.iter()
            .any(|r| r.account_id == b.as_str() && r.native_conversation_id == root2)
    );
}
async fn references_cover_retired_agents_contract(url: &str) {
    let (_dir, store, a, _, root1, _) = switched_native_fixture(url).await;
    assert_eq!(
        store
            .check_native_conversation_references(
                "hawk",
                "antigravity",
                a.as_str(),
                "other",
                &root1
            )
            .await
            .unwrap(),
        NativeConversationReferenceState::RetainedByLiveSession
    );
}
async fn clear_releases_every_agents_native_conversations_under_their_own_scope_contract(
    url: &str,
) {
    let (_dir, store, a, b, root1, root2) = switched_native_fixture(url).await;
    let merged = store
        .clear_conversation(
            "switched",
            i64::MAX,
            Some(("session_cleared_native:switched", &serde_json::json!([]))),
            None,
            None,
        )
        .await
        .unwrap()
        .unwrap();
    assert!(
        merged
            .as_array()
            .unwrap()
            .contains(&serde_json::json!(root1))
    );
    assert!(
        merged
            .as_array()
            .unwrap()
            .contains(&serde_json::json!(root2))
    );
    let rows = store
        .list_due_native_conversation_purges(i64::MAX, 100)
        .await
        .unwrap();
    assert!(
        rows.iter()
            .any(|r| r.account_id == a.as_str() && r.native_conversation_id == root1)
    );
    assert!(
        rows.iter()
            .any(|r| r.account_id == b.as_str() && r.native_conversation_id == root2)
    );
}
async fn switch_back_segments_attribute_legacy_subagent_events_contract(url: &str) {
    let (_dir, store, a, b, root1, _) = switched_native_fixture(url).await;
    let child2 = uuid::Uuid::new_v4().to_string();
    let child1 = uuid::Uuid::new_v4().to_string();
    store.execute_for_test(&format!("INSERT INTO events(session_id,seq,payload) VALUES ('switched',2,'{{\"kind\":\"update\",\"update\":{{\"sessionUpdate\":\"cowboy_subagent\",\"sessionId\":\"{child2}\"}}}}')")).await.unwrap();
    store
        .execute_for_test("UPDATE sessions SET next_seq=3 WHERE id='switched'")
        .await
        .unwrap();
    crate::store::fixtures::advance_agent(
        &store,
        "switched",
        1,
        "antigravity",
        a.as_str(),
        Some(&root1),
    )
    .await;
    store.execute_for_test(&format!("INSERT INTO events(session_id,seq,payload) VALUES ('switched',4,'{{\"kind\":\"update\",\"update\":{{\"sessionUpdate\":\"cowboy_subagent\",\"sessionId\":\"{child1}\"}}}}')")).await.unwrap();
    store.delete_session("switched").await.unwrap();
    store.purge_deleted(-1).await.unwrap();
    let rows = store
        .list_due_native_conversation_purges(i64::MAX, 100)
        .await
        .unwrap();
    assert!(
        rows.iter()
            .any(|r| r.account_id == a.as_str() && r.native_conversation_id == child1)
    );
    assert!(
        rows.iter()
            .any(|r| r.account_id == b.as_str() && r.native_conversation_id == child2)
    );
}

#[tokio::test]
async fn agent_advance_is_not_a_native_release() {
    agent_advance_is_not_a_native_release_contract("sqlite::memory:").await;
}
#[tokio::test]
#[ignore = "requires isolated PostgreSQL fixture; just test-postgres"]
async fn postgres_agent_advance_is_not_a_native_release() {
    agent_advance_is_not_a_native_release_contract(&postgres_url()).await;
}

#[tokio::test]
async fn purge_scope_uses_each_agents_provider_and_account() {
    purge_scope_uses_each_agents_provider_and_account_contract("sqlite::memory:").await;
}
#[tokio::test]
#[ignore = "requires isolated PostgreSQL fixture; just test-postgres"]
async fn postgres_purge_scope_uses_each_agents_provider_and_account() {
    purge_scope_uses_each_agents_provider_and_account_contract(&postgres_url()).await;
}

#[tokio::test]
async fn references_cover_retired_agents() {
    references_cover_retired_agents_contract("sqlite::memory:").await;
}
#[tokio::test]
#[ignore = "requires isolated PostgreSQL fixture; just test-postgres"]
async fn postgres_references_cover_retired_agents() {
    references_cover_retired_agents_contract(&postgres_url()).await;
}

#[tokio::test]
async fn clear_releases_every_agents_native_conversations_under_their_own_scope() {
    clear_releases_every_agents_native_conversations_under_their_own_scope_contract(
        "sqlite::memory:",
    )
    .await;
}
#[tokio::test]
#[ignore = "requires isolated PostgreSQL fixture; just test-postgres"]
async fn postgres_clear_releases_every_agents_native_conversations_under_their_own_scope() {
    clear_releases_every_agents_native_conversations_under_their_own_scope_contract(
        &postgres_url(),
    )
    .await;
}

#[tokio::test]
async fn switch_back_segments_attribute_legacy_subagent_events() {
    switch_back_segments_attribute_legacy_subagent_events_contract("sqlite::memory:").await;
}
#[tokio::test]
#[ignore = "requires isolated PostgreSQL fixture; just test-postgres"]
async fn postgres_switch_back_segments_attribute_legacy_subagent_events() {
    switch_back_segments_attribute_legacy_subagent_events_contract(&postgres_url()).await;
}

/// Everything a session had stays while the session can come back, whoever
/// asks: replaced conversations wait for the Clear or the hard delete.
#[allow(clippy::too_many_lines)] // One history of a replaced conversation on both backends.
async fn replaced_conversations_are_kept_contract(url: &str) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect(url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let mut now = Utc::now().timestamp_millis();
    let ids = ["kept-live", "kept-trash", "kept-clear", "kept-gone"];
    let mut operations = Vec::new();
    for id in ids {
        store
            .insert_session(&agy_session(id, &account))
            .await
            .unwrap();
        let old = uuid::Uuid::new_v4().to_string();
        for root in [old.clone(), uuid::Uuid::new_v4().to_string()] {
            let batch = SessionMetadataBatchEntry {
                session_id: id.to_owned(),
                agent_session_id: NullableFieldUpdate::Set(Some(root)),
                ..Default::default()
            };
            store.apply_session_metadata_batch(&[batch]).await.unwrap();
        }
        operations.push(purge_operation_id(
            "hawk",
            "antigravity",
            account.as_str(),
            id,
            &old,
        ));
    }
    let row = |now: i64, operation: String| {
        let store = store.clone();
        async move {
            let rows = store.list_due_native_conversation_purges(now, 1_000).await;
            let mut rows = rows.unwrap().into_iter();
            rows.find(|row| row.operation_id == operation)
        }
    };
    for operation in &operations {
        // Registered at once, and not due.
        assert_eq!(
            row(i64::MAX, operation.clone()).await.unwrap().state,
            "deferred"
        );
        assert_eq!(row(now + 60_000, operation.clone()).await, None);
    }
    store
        .set_sessions_trashed_with_cascade(&["kept-trash".to_owned()], Some(now), &[])
        .await
        .unwrap();
    store.delete_session("kept-gone").await.unwrap();
    for _ in 0..2 {
        now += DEFERRED_RECHECK_MS + 60_000;
        for operation in &operations {
            let claim = store
                .claim_native_conversation_purge(operation, now, PURGE_CLAIM_LEASE_MS)
                .await
                .unwrap();
            assert!(
                matches!(
                    claim,
                    NativeConversationPurgeClaim::Deferred {
                        state: NativeConversationReferenceState::KeptForSession,
                        ..
                    }
                ),
                "{claim:?}"
            );
        }
    }
    let claimed = async |operation: &str, now: i64| {
        let claim = store
            .claim_native_conversation_purge(operation, now, PURGE_CLAIM_LEASE_MS)
            .await
            .unwrap();
        matches!(claim, NativeConversationPurgeClaim::Claimed { .. })
    };
    // The Clear and the hard delete make the row due at once.
    clear(&store, "kept-clear").await;
    assert_eq!(store.purge_deleted(-1).await.unwrap(), 1);
    let soon = Utc::now().timestamp_millis() + 1_000;
    assert!(claimed(&operations[2], soon).await);
    assert!(claimed(&operations[3], soon).await);
    let counts = store.count_native_conversation_purges().await.unwrap();
    let counts: Vec<_> = counts
        .iter()
        .map(|row| (row.state.as_str(), row.class.as_str(), row.conversations))
        .collect();
    // The current conversations of the cleared and the deleted session wait too.
    assert_eq!(
        counts,
        [
            ("deferred", "kept", 2),
            ("pending", "releasable", 2),
            ("purging", "releasable", 2)
        ]
    );
    // Neither the others nor their restore changed.
    store
        .set_sessions_trashed_with_cascade(&["kept-trash".to_owned()], None, &[])
        .await
        .unwrap();
    now += DEFERRED_RECHECK_MS + 60_000;
    assert!(!claimed(&operations[0], now).await);
    assert!(!claimed(&operations[1], now).await);
    // Cleared, then in the Trash: kept again until it is gone for good.
    clear(&store, "kept-trash").await;
    store
        .set_sessions_trashed_with_cascade(&["kept-trash".to_owned()], Some(now), &[])
        .await
        .unwrap();
    assert!(!claimed(&operations[1], soon).await);
}

#[tokio::test]
async fn replaced_conversations_are_kept_until_clear_or_hard_delete() {
    replaced_conversations_are_kept_contract("sqlite::memory:").await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL fixture; just test-postgres"]
async fn postgres_replaced_conversations_are_kept_until_clear_or_hard_delete() {
    replaced_conversations_are_kept_contract(&postgres_url()).await;
}

/// The rows of a release before the rule: due and `pending`, or already handed
/// to a Machine. Neither reaches a Machine again.
async fn queued_rows_are_judged_contract(url: &str) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect(url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let session = agy_session("sess-queued", &account);
    store.insert_session(&session).await.unwrap();
    for _ in 0..3 {
        let root = uuid::Uuid::new_v4().to_string();
        store
            .update_agent_session_id(&session.id, Some(&root))
            .await
            .unwrap();
    }
    let rows = store
        .list_due_native_conversation_purges(i64::MAX, 10)
        .await
        .unwrap();
    assert_eq!(rows.len(), 2);
    for (row, state) in rows.iter().zip(["pending", "purging"]) {
        let queued = "UPDATE native_conversation_purges \
             SET state = $2, attempts = 7, next_attempt_at_ms = 0 WHERE operation_id = $1";
        let id = &row.operation_id;
        match &store.backend {
            StorageBackend::Sqlite(db) => {
                let query = sql::query(queued).bind(id).bind(state);
                query.execute(&db.pool).await.map(drop)
            }
            StorageBackend::Postgres(db) => {
                let query = sql::query(queued).bind(id).bind(state);
                query.execute(&db.pool).await.map(drop)
            }
        }
        .unwrap();
    }
    let now = Utc::now().timestamp_millis();
    for row in &rows {
        assert!(matches!(
            store
                .claim_native_conversation_purge(&row.operation_id, now, PURGE_CLAIM_LEASE_MS)
                .await
                .unwrap(),
            NativeConversationPurgeClaim::Deferred {
                state: NativeConversationReferenceState::KeptForSession,
                ..
            }
        ));
    }
    let due = async |now| {
        let rows = store.list_due_native_conversation_purges(now, 10).await;
        let mut rows: Vec<_> = rows
            .unwrap()
            .into_iter()
            .map(|row| (row.state, row.attempts))
            .collect();
        rows.sort();
        rows
    };
    assert!(due(now + DEFERRED_RECHECK_MS - 1).await.is_empty());
    let kept = [("deferred".to_owned(), 7), ("purging".to_owned(), 7)];
    assert_eq!(due(now + DEFERRED_RECHECK_MS).await, kept);
    // Gone for good: both go on, the old claim under its own fence.
    store.delete_session(&session.id).await.unwrap();
    assert_eq!(store.purge_deleted(-1).await.unwrap(), 1);
    for (row, was_claimed) in rows.iter().zip([false, true]) {
        let later = now + 2 * DEFERRED_RECHECK_MS;
        let claim = store
            .claim_native_conversation_purge(&row.operation_id, later, PURGE_CLAIM_LEASE_MS)
            .await
            .unwrap();
        assert!(
            matches!(claim, NativeConversationPurgeClaim::Claimed { ref record, recovered }
                if recovered == was_claimed && record.attempts == 8)
        );
    }
}

#[tokio::test]
async fn rows_queued_before_the_rule_are_judged_by_it() {
    queued_rows_are_judged_contract("sqlite::memory:").await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL fixture; just test-postgres"]
async fn postgres_rows_queued_before_the_rule_are_judged_by_it() {
    queued_rows_are_judged_contract(&postgres_url()).await;
}

/// A claim that never ends keeps its row due. Neither its state nor the
/// backlog of its account may keep the rows of others from a turn.
#[tokio::test]
async fn stuck_claims_do_not_starve_other_accounts_or_older_rows() {
    let (_dir, store) = test_sqlite_store().await;
    let accounts: Vec<ProviderAccountId> = (0..2)
        .map(|_| uuid::Uuid::new_v4().to_string().try_into().unwrap())
        .collect();
    for (index, account) in accounts.iter().enumerate() {
        let session = agy_session(&format!("sess-turn-{index}"), account);
        store.insert_session(&session).await.unwrap();
        for _ in 0..[40, 3][index] {
            let root = uuid::Uuid::new_v4().to_string();
            store
                .update_agent_session_id(&session.id, Some(&root))
                .await
                .unwrap();
            clear(&store, &session.id).await;
        }
    }
    let due = |now: i64, limit: i64| {
        let store = store.clone();
        async move {
            store
                .list_due_native_conversation_purges(now, limit)
                .await
                .unwrap()
        }
    };
    let now = Utc::now().timestamp_millis() + 1_000;
    let stuck: Vec<_> = due(now, 100)
        .await
        .into_iter()
        .filter(|row| row.account_id == accounts[0].as_str())
        .take(35)
        .collect();
    for row in &stuck {
        assert!(matches!(
            store
                .claim_native_conversation_purge(&row.operation_id, now, 1)
                .await
                .unwrap(),
            NativeConversationPurgeClaim::Claimed { .. }
        ));
        assert!(
            store
                .keep_purge_claim_with_backoff(&row.operation_id, 1, now + 10, Some("stuck"), now)
                .await
                .unwrap()
        );
    }

    let rows = due(now + 20, 32).await;
    // Turn by turn between the accounts, then the rest of the longer backlog.
    for pair in rows[..6].chunks(2) {
        assert_ne!(pair[0].account_id, pair[1].account_id);
    }
    assert_eq!(
        rows.iter()
            .filter(|row| row.account_id == accounts[1].as_str())
            .count(),
        3
    );
    let first: Vec<_> = rows
        .iter()
        .filter(|row| row.account_id == accounts[0].as_str())
        .take(6)
        .map(|row| row.state.as_str())
        .collect();
    assert_eq!(
        first,
        [
            "pending", "pending", "pending", "pending", "pending", "purging"
        ]
    );
}

/// Set or lift the mark of a moved binding. `put_setting` refuses a key of the Store.
async fn mark_state(store: &Store, session: &str, value: Option<serde_json::Value>) {
    let StorageBackend::Sqlite(db) = &store.backend else {
        unreachable!()
    };
    let key = format!("{}{session}", crate::store::session_marks::STATE_MARK);
    let query = match value {
        Some(value) => sql::query("INSERT INTO settings (value, key) VALUES ($1, $2)").bind(value),
        None => sql::query("DELETE FROM settings WHERE key = $1"),
    };
    query.bind(key).execute(&db.pool).await.unwrap();
}

/// A binding that has left the main Store may use a conversation that no row here
/// names. Nothing of its scope is handed to a Machine, neither a new claim nor one
/// from before the mark. Other accounts go on.
#[tokio::test]
async fn nothing_is_purged_in_the_scope_of_a_moved_binding() {
    let (_dir, store) = test_sqlite_store().await;
    let account = || -> ProviderAccountId { uuid::Uuid::new_v4().to_string().try_into().unwrap() };
    let (ours, other) = (account(), account());
    let mut rows = std::collections::BTreeMap::new();
    for (id, account) in [("gone", &ours), ("claimed", &ours), ("other", &other)] {
        let session = agy_session(id, account);
        store.insert_session(&session).await.unwrap();
        let root = uuid::Uuid::new_v4().to_string();
        store
            .update_agent_session_id(id, Some(&root))
            .await
            .unwrap();
        store.delete_session(id).await.unwrap();
        let machine = &session.machine_id;
        rows.insert(
            id,
            purge_operation_id(machine, "antigravity", account.as_str(), id, &root),
        );
    }
    assert_eq!(store.purge_deleted(-1).await.unwrap(), 3);
    store
        .insert_session(&agy_session("moved", &ours))
        .await
        .unwrap();
    let start = Utc::now().timestamp_millis() + 1_000;
    let claim = async |id: &str, now: i64| {
        let claim = store
            .claim_native_conversation_purge(&rows[id], now, 1)
            .await;
        claim.unwrap()
    };
    let claimed = |claim: &NativeConversationPurgeClaim, before: bool| {
        matches!(claim, NativeConversationPurgeClaim::Claimed { recovered, .. }
            if *recovered == before)
    };
    let refused = |claim: &NativeConversationPurgeClaim| {
        matches!(
            claim,
            NativeConversationPurgeClaim::Deferred {
                state: NativeConversationReferenceState::BindingMoved,
                ..
            }
        )
    };
    assert!(claimed(&claim("claimed", start).await, false));

    // Whatever the mark says, and also when its session is unknown.
    let mut now = start;
    for (marked, value) in [
        (
            "moved",
            serde_json::json!({"state": "moving", "generation": 1}),
        ),
        ("moved", serde_json::json!("something new")),
        (
            "nobody",
            serde_json::json!({"state": "moved", "generation": 1}),
        ),
    ] {
        mark_state(&store, marked, Some(value)).await;
        now += DEFERRED_RECHECK_MS + 60_000;
        for id in ["gone", "claimed"] {
            let answer = claim(id, now).await;
            assert!(refused(&answer), "{id} {marked}: {answer:?}");
        }
        let due = store
            .list_due_native_conversation_purges(i64::MAX, 10)
            .await;
        let states: std::collections::BTreeMap<_, _> = due
            .unwrap()
            .into_iter()
            .map(|row| (row.source_session_id, (row.state, row.attempts)))
            .collect();
        assert_eq!(states["gone"], ("deferred".to_owned(), 0));
        // New references stay out, and the Machine was asked once.
        assert_eq!(states["claimed"], ("purging".to_owned(), 1));
        if marked == "nobody" {
            // Its scope is unknown, so it may be any.
            assert!(refused(&claim("other", now).await));
        }
        mark_state(&store, marked, None).await;
    }

    let value = serde_json::json!({"state": "moved", "generation": 1});
    mark_state(&store, "moved", Some(value)).await;
    now += DEFERRED_RECHECK_MS + 60_000;
    assert!(claimed(&claim("other", now).await, false));
    assert!(refused(&claim("gone", now).await));
    // Back in the main Store: both go on.
    mark_state(&store, "moved", None).await;
    now += DEFERRED_RECHECK_MS + 60_000;
    assert!(claimed(&claim("gone", now).await, false));
    assert!(claimed(&claim("claimed", now).await, true));
}

mod ledger;
