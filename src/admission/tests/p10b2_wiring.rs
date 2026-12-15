//! Wave P10-B2 live call-site wiring & fault-injection conformance matrix
//! (`specs/changes/chg-m084ea-p10-unified-placement-policy/spec.md`).

use super::*;
use crate::admission::tests::p10b_enforcement::{
    OWNER_ALICE, p7_floors, seed_pre_p7_and_p7_sessions,
};
use crate::machine_auth::MachineIdentity;
use crate::matrix_policy_floor::tests::fixture;
use crate::store::Store;
use crate::store::admission_ledger::{
    P10AdmissionCohort, P10FreezeRequest, P10HardKind, P10ReservationState, P10UnfreezeRequest,
};
use crate::store::policy_profiles::EffectivePolicy;
use ring::signature::Ed25519KeyPair;
use std::net::Ipv4Addr;

fn sign_floor_evidence(e: &Evidence) -> (Vec<u8>, Vec<u8>) {
    let signer = Ed25519KeyPair::from_seed_unchecked(&[42; 32]).unwrap();
    let bytes = serde_json::to_vec(e).unwrap();
    let tag: &[u8] = match e.boundary {
        Boundary::Controller => b"matrix-policy-floor/v1/controller\0",
        Boundary::Machine => b"matrix-policy-floor/v1/machine\0",
    };
    let sig = signer
        .sign(&[tag, bytes.as_slice()].concat())
        .as_ref()
        .to_vec();
    (bytes, sig)
}

#[allow(clippy::too_many_arguments)]
fn signed_egress_reply(
    id: &MachineIdentity,
    epoch: &str,
    challenge: &str,
    ipv4: &str,
    floor_digest: &str,
    boot_id: &str,
    confinement_capable: bool,
    anthropic: bool,
    google: bool,
    observed_at_ms: i64,
) -> String {
    let facts = serde_json::json!({
        "authorized": { "anthropic": anthropic, "google": google },
        "ipv4_egress": ipv4,
        "global_ipv6_route": false,
        "floor_file_digest": floor_digest,
        "confinement_capable": confinement_capable,
        "boot_id": boot_id,
        "observed_at_ms": observed_at_ms,
    });
    let proof = serde_json::to_vec(&("matrix.egress_facts.v1:", epoch, challenge, &facts)).unwrap();
    let signature = id.sign(&proof).unwrap();
    format!(
        "matrix.egress_facts.v1:{}",
        serde_json::json!({
            "challenge": challenge,
            "facts": facts,
            "signature": signature,
        })
    )
}

async fn enable_p10_capability(store: &Store, scope: &str, capability: &str) {
    let frozen = store
        .p10_freeze_admission(&P10FreezeRequest {
            scope: scope.into(),
            capability: capability.into(),
            reason: "p10b2-test-enable".into(),
            in_flight_drained: true,
            min_reader_schema: 1,
            now_ms: 100_000,
        })
        .await
        .unwrap();
    store
        .p10_unfreeze_admission(&P10UnfreezeRequest {
            scope: scope.into(),
            capability: capability.into(),
            expected_freeze_epoch: frozen.freeze_epoch,
            evidence_digest: "e".repeat(64),
            evidence_observed_at_ms: 100_500,
            explicit_unfreeze: true,
            enable_enforcement: true,
            now_ms: 101_000,
        })
        .await
        .unwrap();
}

