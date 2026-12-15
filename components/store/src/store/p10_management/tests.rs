//! Unit, SQLite, and PostgreSQL store tests for the P10-C management plane
//! (`p10_account_grants`, `p10_management_profiles`, `p10_profile_bindings`,
//! and owner budget/admission metrics without double counting).

use super::*;
use crate::digest::hex_sha256;
use crate::store::{
    Store,
    admission_ledger::{
        NewP10AdmissionRecord, NewP10Reservation, P10AdmissionCohort, P10AdmissionDecision,
        P10FreezeRequest, P10HardKind, P10ReservationKey, P10ReservationTransition,
    },
};

fn sample_grant(owner: &str, grantee: &str, schema: &str) -> NewP10AccountGrant {
    NewP10AccountGrant {
        owner_user_id: owner.into(),
        grant_id: None,
        grantee_principal: grantee.into(),
        account_id: "acct-shareable-1".into(),
        credential_id: "cred-secret-id-1".into(),
        entitlement_id: "ent-shareable-1".into(),
        credential_schema: schema.into(),
        allowed_tasks: vec!["chat".into(), "review".into()],
        allowed_agents: vec!["agent-member-1".into()],
        allowed_offerings: vec!["off-openrouter-1".into()],
        scope: P10AccountGrantScope {
            runtime: Some("pi".into()),
            provider: Some("openrouter".into()),
            credential_realm: Some("ordinary".into()),
            workspace_ids: vec!["ws-alpha".into()],
            allow_agent_initiated: false,
        },
        limits: P10AccountGrantLimits {
            max_usd_micros: Some(1_000_000),
            max_tokens: Some(250_000),
            max_concurrency: Some(2),
            max_requests_per_window: Some(30),
            window_seconds: Some(3600),
        },
        expires_at_ms: 10_000,
        now_ms: 1_000,
    }
}

