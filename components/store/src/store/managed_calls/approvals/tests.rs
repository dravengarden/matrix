use super::*;
use crate::store::NoticeDeliveryState;
use crate::store::fixtures::session;

const TTL: i64 = 30 * 60 * 1000;

pub(super) async fn open(url: &str) -> (Store, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect(url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    (store, dir)
}

pub(super) fn new(
    id: &str,
    parent: &str,
    request: &str,
    fingerprint: &str,
    deferred: bool,
) -> NewApproval {
    NewApproval {
        approval_id: format!("apr-{id}"),
        parent_session_id: parent.into(),
        request_id: request.into(),
        scope_kind: ApprovalScopeKind::Policy,
        scope_value: "codex".into(),
        request_fingerprint: fingerprint.into(),
        agent: "codex".into(),
        purpose_json: "null".into(),
        summary: "review".into(),
        reason: "policy".into(),
        preset: None,
        deferred_call_json: deferred.then(|| r#"{"agent":"codex"}"#.to_owned()),
        expires_at_ms: 1_000 + TTL,
        now_ms: 1_000,
    }
}

pub(super) fn decide(id: &str, decision: ApprovalDecision) -> ApprovalDecisionInput {
    ApprovalDecisionInput {
        approval_id: format!("apr-{id}"),
        decision,
        decline_notice: (decision == ApprovalDecision::Decline).then(|| ApprovalNoticeInput {
            notice_text: format!("declined {id}"),
            clear_generation: 0,
        }),
    }
}

pub(super) async fn record(store: &Store, approval: &NewApproval) -> RecordApprovalOutcome {
    store.record_pending_approval(approval).await.unwrap()
}

pub(super) async fn decided(
    store: &Store,
    parent: &str,
    inputs: &[ApprovalDecisionInput],
) -> Vec<String> {
    match store
        .decide_approval_batch(parent, inputs, TTL, 2_000)
        .await
        .unwrap()
    {
        DecideApprovalOutcome::Decided { decided, .. } => {
            decided.into_iter().map(|row| row.approval_id).collect()
        }
        DecideApprovalOutcome::ParentUnavailable => panic!("parent unavailable"),
    }
}

async fn identity_and_policy(store: &Store) {
    let first = new("a1", "parent", "req-1", "fp-1", false);
    let RecordApprovalOutcome::Recorded {
        prompt_revision, ..
    } = record(store, &first).await
    else {
        panic!("first approval must record");
    };
    assert_eq!(prompt_revision, 1);
    assert!(matches!(
        record(store, &first).await,
        RecordApprovalOutcome::Existing(row) if row.approval_id == "apr-a1"
    ));
    let mutated = new("a2", "parent", "req-1", "fp-2", false);
    assert!(matches!(
        record(store, &mutated).await,
        RecordApprovalOutcome::Conflict(row) if row.request_fingerprint == "fp-1"
    ));
    let check = |fingerprint: &'static str| {
        store.check_approval(
            "parent",
            "req-1",
            ApprovalScopeKind::Policy,
            "codex",
            fingerprint,
            1_500,
        )
    };
    assert!(matches!(
        check("fp-1").await.unwrap(),
        ApprovalLookup::Found(_)
    ));
    assert!(matches!(
        check("fp-2").await.unwrap(),
        ApprovalLookup::Conflict(_)
    ));
    assert_eq!(
        decided(store, "parent", &[decide("a1", ApprovalDecision::Session)]).await,
        ["apr-a1"]
    );
    let row = store
        .managed_call_approval("parent", "apr-a1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.state, ApprovalState::Decided);
    assert_eq!(row.policy_apply_state, Some(PolicyApplyState::Pending));
    assert_eq!(store.approval_prompt_revision("parent").await.unwrap(), 2);
    // A Session widening awaiting (recovery) apply never expires, however
    // long the Controller was down.
    assert!(
        store
            .expire_approvals(i64::MAX - 1)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store
            .managed_call_approval("parent", "apr-a1")
            .await
            .unwrap()
            .unwrap()
            .state,
        ApprovalState::Decided
    );
    // A mutated retry never consumes the decided instance.
    assert!(
        !store
            .mark_approval_admitted("parent", "apr-a1", "fp-2", 2_100)
            .await
            .unwrap()
    );
    assert!(
        store
            .mark_approval_admitted("parent", "apr-a1", "fp-1", 2_100)
            .await
            .unwrap()
    );
    // Session-policy recovery survives admission and expiry until applied.
    let recoverable = store.load_recoverable_approvals(i64::MAX).await.unwrap();
    assert!(recoverable.iter().any(|row| row.approval_id == "apr-a1"));
    assert!(
        store
            .mark_approval_policy_applied("parent", "apr-a1", 2_200)
            .await
            .unwrap()
    );
    assert!(
        !store
            .load_recoverable_approvals(i64::MAX)
            .await
            .unwrap()
            .iter()
            .any(|row| row.approval_id == "apr-a1")
    );
}

async fn pending_policy_past_ttl_preserves_conflict(store: &Store) {
    record(store, &new("p-ttl", "parent", "req-p-ttl", "fp-p", false)).await;
    assert_eq!(
        decided(
            store,
            "parent",
            &[decide("p-ttl", ApprovalDecision::Session)]
        )
        .await,
        ["apr-p-ttl"]
    );
    assert!(
        store
            .expire_approvals(2_000 + TTL + 1)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        store
            .check_approval(
                "parent",
                "req-p-ttl",
                ApprovalScopeKind::Policy,
                "codex",
                "fp-other",
                2_000 + TTL + 1
            )
            .await
            .unwrap(),
        ApprovalLookup::Conflict(ref conflict) if conflict.approval_id == "apr-p-ttl"
    ));
    assert!(
        store
            .mark_approval_policy_applied("parent", "apr-p-ttl", 2_000 + TTL + 2)
            .await
            .unwrap()
    );
}

#[allow(clippy::too_many_lines)] // One deferred-launch walk-through per backend.
async fn deferred_calls(store: &Store) {
    record(store, &new("d1", "parent", "req-d1", "fp", true)).await;
    record(store, &new("d2", "parent", "req-d2", "fp", true)).await;
    record(store, &new("d3", "parent", "req-d3", "fp", true)).await;
    record(store, &new("plain", "parent", "req-plain", "fp", false)).await;
    let mut ids = decided(
        store,
        "parent",
        &[
            decide("d1", ApprovalDecision::Once),
            decide("d2", ApprovalDecision::Decline),
            decide("d3", ApprovalDecision::Once),
            decide("plain", ApprovalDecision::Once),
        ],
    )
    .await;
    ids.sort();
    assert_eq!(ids, ["apr-d1", "apr-d2", "apr-d3", "apr-plain"]);
    let declined = store
        .approval_notice("parent", "approval-notice:apr-d2:declined")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(declined.ledger.state, NoticeDeliveryState::Enqueued);
    assert_eq!(declined.ledger.notice_text, "declined d2");
    // Far beyond the decided TTL: pending launches stay pinned and
    // authorized, plain decided rows expire.
    let changed = store.expire_approvals(i64::MAX - 1).await.unwrap();
    assert_eq!(changed, ["parent"]);
    let state = |id: &'static str| async move {
        store
            .managed_call_approval("parent", id)
            .await
            .unwrap()
            .unwrap()
    };
    assert_eq!(state("apr-plain").await.state, ApprovalState::Expired);
    // A declined deferred call expires after its decided TTL while its
    // durable outcome notice survives.
    assert_eq!(state("apr-d2").await.state, ApprovalState::Expired);
    assert!(
        store
            .approval_notice("parent", "approval-notice:apr-d2:declined")
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(
        state("apr-d1").await.deferred_dispatch_state,
        Some(DeferredDispatchState::Pending)
    );
    assert!(matches!(
        store
            .check_approval(
                "parent",
                "req-d1",
                ApprovalScopeKind::Policy,
                "codex",
                "fp",
                i64::MAX
            )
            .await
            .unwrap(),
        ApprovalLookup::Found(_)
    ));
    let recoverable = store.load_recoverable_approvals(i64::MAX).await.unwrap();
    assert!(recoverable.iter().any(|row| row.approval_id == "apr-d1"));
    // The launch settles only for the exact instance and the parent's call
    // admitted for the approval's request id.
    store
        .execute_for_test(
            "INSERT INTO managed_agent_calls (call_id, parent_session_id, request_id, \
             request_document, child_session_id, state, revision, document, document_sha256) \
             VALUES ('call-1', 'parent', 'req-d1', '{}', 'child-1', 'running', 1, '{}', 'sha'), \
                    ('call-x', 'parent', 'req-other', '{}', 'child-x', 'running', 1, '{}', 'sha')",
        )
        .await
        .unwrap();
    for (fingerprint, call) in [
        ("fp-other", "call-1"),
        ("fp", "call-x"),
        ("fp", "call-missing"),
    ] {
        assert!(
            !store
                .settle_deferred_approval_dispatched("parent", "apr-d1", fingerprint, call, 3_000)
                .await
                .unwrap()
        );
    }
    assert!(
        store
            .settle_deferred_approval_dispatched("parent", "apr-d1", "fp", "call-1", 3_000)
            .await
            .unwrap()
    );
    let launched = state("apr-d1").await;
    assert_eq!(launched.state, ApprovalState::Admitted);
    assert_eq!(launched.deferred_call_id.as_deref(), Some("call-1"));
    let notice = ApprovalNoticeInput {
        notice_text: "failed d3".into(),
        clear_generation: 0,
    };
    assert_eq!(
        store
            .settle_deferred_approval_failed("parent", "apr-d3", &notice, 3_000)
            .await
            .unwrap(),
        DeferredSettlement::Settled
    );
    assert_eq!(
        store
            .settle_deferred_approval_failed("parent", "apr-d3", &notice, 3_000)
            .await
            .unwrap(),
        DeferredSettlement::NotPending
    );
    assert!(
        store
            .approval_notice("parent", "approval-notice:apr-d3:failed")
            .await
            .unwrap()
            .is_some()
    );
    // Terminal rows prune unless an outcome notice is still unsettled.
    assert_eq!(store.prune_terminal_approvals(i64::MAX).await.unwrap(), 3);
    assert!(state_opt(store, "apr-d3").await.is_some());
    assert!(state_opt(store, "apr-d2").await.is_some());
    assert!(state_opt(store, "apr-plain").await.is_none());
}

async fn state_opt(store: &Store, id: &str) -> Option<ManagedCallApproval> {
    store.managed_call_approval("parent", id).await.unwrap()
}

/// Admission consumes only an unexpired instance of an available parent.
async fn admission_guards(store: &Store) {
    record(store, &new("x1", "parent", "req-x1", "fp", false)).await;
    record(store, &new("x2", "parent", "req-x2", "fp", false)).await;
    decided(
        store,
        "parent",
        &[
            decide("x1", ApprovalDecision::Once),
            decide("x2", ApprovalDecision::Once),
        ],
    )
    .await;
    let decided_expiry = 2_000 + TTL;
    assert!(
        !store
            .mark_approval_admitted("parent", "apr-x1", "fp", decided_expiry)
            .await
            .unwrap()
    );
    assert!(
        store
            .mark_approval_admitted("parent", "apr-x1", "fp", decided_expiry - 1)
            .await
            .unwrap()
    );
    store
        .set_sessions_trashed(&["parent".into()], Some(5))
        .await
        .unwrap();
    assert!(
        !store
            .mark_approval_admitted("parent", "apr-x2", "fp", 2_100)
            .await
            .unwrap()
    );
    store
        .set_sessions_trashed(&["parent".into()], None)
        .await
        .unwrap();
}

async fn unavailable_parent(store: &Store) {
    record(store, &new("t1", "trashed", "req-t1", "fp", true)).await;
    assert_eq!(
        decided(store, "trashed", &[decide("t1", ApprovalDecision::Once)]).await,
        ["apr-t1"]
    );
    store
        .set_sessions_trashed(&["trashed".into()], Some(5))
        .await
        .unwrap();
    assert_eq!(
        record(store, &new("t2", "trashed", "req-t2", "fp", false)).await,
        RecordApprovalOutcome::ParentUnavailable
    );
    assert_eq!(
        store
            .decide_approval_batch("trashed", &[], TTL, 2_000)
            .await
            .unwrap(),
        DecideApprovalOutcome::ParentUnavailable
    );
    let notice = ApprovalNoticeInput {
        notice_text: "x".into(),
        clear_generation: 0,
    };
    assert_eq!(
        store
            .settle_deferred_approval_failed("trashed", "apr-t1", &notice, 3_000)
            .await
            .unwrap(),
        DeferredSettlement::ParentUnavailable
    );
    assert!(
        store
            .discard_deferred_approval("trashed", "apr-t1", 3_000)
            .await
            .unwrap()
    );
}

async fn contract(url: &str) {
    let (store, _dir) = open(url).await;
    for id in ["parent", "trashed"] {
        store.insert_session(&session(id)).await.unwrap();
    }
    identity_and_policy(&store).await;
    deferred_calls(&store).await;
    pending_policy_past_ttl_preserves_conflict(&store).await;
    admission_guards(&store).await;
    unavailable_parent(&store).await;
}

#[tokio::test]
async fn sqlite_approval_store_contract() {
    contract("sqlite::memory:").await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_approval_store_contract() {
    let url = std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap();
    contract(&url).await;
    super::launch_tests::launches(&url).await;
}