#[test]
fn egress_facts_89s_pass_90s_expiry_replay_and_immediate_invalidation() {
    let dir = tempfile::tempdir().unwrap();
    let ovh_id = MachineIdentity::load_or_create(dir.path()).unwrap();
    let tracker = EgressEvidenceTracker::new();
    let digest = "a".repeat(64);
    let boot_1 = uuid::Uuid::new_v4().to_string();
    let boot_2 = uuid::Uuid::new_v4().to_string();

    let enrollment = tracker
        .register_connection("ovh", "epoch-1", ovh_id.public_key(), 1)
        .unwrap();
    tracker
        .issue_challenge("ovh", "epoch-1", "chal-001", 100)
        .unwrap();
    let reply = signed_egress_reply(
        &ovh_id,
        "epoch-1",
        "chal-001",
        "40.160.141.233",
        &digest,
        &boot_1,
        true,
        true,
        true,
        50_000,
    );
    let obs = tracker
        .record_signed_reply("ovh", "epoch-1", &reply, 50_500, 105)
        .unwrap();
    assert_eq!(obs.sequence, 1);
    assert_eq!(obs.observed_monotonic_secs, 100);

    // 89s passes (100 + 89 = 189).
    assert!(tracker.observe_fresh("ovh", 189).is_some());
    assert_eq!(
        tracker.egress_condition(
            "ovh",
            EgressVendor::Anthropic,
            Some(&enrollment),
            Some(&digest),
            Some(Ipv4Addr::new(40, 160, 141, 233)),
            189,
        ),
        Condition::Verified
    );

    // 90s expires immediately (100 + 90 = 190).
    assert!(tracker.observe_fresh("ovh", 190).is_none());
    assert_ne!(
        tracker.egress_condition(
            "ovh",
            EgressVendor::Anthropic,
            Some(&enrollment),
            Some(&digest),
            Some(Ipv4Addr::new(40, 160, 141, 233)),
            190,
        ),
        Condition::Verified
    );

    // Replay of the exact same reply / challenge is rejected and clears evidence.
    assert_eq!(
        tracker.record_signed_reply("ovh", "epoch-1", &reply, 50_500, 110),
        Err(EgressInvalidationReason::ReplayDetected)
    );
    assert!(tracker.observe_fresh("ovh", 110).is_none());

    // Re-issue fresh challenge at t=120 -> valid, then test boot/route/digest/gen/policy/disconnect invalidations.
    let refresh = |chal: &str, t: u64, ip: &str, dig: &str, boot: &str, cap: bool| {
        tracker.issue_challenge("ovh", "epoch-1", chal, t).unwrap();
        let raw = signed_egress_reply(
            &ovh_id, "epoch-1", chal, ip, dig, boot, cap, true, true, 60_000,
        );
        tracker.record_signed_reply("ovh", "epoch-1", &raw, 60_000, t + 1)
    };

    assert!(refresh("chal-002", 120, "40.160.141.233", &digest, &boot_1, true).is_ok());
    assert!(tracker.observe_fresh("ovh", 121).is_some());

    // Boot ID change -> immediate BootChange invalidation.
    assert_eq!(
        refresh("chal-003", 125, "40.160.141.233", &digest, &boot_2, true),
        Err(EgressInvalidationReason::BootChange)
    );
    assert!(tracker.observe_fresh("ovh", 126).is_none());

    // Route / IPv4 change -> immediate RouteChange invalidation.
    assert!(refresh("chal-004", 130, "40.160.141.233", &digest, &boot_1, true).is_ok());
    assert_eq!(
        refresh("chal-005", 135, "198.51.100.7", &digest, &boot_1, true),
        Err(EgressInvalidationReason::RouteChange)
    );
    assert!(tracker.observe_fresh("ovh", 136).is_none());

    // Floor digest change -> immediate PolicyChange invalidation.
    assert!(refresh("chal-006", 140, "40.160.141.233", &digest, &boot_1, true).is_ok());
    assert_eq!(
        refresh(
            "chal-007",
            145,
            "40.160.141.233",
            &"b".repeat(64),
            &boot_1,
            true
        ),
        Err(EgressInvalidationReason::PolicyChange)
    );
    assert!(tracker.observe_fresh("ovh", 146).is_none());

    // Confinement failure -> immediate ConfinementFailed invalidation.
    assert!(refresh("chal-008", 150, "40.160.141.233", &digest, &boot_1, true).is_ok());
    assert_eq!(
        refresh("chal-009", 155, "40.160.141.233", &digest, &boot_1, false),
        Err(EgressInvalidationReason::ConfinementFailed)
    );
    assert!(tracker.observe_fresh("ovh", 156).is_none());

    // Generation change and policy revision change immediately invalidate.
    assert!(refresh("chal-010", 160, "40.160.141.233", &digest, &boot_1, true).is_ok());
    tracker.note_generation_change("ovh", "gen-v2");
    assert!(tracker.observe_fresh("ovh", 161).is_none());
    assert_eq!(
        tracker.last_invalidation("ovh"),
        Some(EgressInvalidationReason::GenerationChange)
    );

    assert!(refresh("chal-011", 170, "40.160.141.233", &digest, &boot_1, true).is_ok());
    tracker.note_policy_change("ovh", 2);
    assert!(tracker.observe_fresh("ovh", 171).is_none());
    assert_eq!(
        tracker.last_invalidation("ovh"),
        Some(EgressInvalidationReason::PolicyChange)
    );

    // Replacing connection with a new enrollment key invalidates and protects against stale disconnect.
    let dir2 = tempfile::tempdir().unwrap();
    let other_id = MachineIdentity::load_or_create(dir2.path()).unwrap();
    tracker
        .register_connection("ovh", "epoch-2", other_id.public_key(), 2)
        .unwrap();
    assert_eq!(
        tracker.last_invalidation("ovh"),
        Some(EgressInvalidationReason::EnrollmentChange)
    );
    tracker
        .issue_challenge("ovh", "epoch-2", "chal-new", 200)
        .unwrap();
    let raw_new = signed_egress_reply(
        &other_id,
        "epoch-2",
        "chal-new",
        "40.160.141.233",
        &digest,
        &boot_1,
        true,
        true,
        true,
        70_000,
    );
    assert!(
        tracker
            .record_signed_reply("ovh", "epoch-2", &raw_new, 70_000, 201)
            .is_ok()
    );
    // Stale disconnect from epoch-1 MUST NOT wipe epoch-2.
    tracker.invalidate_on_disconnect("ovh", "epoch-1");
    assert!(tracker.observe_fresh("ovh", 205).is_some());
    // Disconnect on current epoch-2 immediately clears evidence.
    tracker.invalidate_on_disconnect("ovh", "epoch-2");
    assert!(tracker.observe_fresh("ovh", 205).is_none());
}

#[test]
fn independent_guard_a_b_machine_flip_and_forged_controller_allow_refusal() {
    // Flip Guard A, Guard B, Frozen, and Egress independently in Active mode.
    let ok_gate = DualGuardGate {
        guard_a: Condition::Verified,
        guard_b: Condition::Verified,
        frozen: false,
        mode: EnforcementMode::Active,
    };
    assert_eq!(
        evaluate_controller_gate(ok_gate, true, Some(Condition::Verified)),
        ControllerGateDecision::ActiveAllow
    );
    assert_eq!(
        evaluate_controller_gate(
            DualGuardGate {
                guard_a: Condition::Failed,
                ..ok_gate
            },
            true,
            Some(Condition::Verified),
        ),
        ControllerGateDecision::Denied(EnforcementDenial::GuardA)
    );
    assert_eq!(
        evaluate_controller_gate(
            DualGuardGate {
                guard_b: Condition::Unknown,
                ..ok_gate
            },
            true,
            Some(Condition::Verified),
        ),
        ControllerGateDecision::Denied(EnforcementDenial::GuardB)
    );
    assert_eq!(
        evaluate_controller_gate(
            DualGuardGate {
                frozen: true,
                ..ok_gate
            },
            true,
            Some(Condition::Verified),
        ),
        ControllerGateDecision::Denied(EnforcementDenial::Frozen)
    );
    assert_eq!(
        evaluate_controller_gate(ok_gate, true, Some(Condition::Unknown)),
        ControllerGateDecision::Denied(EnforcementDenial::Floor(Denial::Expired))
    );
    assert_eq!(
        evaluate_controller_gate(ok_gate, true, Some(Condition::Failed)),
        ControllerGateDecision::Denied(EnforcementDenial::Floor(Denial::Confinement))
    );

    // DefaultOff preserves legacy allow while recording shadow_would_allow = false.
    let default_off = DualGuardGate {
        guard_a: Condition::Verified,
        guard_b: Condition::Verified,
        frozen: false,
        mode: EnforcementMode::DefaultOff,
    };
    assert_eq!(
        evaluate_controller_gate(default_off, true, Some(Condition::Unknown)),
        ControllerGateDecision::DefaultOffAllow {
            shadow_would_allow: false
        }
    );

    // Forged positive Controller decision CANNOT bypass independent MachineGate on Hawk/Falcon.
    for host in [HostKind::Hawk, HostKind::Falcon] {
        let (v, e) = fixture(Provider::ClaudeCode, host, Boundary::Machine);
        let (bytes, sig) = sign_floor_evidence(&e);
        let mg = MachineGate::new(EnforcementMode::Active);
        let forged = MachineLocalStatus {
            mode: EnforcementMode::Active,
            lease_fenced: false,
            controller_claimed_allow: true,
        };
        assert!(
            mg.verify_independent_floor(
                &v,
                SignedEvidence {
                    bytes: &bytes,
                    signature: &sig
                },
                0,
                &forged,
                &Option2AContext::strict_isolated(),
            )
            .is_err()
        );
    }
}