#[allow(clippy::too_many_lines)]
async fn run_p10_management_contract(url: Option<String>) {
    let dir = tempfile::tempdir().unwrap();
    let url = url.unwrap_or_else(|| {
        format!(
            "sqlite://{}?mode=rwc",
            dir.path().join("p10c.sqlite").display()
        )
    });
    let store = Store::connect(&url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();

    // 1. Account Grant schema & forbidden tuple rejections at write time.
    for forbidden_schema in [
        "claude-code-auth-v1",
        "CLAUDE-CODE-AUTH-V2",
        "antigravity-auth-v1",
        "pi-google-ai-ultra-v1",
        "anthropic-oauth-v1",
        "anthropic-api-key-v1",
        "deepseek-api-key-v1",
        "unknown-custom-schema",
    ] {
        let req = sample_grant("owner-a", "member-b", forbidden_schema);
        assert!(
            store.p10_issue_account_grant(&req).await.is_err(),
            "schema {forbidden_schema} must be rejected"
        );
    }
    // Forbidden Pi x Anthropic OAuth tuple even with ordinary-looking schema or realm.
    let mut forbidden_pi = sample_grant("owner-a", "member-b", "ordinary-api-key-v1");
    forbidden_pi.scope.runtime = Some("pi".into());
    forbidden_pi.scope.credential_realm = Some("anthropic".into());
    assert!(store.p10_issue_account_grant(&forbidden_pi).await.is_err());

    // Self-grant and expired grant rejected.
    let self_grant = sample_grant("owner-a", "owner-a", "ordinary-api-key-v1");
    assert!(store.p10_issue_account_grant(&self_grant).await.is_err());
    let mut expired_grant = sample_grant("owner-a", "member-b", "ordinary-api-key-v1");
    expired_grant.expires_at_ms = 999;
    assert!(store.p10_issue_account_grant(&expired_grant).await.is_err());

    // 2. Valid shareable Account Grant CRUD + cross-owner isolation + expiry + revocation.
    let issued = store
        .p10_issue_account_grant(&sample_grant("owner-a", "member-b", "ordinary-api-key-v1"))
        .await
        .unwrap();
    assert_eq!(issued.revision, 1);
    assert!(issued.revoked_at_ms.is_none());

    // Cross-owner read & revoke fail closed.
    assert!(
        store
            .p10_get_account_grant("owner-other", &issued.grant_id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .p10_revoke_account_grant("owner-other", &issued.grant_id, Some(1), 2000)
            .await
            .is_err()
    );

    // Grantee sees active grant before expiry (redacted view: no credential_id/owner_user_id).
    let active = store
        .p10_list_grantee_active_grants("member-b", 5_000)
        .await
        .unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].grant_id, issued.grant_id);
    let view_json = serde_json::to_string(&active[0]).unwrap();
    assert!(!view_json.contains("cred-secret-id-1"));
    assert!(!view_json.contains("owner-a"));

    // Other principals see nothing.
    assert!(
        store
            .p10_list_grantee_active_grants("member-c", 5_000)
            .await
            .unwrap()
            .is_empty()
    );
    // Past expiry sees nothing.
    assert!(
        store
            .p10_list_grantee_active_grants("member-b", 10_000)
            .await
            .unwrap()
            .is_empty()
    );

    // Stale expected_revision refuses revocation; valid revision revokes cleanly.
    assert!(
        store
            .p10_revoke_account_grant("owner-a", &issued.grant_id, Some(99), 2_000)
            .await
            .is_err()
    );
    let revoked = store
        .p10_revoke_account_grant("owner-a", &issued.grant_id, Some(1), 2_000)
        .await
        .unwrap();
    assert_eq!(revoked.revision, 2);
    assert_eq!(revoked.revoked_at_ms, Some(2_000));
    assert!(
        store
            .p10_list_grantee_active_grants("member-b", 2_500)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .p10_list_owner_account_grants("owner-a", false)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store
            .p10_list_owner_account_grants("owner-a", true)
            .await
            .unwrap()
            .len(),
        1
    );

    // 3. Versioned Portolan B profiles: CAS conflict, idempotent replay, op reuse rejection, bindings.
    let payload_v1 = r#"{"runtime":{"required":["hawk"],"preferred":[],"resources":{"cpu_millis":1000,"memory_mib":512,"slots":1}},"execution":{"required":["hawk"],"preferred":[],"resources":{"cpu_millis":1000,"memory_mib":512,"slots":1}},"descendants":{"runtime":{"required":null,"preferred":[],"resources":{"cpu_millis":0,"memory_mib":0,"slots":0}},"execution":{"required":null,"preferred":[],"resources":{"cpu_millis":0,"memory_mib":0,"slots":0}}}}"#;
    let digest_v1 = hex_sha256(payload_v1.as_bytes());
    let put_v1 = PutP10ManagementProfile {
        owner_user_id: "owner-a".into(),
        kind: P10ProfileKind::PlacementProfile,
        slug: "hawk-only".into(),
        expected_revision: 0,
        payload_json: payload_v1.into(),
        payload_digest: digest_v1.clone(),
        archived: false,
        operation_id: "op-prof-1".into(),
        agent_session: None,
        portolan_base: None,
        portolan_digest: None,
        privileged: false,
        now_ms: 1_000,
    };
    let P10ProfileWriteOutcome::Applied(r1) = store
        .p10_put_management_profile(&put_v1, None)
        .await
        .unwrap()
    else {
        panic!("expected Applied");
    };
    assert_eq!(r1.revision, 1);

    // Exact replay with same operation_id returns Replayed without bumping revision.
    let P10ProfileWriteOutcome::Replayed(r1_rep) = store
        .p10_put_management_profile(&put_v1, None)
        .await
        .unwrap()
    else {
        panic!("expected Replayed");
    };
    assert_eq!(r1_rep, r1);

    // Reusing same operation_id with modified payload fails closed.
    let mut bad_replay = put_v1.clone();
    bad_replay.payload_digest = "a".repeat(64);
    assert!(
        store
            .p10_put_management_profile(&bad_replay, None)
            .await
            .is_err()
    );

    // Stale expected_revision returns Conflict with zero writes.
    let mut stale = put_v1.clone();
    stale.operation_id = "op-prof-stale".into();
    let conflict = store
        .p10_put_management_profile(&stale, None)
        .await
        .unwrap();
    assert_eq!(
        conflict,
        P10ProfileWriteOutcome::Conflict {
            current_revision: 1
        }
    );

    // Immutable binding pins exact revision and digest.
    let binding = store
        .p10_bind_profile_revision(&NewP10ProfileBinding {
            owner_user_id: "owner-a".into(),
            target_kind: P10BindingTargetKind::Agent,
            target_id: "agent-1".into(),
            target_revision: 1,
            profile_kind: P10ProfileKind::PlacementProfile,
            profile_slug: "hawk-only".into(),
            profile_revision: 1,
            payload_digest: digest_v1.clone(),
            now_ms: 1_100,
        })
        .await
        .unwrap();
    assert_eq!(binding.profile_revision, 1);
    assert!(
        store
            .p10_list_profile_bindings("owner-other", P10BindingTargetKind::Agent, "agent-1", None)
            .await
            .unwrap()
            .is_empty()
    );

    // 4. Owner-only budget & admission metrics without double counting.
    let make_res = |op: &str, eff: &str, bound: i64| NewP10Reservation {
        owner_user_id: "owner-a".into(),
        operation_id: op.into(),
        effect_id: eff.into(),
        pool: "pool-usd".into(),
        window_id: "w-2026-12".into(),
        kind: P10HardKind::UsdMicros,
        intent_digest: "e".repeat(64),
        policy_revision: 1,
        pricing_revision: 1,
        lease_epoch: 1,
        limit_amount: 100_000,
        bound_amount: Some(bound),
        admission_id: None,
        now_ms: 1_000,
    };
    let make_key = |op: &str, eff: &str| P10ReservationKey {
        owner_user_id: "owner-a".into(),
        operation_id: op.into(),
        effect_id: eff.into(),
        pool: "pool-usd".into(),
        window_id: "w-2026-12".into(),
        kind: P10HardKind::UsdMicros,
    };
    // Four disjoint rows:
    // - op-1: final (bound 20k, settled 12k)
    // - op-2: dispatched (bound 15k)
    // - op-3: unknown (bound 25k)
    // - op-4: non_dispatch (bound 10k -> cancelled, contributes 0)
    for (op, eff, bound) in [
        ("op-m1", "eff-m1", 20_000),
        ("op-m2", "eff-m2", 15_000),
        ("op-m3", "eff-m3", 25_000),
        ("op-m4", "eff-m4", 10_000),
    ] {
        store
            .p10_hold_bound(&["global"], &["launch"], &make_res(op, eff, bound))
            .await
            .unwrap();
    }
    store
        .p10_transition_reservation(
            &make_key("op-m1", "eff-m1"),
            &P10ReservationTransition::MarkDispatched,
            1_001,
        )
        .await
        .unwrap();
    store
        .p10_transition_reservation(
            &make_key("op-m1", "eff-m1"),
            &P10ReservationTransition::SettleFinal {
                charged_amount: 12_000,
                receipt_ref: "rcpt-1".into(),
            },
            1_002,
        )
        .await
        .unwrap();
    store
        .p10_transition_reservation(
            &make_key("op-m2", "eff-m2"),
            &P10ReservationTransition::MarkDispatched,
            1_003,
        )
        .await
        .unwrap();
    store
        .p10_transition_reservation(
            &make_key("op-m3", "eff-m3"),
            &P10ReservationTransition::MarkUnknown,
            1_004,
        )
        .await
        .unwrap();
    store
        .p10_transition_reservation(
            &make_key("op-m4", "eff-m4"),
            &P10ReservationTransition::MarkNonDispatch {
                receipt_ref: "non-dispatch-4".into(),
            },
            1_005,
        )
        .await
        .unwrap();

    // Record a denied admission row and a default-off freeze row.
    store
        .p10_append_admission(&NewP10AdmissionRecord {
            owner_user_id: "owner-a".into(),
            admission_id: "adm-deny-1".into(),
            session_id: "sess-1".into(),
            incarnation: 0,
            effect_id: "eff-deny-1".into(),
            operation_id: "op-deny-1".into(),
            intent_digest: "d".repeat(64),
            policy_revision: 1,
            pricing_revision: 1,
            freeze_scopes: vec!["global".into()],
            freeze_capabilities: vec!["launch".into()],
            legacy_binding_digest: "c".repeat(64),
            cohort: P10AdmissionCohort::PreP7,
            required_policy_schema: None,
            policy_digest: None,
            derived_maximum_json: "{}".into(),
            runtime_enrollment: "ovh".into(),
            execution_enrollment: "hawk".into(),
            supply_generation: "gen-1".into(),
            floor_digest: "b".repeat(64),
            lease_epoch: 1,
            decision: P10AdmissionDecision::Denied,
            refusal_code: Some("budget".into()),
            now_ms: 1_010,
            verify_legacy_session: false,
        })
        .await
        .unwrap();
    store
        .p10_freeze_admission(&P10FreezeRequest {
            scope: "global".into(),
            capability: "launch".into(),
            reason: "default-off-cutover".into(),
            in_flight_drained: false,
            min_reader_schema: 1,
            now_ms: 1_020,
        })
        .await
        .unwrap();

    let metrics = store.p10_owner_admission_metrics("owner-a").await.unwrap();
    assert_eq!(metrics.pools.len(), 1);
    assert_eq!(metrics.total_settled_usd_micros, 12_000);
    assert_eq!(metrics.total_reserved_usd_micros, 15_000);
    assert_eq!(metrics.total_unknown_usd_micros, 25_000);
    // Remaining = 100_000 - (12_000 + 15_000 + 25_000) = 48_000 (non_dispatch = 0, zero double counting).
    assert_eq!(metrics.total_remaining_usd_micros, 48_000);
    assert_eq!(metrics.denied_count, 1);
    assert_eq!(metrics.active_freezes, 1);
    assert!(!metrics.live_cutover_enabled);

    // Other owner sees zero of owner-a's spend/admissions!
    let other_metrics = store
        .p10_owner_admission_metrics("owner-other")
        .await
        .unwrap();
    assert!(other_metrics.pools.is_empty());
    assert_eq!(other_metrics.total_settled_usd_micros, 0);
    assert_eq!(other_metrics.denied_count, 0);
}

#[tokio::test]
async fn sqlite_p10_management_contract() {
    run_p10_management_contract(None).await;
}

#[tokio::test]
#[ignore = "requires the isolated PostgreSQL fixture"]
async fn postgres_p10_management_contract() {
    let url = std::env::var("MATRIX_TEST_POSTGRES_URL")
        .or_else(|_| {
            std::env::vars()
                .find(|(key, _)| key.ends_with("_TEST_POSTGRES_URL"))
                .map(|(_, val)| val)
                .ok_or(std::env::VarError::NotPresent)
        })
        .expect("isolated PostgreSQL URL required");
    run_p10_management_contract(Some(url)).await;
}