#[tokio::test]
async fn legacy_pre_p7_and_p7_session_resume_immutable_bindings_and_default_off() {
    let dir = tempfile::tempdir().unwrap();
    let url = format!(
        "sqlite://{}",
        dir.path().join("p10b2_legacy.sqlite").display()
    );
    let store = Store::connect(&url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();

    let (pre_p7_id, p7_id, _digest, _snap) = seed_pre_p7_and_p7_sessions(&store).await;
    let pre_before = store
        .read_shadow_session(OWNER_ALICE, &pre_p7_id)
        .await
        .unwrap()
        .unwrap();
    let p7_before = store
        .read_shadow_session(OWNER_ALICE, &p7_id)
        .await
        .unwrap()
        .unwrap();

    let tracker = EgressEvidenceTracker::new();
    let floors = p7_floors(500_000);
    let legacy_max = EffectivePolicy {
        spend_micros: Some(200_000),
        ..EffectivePolicy::default()
    };
    let budgets = vec![(
        "owner".to_owned(),
        "day".to_owned(),
        HardKind::UsdMicros,
        500_000,
        Some(50_000),
    )];

    // 1. DefaultOff: returns Ok(None) with zero admission/reservation writes.
    let res_off = admit_session_effect_if_active(
        &store,
        &tracker,
        50,
        &LiveSessionEffectRequest {
            owner_user_id: OWNER_ALICE,
            session_id: &pre_p7_id,
            provider: "codex",
            runtime_machine_id: "Hawk",
            execution_machine_id: "Hawk",
            supply_generation: "g1",
            operation_id: "op-off-1",
            effect_id: "eff-off-1",
            capability: P10_CAP_DELIVER,
            guard_a: Condition::Verified,
            guard_b: Condition::Verified,
            expected_enrollment: None,
            expected_floor_digest: None,
            expected_ipv4: None,
            policy_revision: 1,
            pricing_revision: 1,
            lease_epoch: 1,
            current_floors: &floors,
            recorded_pre_p7_legacy_maximum: Some(&legacy_max),
            budget_limits: &budgets,
            now_ms: 100_000,
        },
    )
    .await
    .unwrap();
    assert!(res_off.is_none());

    // 2. Enable P10 enforcement on deliver & launch.
    enable_p10_capability(&store, P10_SCOPE_GLOBAL, P10_CAP_DELIVER).await;
    enable_p10_capability(&store, P10_SCOPE_GLOBAL, P10_CAP_LAUNCH).await;

    // 3. Resume pre-P7 session (required_policy_schema IS NULL) -> separate admission + reservation.
    let (pre_adm, pre_guard) = admit_session_effect_if_active(
        &store,
        &tracker,
        50,
        &LiveSessionEffectRequest {
            owner_user_id: OWNER_ALICE,
            session_id: &pre_p7_id,
            provider: "codex",
            runtime_machine_id: "Hawk",
            execution_machine_id: "Hawk",
            supply_generation: "g1",
            operation_id: "op-pre-p7-1",
            effect_id: "eff-pre-p7-1",
            capability: P10_CAP_DELIVER,
            guard_a: Condition::Verified,
            guard_b: Condition::Verified,
            expected_enrollment: None,
            expected_floor_digest: None,
            expected_ipv4: None,
            policy_revision: 1,
            pricing_revision: 1,
            lease_epoch: 1,
            current_floors: &floors,
            recorded_pre_p7_legacy_maximum: Some(&legacy_max),
            budget_limits: &budgets,
            now_ms: 200_000,
        },
    )
    .await
    .unwrap()
    .expect("active mode must emit durable admission + guard");
    assert_eq!(pre_adm.admission.cohort, P10AdmissionCohort::PreP7);
    assert_eq!(pre_adm.admission.required_policy_schema, None);
    pre_guard.mark_dispatched(&store, 200_100).await.unwrap();
    pre_guard
        .settle_final(&store, "rcpt-pre-p7-1", 40_000, 200_200)
        .await
        .unwrap();

    // 4. Resume P7-required session (required_policy_schema = 1) with fresh OVH egress evidence.
    let id_dir = tempfile::tempdir().unwrap();
    let ovh_id = MachineIdentity::load_or_create(id_dir.path()).unwrap();
    let floor_digest = "f".repeat(64);
    let boot = uuid::Uuid::new_v4().to_string();
    tracker
        .register_connection("Ovh", "ep-ovh", ovh_id.public_key(), 1)
        .unwrap();
    tracker
        .issue_challenge("Ovh", "ep-ovh", "ch-ovh-1", 100)
        .unwrap();
    let raw = signed_egress_reply(
        &ovh_id,
        "ep-ovh",
        "ch-ovh-1",
        "40.160.141.233",
        &floor_digest,
        &boot,
        true,
        true,
        true,
        200_000,
    );
    tracker
        .record_signed_reply("Ovh", "ep-ovh", &raw, 200_000, 101)
        .unwrap();

    let (p7_adm, p7_guard) = admit_session_effect_if_active(
        &store,
        &tracker,
        150,
        &LiveSessionEffectRequest {
            owner_user_id: OWNER_ALICE,
            session_id: &p7_id,
            provider: "claude-code",
            runtime_machine_id: "Ovh",
            execution_machine_id: "Hawk",
            supply_generation: "g1",
            operation_id: "op-p7-1",
            effect_id: "eff-p7-1",
            capability: P10_CAP_LAUNCH,
            guard_a: Condition::Verified,
            guard_b: Condition::Verified,
            expected_enrollment: None,
            expected_floor_digest: Some(&floor_digest),
            expected_ipv4: Some(Ipv4Addr::new(40, 160, 141, 233)),
            policy_revision: 1,
            pricing_revision: 1,
            lease_epoch: 1,
            current_floors: &floors,
            recorded_pre_p7_legacy_maximum: None,
            budget_limits: &budgets,
            now_ms: 210_000,
        },
    )
    .await
    .unwrap()
    .expect("active mode must admit valid P7 session");
    assert_eq!(p7_adm.admission.cohort, P10AdmissionCohort::P7SchemaV1);
    assert_eq!(p7_adm.admission.required_policy_schema, Some(1));
    assert!(p7_adm.admission.policy_digest.is_some());

    // Simulate timeout/ambiguous dispatch -> MarkUnknown retains full bound and blocks retry/fallback!
    p7_guard.mark_dispatched(&store, 210_100).await.unwrap();
    p7_guard.mark_unknown(&store, 210_200).await.unwrap();
    let row = store
        .load_p10_reservation(&p7_guard.keys[0])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.state, P10ReservationState::Unknown);
    assert_eq!(row.bound_amount, 50_000);
    assert_eq!(
        check_no_unknown_prior_dispatch(&store, &p7_guard.keys[0]).await,
        Err(P10LiveGateError::UnknownPriorDispatch {
            operation_id: "op-p7-1".into()
        })
    );

    // Verify legacy sessions & session_agents bindings are byte-for-byte immutable.
    let pre_after = store
        .read_shadow_session(OWNER_ALICE, &pre_p7_id)
        .await
        .unwrap()
        .unwrap();
    let p7_after = store
        .read_shadow_session(OWNER_ALICE, &p7_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pre_before, pre_after);
    assert_eq!(p7_before, p7_after);

    // Corrupt P7 snapshot -> resume MUST fail closed!
    store
        .execute_for_test(
            "UPDATE session_agents SET policy_snapshot = '{\"corrupt\":true}' \
             WHERE session_id = 'sess-p7-v1' AND state = 'active'",
        )
        .await
        .unwrap();
    let corrupt_err = admit_session_effect_if_active(
        &store,
        &tracker,
        155,
        &LiveSessionEffectRequest {
            owner_user_id: OWNER_ALICE,
            session_id: &p7_id,
            provider: "claude-code",
            runtime_machine_id: "Ovh",
            execution_machine_id: "Hawk",
            supply_generation: "g1",
            operation_id: "op-p7-corrupt",
            effect_id: "eff-p7-corrupt",
            capability: P10_CAP_LAUNCH,
            guard_a: Condition::Verified,
            guard_b: Condition::Verified,
            expected_enrollment: None,
            expected_floor_digest: Some(&floor_digest),
            expected_ipv4: Some(Ipv4Addr::new(40, 160, 141, 233)),
            policy_revision: 1,
            pricing_revision: 1,
            lease_epoch: 1,
            current_floors: &floors,
            recorded_pre_p7_legacy_maximum: None,
            budget_limits: &budgets,
            now_ms: 220_000,
        },
    )
    .await;
    assert!(matches!(
        corrupt_err,
        Err(P10LiveGateError::AdmissionRejected(_))
    ));
}

#[test]
fn independent_design_vs_implementation_review_counters_and_option_2a_non_transfer() {
    // Independent design vs implementation review limits never conflate.
    assert!(check_independent_review_rounds(true, 0, 3, 1, 3).is_ok());
    assert_eq!(
        check_independent_review_rounds(true, 1, 0, 1, 3),
        Err(P10LiveGateError::ReviewRoundLimitExceeded {
            kind: "design_review",
            limit: 1,
        })
    );
    assert!(check_independent_review_rounds(false, 1, 2, 1, 3).is_ok());
    assert_eq!(
        check_independent_review_rounds(false, 0, 3, 1, 3),
        Err(P10LiveGateError::ReviewRoundLimitExceeded {
            kind: "implementation_review",
            limit: 3,
        })
    );

    // Option 2A non-transferability across all 8 restricted roles.
    let (v, e) = fixture(Provider::Antigravity, HostKind::Hawk, Boundary::Controller);
    let verified = crate::matrix_policy_floor::tests::verified(&v, &e).unwrap();
    assert!(verified.floor().local_root_residual());
    let (_, mut base_intent, _) = super::setup();
    base_intent.scope = verified.scope().clone();
    base_intent.kind = InvocationKind::Direct;
    base_intent.parent = None;
    base_intent.depth = 0;

    let root_ctx = option_2a_context_from_intent(&base_intent, false, false);
    assert_eq!(
        root_ctx.validate_for_floor(verified.floor(), verified.scope()),
        Ok(())
    );

    let cases: Vec<Option2AContext> = vec![
        {
            let mut i = super::setup().1;
            i.scope = verified.scope().clone();
            i.kind = InvocationKind::Direct;
            i.parent = Some("parent-sess".into());
            i.depth = 1;
            option_2a_context_from_intent(&i, false, false)
        },
        {
            let mut i = super::setup().1;
            i.scope = verified.scope().clone();
            i.scope.role = Role::Browser;
            i.kind = InvocationKind::Direct;
            i.parent = None;
            i.depth = 0;
            option_2a_context_from_intent(&i, false, false)
        },
        {
            let mut i = super::setup().1;
            i.scope = verified.scope().clone();
            i.kind = InvocationKind::Automation;
            i.parent = None;
            i.depth = 0;
            option_2a_context_from_intent(&i, false, false)
        },
        {
            let mut i = super::setup().1;
            i.scope = verified.scope().clone();
            i.kind = InvocationKind::Fork;
            i.parent = None;
            i.depth = 0;
            option_2a_context_from_intent(&i, false, false)
        },
        {
            let mut i = super::setup().1;
            i.scope = verified.scope().clone();
            i.kind = InvocationKind::Managed;
            i.parent = None;
            i.depth = 0;
            option_2a_context_from_intent(&i, false, false)
        },
        option_2a_context_from_intent(&base_intent, true, false),
        {
            let mut i = super::setup().1;
            i.scope = verified.scope().clone();
            i.kind = InvocationKind::Subagent;
            i.parent = None;
            i.depth = 0;
            option_2a_context_from_intent(&i, false, false)
        },
        option_2a_context_from_intent(&base_intent, false, true),
    ];
    for ctx in cases {
        assert_eq!(
            ctx.validate_for_floor(verified.floor(), verified.scope()),
            Err(EnforcementDenial::Option2ABoundary)
        );
    }
}

#[tokio::test]
async fn unknown_outcome_hold_retains_budget_and_non_dispatch_releases_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let url = format!(
        "sqlite://{}",
        dir.path().join("p10b2_holds.sqlite").display()
    );
    let store = Store::connect(&url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    enable_p10_capability(&store, P10_SCOPE_GLOBAL, P10_CAP_CREATE).await;

    // 1. Confirmed pre-dispatch refusal releases hold via MarkNonDispatch.
    let guard_refused = reserve_controller_operation_if_active(
        &store,
        OWNER_ALICE,
        "op-create-refused",
        "eff-create-refused",
        "codex",
        None,
        &[P10_CAP_CREATE],
        P10_CAP_CREATE,
        Condition::Verified,
        Condition::Verified,
        "session_create",
        "active",
        P10HardKind::Concurrency,
        1,
        1,
        10_000,
    )
    .await
    .unwrap()
    .expect("active mode must reserve");
    guard_refused
        .mark_non_dispatch(&store, "rcpt-400", 10_100)
        .await
        .unwrap();
    let exp_after_nondispatch = store
        .p10_pool_exposure(
            OWNER_ALICE,
            "session_create",
            "active",
            P10HardKind::Concurrency,
            1,
        )
        .await
        .unwrap();
    assert_eq!(exp_after_nondispatch.remaining, 1);

    // 2. Dispatched -> timeout/unknown retains the single slot forever until reconciled (no auto-refund).
    let guard_unknown = reserve_controller_operation_if_active(
        &store,
        OWNER_ALICE,
        "op-create-timeout",
        "eff-create-timeout",
        "codex",
        None,
        &[P10_CAP_CREATE],
        P10_CAP_CREATE,
        Condition::Verified,
        Condition::Verified,
        "session_create",
        "active",
        P10HardKind::Concurrency,
        1,
        1,
        10_200,
    )
    .await
    .unwrap()
    .expect("slot available after non-dispatch");
    guard_unknown.mark_dispatched(&store, 10_250).await.unwrap();
    guard_unknown.mark_unknown(&store, 10_300).await.unwrap();

    let exp_unknown = store
        .p10_pool_exposure(
            OWNER_ALICE,
            "session_create",
            "active",
            P10HardKind::Concurrency,
            1,
        )
        .await
        .unwrap();
    assert_eq!(exp_unknown.uncertain_held, 1);
    assert_eq!(exp_unknown.remaining, 0);

    // Retrying same operation/effect fails with UnknownPriorDispatch; new operation hits budget exhaustion.
    let retry = reserve_controller_operation_if_active(
        &store,
        OWNER_ALICE,
        "op-create-timeout",
        "eff-create-timeout",
        "codex",
        None,
        &[P10_CAP_CREATE],
        P10_CAP_CREATE,
        Condition::Verified,
        Condition::Verified,
        "session_create",
        "active",
        P10HardKind::Concurrency,
        1,
        1,
        10_400,
    )
    .await;
    assert!(matches!(
        retry,
        Err(P10LiveGateError::UnknownPriorDispatch { .. })
    ));

    let next_op = reserve_controller_operation_if_active(
        &store,
        OWNER_ALICE,
        "op-create-other",
        "eff-create-other",
        "codex",
        None,
        &[P10_CAP_CREATE],
        P10_CAP_CREATE,
        Condition::Verified,
        Condition::Verified,
        "session_create",
        "active",
        P10HardKind::Concurrency,
        1,
        1,
        10_500,
    )
    .await;
    assert!(matches!(
        next_op,
        Err(P10LiveGateError::AdmissionRejected(_))
    ));
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL fixture via `just test-postgres`"]
async fn postgres_p10b2_live_wiring_legacy_resume_and_unknown_holds() {
    let url = std::env::var("MATRIX_TEST_POSTGRES_URL")
        .ok()
        .or_else(|| {
            std::env::vars()
                .find(|(key, _)| key.ends_with("_TEST_POSTGRES_URL"))
                .map(|(_, value)| value)
        })
        .expect("isolated PostgreSQL fixture URL required");
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect(&url, dir.path().join("pg-artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let (pre_p7_id, p7_id, _digest, _snap) = seed_pre_p7_and_p7_sessions(&store).await;
    enable_p10_capability(&store, P10_SCOPE_GLOBAL, P10_CAP_DELIVER).await;

    let tracker = EgressEvidenceTracker::new();
    let floors = p7_floors(500_000);
    let legacy_max = EffectivePolicy {
        spend_micros: Some(200_000),
        ..EffectivePolicy::default()
    };
    let budgets = vec![(
        "pg_owner".to_owned(),
        "day".to_owned(),
        HardKind::UsdMicros,
        500_000,
        Some(50_000),
    )];
    let (adm, guard) = admit_session_effect_if_active(
        &store,
        &tracker,
        50,
        &LiveSessionEffectRequest {
            owner_user_id: OWNER_ALICE,
            session_id: &pre_p7_id,
            provider: "codex",
            runtime_machine_id: "Hawk",
            execution_machine_id: "Hawk",
            supply_generation: "g1",
            operation_id: "pg-op-pre-p7",
            effect_id: "pg-eff-pre-p7",
            capability: P10_CAP_DELIVER,
            guard_a: Condition::Verified,
            guard_b: Condition::Verified,
            expected_enrollment: None,
            expected_floor_digest: None,
            expected_ipv4: None,
            policy_revision: 1,
            pricing_revision: 1,
            lease_epoch: 1,
            current_floors: &floors,
            recorded_pre_p7_legacy_maximum: Some(&legacy_max),
            budget_limits: &budgets,
            now_ms: 300_000,
        },
    )
    .await
    .unwrap()
    .expect("active postgres mode must emit durable admission + guard");
    assert_eq!(adm.admission.cohort, P10AdmissionCohort::PreP7);
    guard.mark_dispatched(&store, 300_100).await.unwrap();
    guard.mark_unknown(&store, 300_200).await.unwrap();
    assert_eq!(
        check_no_unknown_prior_dispatch(&store, &guard.keys[0]).await,
        Err(P10LiveGateError::UnknownPriorDispatch {
            operation_id: "pg-op-pre-p7".into(),
        })
    );
    // P7 session remains intact and unmodified in PostgreSQL.
    let p7_row = store
        .read_shadow_session(OWNER_ALICE, &p7_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(p7_row.required_policy_schema, Some(1));
}

#[tokio::test]
async fn supervisor_hydrates_persisted_freezes_from_store_and_fails_closed_on_load_error() {
    use crate::core::Hub;
    use crate::project_placement::RuntimeRestrictions;
    use crate::runtime_router::RuntimeRouter;
    use crate::supervisor::Supervisor;
    use std::sync::Arc;

    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", dir.path().join("p10b2_sup.sqlite").display());
    let store = Store::connect(&url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();

    // Persist a freeze on `launch` and `deliver` in the durable store.
    for cap in [P10_CAP_LAUNCH, P10_CAP_DELIVER, P10_CAP_CREATE] {
        store
            .p10_freeze_admission(&P10FreezeRequest {
                scope: P10_SCOPE_GLOBAL.into(),
                capability: cap.into(),
                reason: "r1-freeze-test".into(),
                in_flight_drained: true,
                min_reader_schema: 1,
                now_ms: 100_000,
            })
            .await
            .unwrap();
    }

    let sup = Supervisor::new(
        Hub::new(),
        dir.path().to_path_buf(),
        0,
        RuntimeRouter::new(),
    )
    .with_runtime_restrictions(Arc::new(RuntimeRestrictions::default()));
    // Hydrate persisted freezes at startup before any dispatch.
    sup.load_p10_freezes_from_store(&store).await.unwrap();
    assert!(
        !sup.runtime_allowed("codex", "hawk"),
        "persisted launch freeze must block runtime_allowed"
    );
    assert!(
        sup.prepare_session_on_with_id(
            "sess-frozen-create",
            "codex",
            None,
            crate::core::SessionOrigin::Web,
            false,
            crate::supervisor::SessionPlacement {
                machine_id: "hawk",
                workspace: None,
                execution_binding: None,
            },
            crate::supervisor::ProviderGeneration {
                account_id: None,
                version: "1.0.0",
                digest: "",
                auth_generation: None,
                behavior: None,
            },
            None,
        )
        .is_err(),
        "persisted create/launch freeze must block prepare_session_on_with_id"
    );

    // If startup freeze hydration fails, mark_load_failed() fails all gates closed.
    let gate = Arc::new(P10ControllerGateState::new());
    gate.mark_load_failed();
    let failed_sup = Supervisor::new(
        Hub::new(),
        dir.path().to_path_buf(),
        0,
        RuntimeRouter::new(),
    )
    .with_p10_gate(gate);
    assert!(
        !failed_sup.runtime_allowed("codex", "hawk"),
        "failed freeze hydration must fail Supervisor gates closed"
    );
}

#[tokio::test]
async fn concurrency_slots_release_on_completion_across_65_sequential_effects() {
    let dir = tempfile::tempdir().unwrap();
    let url = format!(
        "sqlite://{}",
        dir.path().join("p10b2_conc.sqlite").display()
    );
    let store = Store::connect(&url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    enable_p10_capability(&store, P10_SCOPE_GLOBAL, P10_CAP_CREATE).await;
    enable_p10_capability(&store, P10_SCOPE_GLOBAL, P10_CAP_LAUNCH).await;

    // Run 65 sequential effects on a limit-64 HardKind::Concurrency pool.
    for i in 0..65_i64 {
        let sid = format!("sess-seq-{i}");
        let guard = prepare_session_create(
            &store,
            OWNER_ALICE,
            &sid,
            "codex",
            "hawk",
            true,
            200_000 + i * 10,
        )
        .await
        .unwrap()
        .expect("active mode must prepare reservation");
        guard
            .mark_dispatched_checked(&store, 200_001 + i * 10)
            .await
            .unwrap();
        settle_guard_for_http_status(&store, &guard, &sid, 201, true, 200_002 + i * 10)
            .await
            .unwrap();
    }

    let exp = store
        .p10_pool_exposure(
            OWNER_ALICE,
            "session_create",
            "active",
            P10HardKind::Concurrency,
            64,
        )
        .await
        .unwrap();
    assert_eq!(
        exp.settled, 0,
        "completed concurrency slots must settle at 0"
    );
    assert_eq!(exp.held, 0);
    assert_eq!(
        exp.remaining, 64,
        "all 64 concurrency slots must be available"
    );
}

#[tokio::test]
async fn prepared_reservation_settles_nondispatch_on_pre_dispatch_4xx_and_replays_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let url = format!(
        "sqlite://{}",
        dir.path().join("p10b2_prep.sqlite").display()
    );
    let store = Store::connect(&url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let (pre_p7_id, _p7_id, _digest, _snap) = seed_pre_p7_and_p7_sessions(&store).await;
    enable_p10_capability(&store, P10_SCOPE_GLOBAL, P10_CAP_DELIVER).await;

    let floors = p7_floors(500_000);
    let legacy_max = EffectivePolicy {
        spend_micros: Some(200_000),
        ..EffectivePolicy::default()
    };

    // 1. Prepare a reservation -> stays Prepared; pre-dispatch 4xx cleanly settles NonDispatch.
    let guard_4xx = prepare_session_effect_with_floors(
        &store,
        OWNER_ALICE,
        &pre_p7_id,
        "codex",
        "Hawk",
        "Hawk",
        "g1",
        P10_CAP_DELIVER,
        "op-pre-4xx",
        "op-pre-4xx",
        true,
        7,
        &floors,
        Some(&legacy_max),
        300_000,
    )
    .await
    .unwrap()
    .expect("active mode prepares reservation");
    let row_before = store
        .load_p10_reservation(&guard_4xx.keys[0])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row_before.state, P10ReservationState::Prepared);

    settle_guard_for_http_status(&store, &guard_4xx, "op-pre-4xx", 409, false, 300_010)
        .await
        .unwrap();
    let row_after_4xx = store
        .load_p10_reservation(&guard_4xx.keys[0])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row_after_4xx.state, P10ReservationState::NonDispatch);

    // 2. Queued 202 effect stays Prepared until real dispatch, settles Final(0), and replays cleanly
    //    without returning a false 503 admission_frozen.
    let guard_q = prepare_session_effect_with_floors(
        &store,
        OWNER_ALICE,
        &pre_p7_id,
        "codex",
        "Hawk",
        "Hawk",
        "g1",
        P10_CAP_DELIVER,
        "op-queued-202",
        "op-queued-202",
        true,
        7,
        &floors,
        Some(&legacy_max),
        300_100,
    )
    .await
    .unwrap()
    .expect("active mode prepares queued prompt");
    assert_eq!(
        store
            .load_p10_reservation(&guard_q.keys[0])
            .await
            .unwrap()
            .unwrap()
            .state,
        P10ReservationState::Prepared
    );
    assert_eq!(
        guard_q
            .mark_dispatched_checked(&store, 300_200)
            .await
            .unwrap(),
        P10DispatchTransition::DispatchedNow
    );
    // Replaying dispatch while Dispatched returns AlreadyDispatched (not Frozen).
    assert_eq!(
        guard_q
            .mark_dispatched_checked(&store, 300_205)
            .await
            .unwrap(),
        P10DispatchTransition::AlreadyDispatched
    );
    settle_guard_for_http_status(&store, &guard_q, "op-queued-202", 200, true, 300_300)
        .await
        .unwrap();
    // Replaying dispatch after Final returns AlreadyFinal (not Frozen).
    assert_eq!(
        guard_q
            .mark_dispatched_checked(&store, 300_305)
            .await
            .unwrap(),
        P10DispatchTransition::AlreadyFinal
    );
}

#[tokio::test]
async fn live_generation_and_policy_changes_invalidate_and_wake_egress_bridge_immediately() {
    let dir = tempfile::tempdir().unwrap();
    let ovh_id = MachineIdentity::load_or_create(dir.path()).unwrap();
    let token = crate::machine_transport::RetirementFence::new();
    let machine = format!("ovh-r1-wake-{}", uuid::Uuid::new_v4().simple());
    let mut bridge = EgressBridge::new_with_state(
        &machine,
        "epoch-wake-1",
        token,
        ovh_id.public_key().to_owned(),
        numeric_policy_revision("rev-1"),
        Some("gen-initial".into()),
    );
    // Initial challenge fires immediately on first tick.
    let first_payload = tokio::time::timeout(std::time::Duration::from_secs(2), bridge.challenge())
        .await
        .expect("initial challenge must fire immediately");
    let first_nonce = std::str::from_utf8(&first_payload)
        .unwrap()
        .strip_prefix("matrix.egress_facts.v1:")
        .unwrap()
        .to_owned();
    let reply = signed_egress_reply(
        &ovh_id,
        "epoch-wake-1",
        &first_nonce,
        "40.160.141.233",
        &"c".repeat(64),
        &uuid::Uuid::new_v4().to_string(),
        true,
        true,
        true,
        chrono::Utc::now().timestamp_millis(),
    );
    assert!(bridge.consume(&reply, chrono::Utc::now().timestamp_millis()));
    let tracker = global_egress_tracker();
    assert!(
        tracker
            .observe_fresh(&machine, tracker.monotonic_secs())
            .is_some()
    );

    // Live generation change invalidates immediately AND wakes challenge() without waiting 30s!
    tracker.note_generation_change(&machine, "gen-upgraded-v2");
    assert!(
        tracker
            .observe_fresh(&machine, tracker.monotonic_secs())
            .is_none()
    );
    assert_eq!(
        tracker.last_invalidation(&machine),
        Some(EgressInvalidationReason::GenerationChange)
    );
    let second_payload =
        tokio::time::timeout(std::time::Duration::from_secs(2), bridge.challenge())
            .await
            .expect("generation change must wake EgressBridge::challenge() immediately");
    assert_ne!(second_payload, first_payload);

    // Live policy revision change also invalidates and wakes challenge() immediately!
    tracker.note_policy_change(&machine, numeric_policy_revision("rev-2"));
    assert_eq!(
        tracker.last_invalidation(&machine),
        Some(EgressInvalidationReason::PolicyChange)
    );
    let third_payload = tokio::time::timeout(std::time::Duration::from_secs(2), bridge.challenge())
        .await
        .expect("policy change must wake EgressBridge::challenge() immediately");
    assert_ne!(third_payload, second_payload);
}

#[tokio::test]
async fn multi_key_mark_dispatched_partial_failure_rolls_back_only_newly_dispatched_keys() {
    use crate::store::admission_ledger::{NewP10Reservation, P10ReservationTransition};

    let dir = tempfile::tempdir().unwrap();
    let url = format!(
        "sqlite://{}",
        dir.path().join("r3-multikey.sqlite").display()
    );
    let store = Store::connect(&url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let (pre_p7_id, _p7_id, _digest, _snap) = seed_pre_p7_and_p7_sessions(&store).await;
    enable_p10_capability(&store, P10_SCOPE_GLOBAL, P10_CAP_DELIVER).await;
    enable_p10_capability(&store, P10_SCOPE_GLOBAL, P10_CAP_LAUNCH).await;

    let intent = "a".repeat(64);
    let r1 = store
        .p10_hold_bound(
            &[P10_SCOPE_GLOBAL],
            &[P10_CAP_DELIVER],
            &NewP10Reservation {
                owner_user_id: OWNER_ALICE.into(),
                operation_id: "op-r3-partial".into(),
                effect_id: "eff-r3-partial".into(),
                pool: format!("session:{pre_p7_id}"),
                window_id: "active".into(),
                kind: P10HardKind::Concurrency,
                intent_digest: intent.clone(),
                policy_revision: 1,
                pricing_revision: 1,
                lease_epoch: 1,
                limit_amount: 64,
                bound_amount: Some(1),
                admission_id: None,
                now_ms: 500_000,
            },
        )
        .await
        .unwrap();
    let r2 = store
        .p10_hold_bound(
            &[P10_SCOPE_GLOBAL],
            &[P10_CAP_LAUNCH],
            &NewP10Reservation {
                owner_user_id: OWNER_ALICE.into(),
                operation_id: "op-r3-partial".into(),
                effect_id: "eff-r3-partial".into(),
                pool: format!("session_spend:{pre_p7_id}"),
                window_id: "lifetime".into(),
                kind: P10HardKind::UsdMicros,
                intent_digest: intent,
                policy_revision: 1,
                pricing_revision: 1,
                lease_epoch: 1,
                limit_amount: 100_000,
                bound_amount: Some(1),
                admission_id: None,
                now_ms: 500_000,
            },
        )
        .await
        .unwrap();
    let guard = P10EffectGuard::from_records(None, &[r1, r2]);

    // Freeze ONLY key 2's capability (`launch`) so key 1 transitions Prepared -> Dispatched
    // while key 2 fails MarkDispatched with Frozen.
    store
        .p10_freeze_admission(&P10FreezeRequest {
            scope: P10_SCOPE_GLOBAL.into(),
            capability: P10_CAP_LAUNCH.into(),
            reason: "r3-partial-key2-freeze".into(),
            in_flight_drained: false,
            min_reader_schema: 1,
            now_ms: 500_100,
        })
        .await
        .unwrap();

    let err = guard
        .mark_dispatched_checked(&store, 500_200)
        .await
        .expect_err("key 2 frozen must fail MarkDispatched");
    assert!(matches!(err, P10LiveGateError::Frozen { .. }));

    // Key 1 (newly transitioned in this call) must be rolled back to Final(0), NOT stranded in Dispatched!
    let k1_after = store
        .load_p10_reservation(&guard.keys[0])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(k1_after.state, P10ReservationState::Final);
    assert_eq!(k1_after.charged_amount, Some(0));

    // Caller's `cancel_if_prepared` cleans up key 2 cleanly.
    guard
        .cancel_if_prepared(&store, "cancel-key2", 500_210)
        .await;
    let k2_after = store
        .load_p10_reservation(&guard.keys[1])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(k2_after.state, P10ReservationState::NonDispatch);

    // Zero leaked holds -> freeze drain succeeds cleanly!
    let exp = store
        .p10_pool_exposure(
            OWNER_ALICE,
            &format!("session:{pre_p7_id}"),
            "active",
            P10HardKind::Concurrency,
            64,
        )
        .await
        .unwrap();
    assert_eq!(exp.held, 0);
    assert_eq!(exp.settled, 0);
    store
        .p10_freeze_admission(&P10FreezeRequest {
            scope: P10_SCOPE_GLOBAL.into(),
            capability: P10_CAP_DELIVER.into(),
            reason: "r3-verify-drain".into(),
            in_flight_drained: true,
            min_reader_schema: 1,
            now_ms: 500_300,
        })
        .await
        .expect("no stranded Dispatched keys so drain must succeed");

    // Also verify: if key 1 was ALREADY Dispatched on entry, mark_dispatched_checked
    // returns AlreadyDispatched WITHOUT auto-settling key 1!
    let intent_b = "b".repeat(64);
    let b1 = store
        .p10_hold_bound(
            &[P10_SCOPE_GLOBAL],
            &[P10_CAP_CREATE],
            &NewP10Reservation {
                owner_user_id: OWNER_ALICE.into(),
                operation_id: "op-r3-already-disp".into(),
                effect_id: "eff-r3-already-disp".into(),
                pool: format!("session:{pre_p7_id}"),
                window_id: "active".into(),
                kind: P10HardKind::Concurrency,
                intent_digest: intent_b.clone(),
                policy_revision: 1,
                pricing_revision: 1,
                lease_epoch: 1,
                limit_amount: 64,
                bound_amount: Some(1),
                admission_id: None,
                now_ms: 500_400,
            },
        )
        .await
        .unwrap();
    let b2 = store
        .p10_hold_bound(
            &[P10_SCOPE_GLOBAL],
            &[P10_CAP_CREATE],
            &NewP10Reservation {
                owner_user_id: OWNER_ALICE.into(),
                operation_id: "op-r3-already-disp".into(),
                effect_id: "eff-r3-already-disp".into(),
                pool: format!("session_spend:{pre_p7_id}"),
                window_id: "lifetime".into(),
                kind: P10HardKind::UsdMicros,
                intent_digest: intent_b,
                policy_revision: 1,
                pricing_revision: 1,
                lease_epoch: 1,
                limit_amount: 100_000,
                bound_amount: Some(1),
                admission_id: None,
                now_ms: 500_400,
            },
        )
        .await
        .unwrap();
    let guard_b = P10EffectGuard::from_records(None, &[b1, b2]);
    store
        .p10_transition_reservation(
            &guard_b.keys[0],
            &P10ReservationTransition::MarkDispatched,
            500_410,
        )
        .await
        .unwrap();
    assert_eq!(
        guard_b
            .mark_dispatched_checked(&store, 500_420)
            .await
            .unwrap(),
        P10DispatchTransition::AlreadyDispatched
    );
    // Key 1 remains Dispatched (NEVER auto-settled!).
    assert_eq!(
        store
            .load_p10_reservation(&guard_b.keys[0])
            .await
            .unwrap()
            .unwrap()
            .state,
        P10ReservationState::Dispatched
    );
}
