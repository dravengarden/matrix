use super::p10b_enforcement::{OWNER_ALICE, p7_floors, seed_pre_p7_and_p7_sessions};
use super::*;
use crate::store::Store;
use crate::store::admission_ledger::{
    ClassBDowngradeRefusal, DowngradePathDisable, EnforcementGuardSupport, NewP10AdmissionRecord,
    NewP10Reservation, P10AdmissionCohort, P10AdmissionDecision, P10FreezeRequest, P10HardKind,
    P10ReservationKey, P10ReservationState, P10ReservationTransition, P10UnfreezeRequest,
    TargetReaderCapabilities, compute_legacy_binding_digest,
};
use crate::store::policy_profiles::EffectivePolicy;

async fn open_sqlite_store(dir: &tempfile::TempDir, name: &str) -> Store {
    let url = format!("sqlite://{}", dir.path().join(name).display());
    let store = Store::connect(&url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    store
}

fn compatible_target() -> TargetReaderCapabilities {
    TargetReaderCapabilities {
        reader_schema_version: 1,
        guards: EnforcementGuardSupport {
            guard_a: true,
            guard_b: true,
            machine_local_floor: true,
        },
        supports_p10_admission_ledger: true,
        preserves_additive_tables: true,
        disabled_paths: DowngradePathDisable {
            affected_paths_across_restart: false,
            legacy_entry_points_across_restart: false,
        },
    }
}

/// Finding 1: Admission + reservation execute in ONE DB transaction. Budget failure
/// rolls back the `p10_admission_records` row cleanly, retry after capacity frees up
/// succeeds, identical replay returns existing rows, and conflicting replay fails closed.
#[tokio::test]
async fn r1_atomic_admission_rolls_back_on_budget_failure_and_retries_idempotently() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_sqlite_store(&dir, "r1-atomic.sqlite").await;
    let (pre_p7_id, _, _, _) = seed_pre_p7_and_p7_sessions(&store).await;
    let floors = p7_floors(500_000);
    let legacy_max = EffectivePolicy {
        spend_micros: Some(100_000),
        ..EffectivePolicy::default()
    };

    // First effect consumes 80_000 out of 100_000.
    let first = admit_and_reserve_legacy_session_effect(
        &store,
        &LegacyEffectResumeRequest {
            owner_user_id: OWNER_ALICE,
            admission_id: "adm-atom-1",
            session_id: &pre_p7_id,
            effect_id: "eff-atom-1",
            operation_id: "op-atom-1",
            intent_digest: &"1".repeat(64),
            policy_revision: 1,
            pricing_revision: 1,
            lease_epoch: 1,
            runtime_enrollment: "Hawk",
            execution_enrollment: "Hawk",
            supply_generation: "g1",
            floor_digest: &"a".repeat(64),
            current_floors: &floors,
            recorded_pre_p7_legacy_maximum: Some(&legacy_max),
            budget_limits: &[(
                "pool-atom".into(),
                "w-atom".into(),
                HardKind::UsdMicros,
                100_000,
                Some(80_000),
            )],
            freeze_scopes: &["global"],
            freeze_capabilities: &["launch"],
            now_ms: 10_000,
        },
    )
    .await
    .unwrap();
    assert_eq!(first.reservations.len(), 1);

    // Second effect asks for 40_000 (80_000 + 40_000 > 100_000) -> budget failure MUST roll back
    // `adm-atom-2` completely so zero stranded `p10_admission_records` row exists!
    let retry_req = LegacyEffectResumeRequest {
        owner_user_id: OWNER_ALICE,
        admission_id: "adm-atom-2",
        session_id: &pre_p7_id,
        effect_id: "eff-atom-2",
        operation_id: "op-atom-2",
        intent_digest: &"2".repeat(64),
        policy_revision: 1,
        pricing_revision: 1,
        lease_epoch: 1,
        runtime_enrollment: "Hawk",
        execution_enrollment: "Hawk",
        supply_generation: "g1",
        floor_digest: &"a".repeat(64),
        current_floors: &floors,
        recorded_pre_p7_legacy_maximum: Some(&legacy_max),
        budget_limits: &[(
            "pool-atom".into(),
            "w-atom".into(),
            HardKind::UsdMicros,
            100_000,
            Some(40_000),
        )],
        freeze_scopes: &["global"],
        freeze_capabilities: &["launch"],
        now_ms: 10_100,
    };
    assert!(
        admit_and_reserve_legacy_session_effect(&store, &retry_req)
            .await
            .is_err()
    );
    assert!(
        store
            .load_p10_admission(OWNER_ALICE, "adm-atom-2")
            .await
            .unwrap()
            .is_none(),
        "failed budget reservation must not strand an admitted row"
    );

    // Free capacity by cancelling op-atom-1 as non_dispatch -> retry with exact same IDs succeeds!
    let k1 = P10ReservationKey {
        owner_user_id: OWNER_ALICE.into(),
        operation_id: "op-atom-1".into(),
        effect_id: "eff-atom-1".into(),
        pool: "pool-atom".into(),
        window_id: "w-atom".into(),
        kind: P10HardKind::UsdMicros,
    };
    store
        .p10_transition_reservation(
            &k1,
            &P10ReservationTransition::MarkNonDispatch {
                receipt_ref: "rcpt-free-1".into(),
            },
            10_150,
        )
        .await
        .unwrap();

    let second = admit_and_reserve_legacy_session_effect(&store, &retry_req)
        .await
        .unwrap();
    assert_eq!(second.admission.admission_id, "adm-atom-2");
    assert_eq!(second.reservations.len(), 1);
    assert_eq!(second.reservations[0].bound_amount, 40_000);

    // Identical idempotent replay returns the exact same rows without double-reserving.
    let replayed = admit_and_reserve_legacy_session_effect(&store, &retry_req)
        .await
        .unwrap();
    assert_eq!(replayed, second);
    let exp = store
        .p10_pool_exposure(
            OWNER_ALICE,
            "pool-atom",
            "w-atom",
            P10HardKind::UsdMicros,
            100_000,
        )
        .await
        .unwrap();
    assert_eq!(exp.held, 40_000);

    // Conflicting replay (changed bound_amount) fails closed.
    let conflicting_req = LegacyEffectResumeRequest {
        budget_limits: &[(
            "pool-atom".into(),
            "w-atom".into(),
            HardKind::UsdMicros,
            100_000,
            Some(50_000),
        )],
        ..retry_req
    };
    assert!(
        admit_and_reserve_legacy_session_effect(&store, &conflicting_req)
            .await
            .is_err()
    );

    store.close_for_test().await;
}

/// Finding 2: Derived legacy maximum clamps caller-supplied limits and refuses
/// missing/empty budget dimensions when `spend_micros` or `concurrency` is capped.
#[tokio::test]
async fn r1_derived_maximum_clamps_caller_limits_and_refuses_missing_capped_dimensions() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_sqlite_store(&dir, "r1-caps.sqlite").await;
    let (pre_p7_id, _, _, _) = seed_pre_p7_and_p7_sessions(&store).await;
    let floors = p7_floors(500_000);
    let capped_max = EffectivePolicy {
        spend_micros: Some(50_000),
        concurrency: Some(2),
        ..EffectivePolicy::default()
    };

    // (a) Caller passes much higher limits (1_000_000 / 99) and bound 60_000 > derived 50_000 -> refused!
    assert!(
        admit_and_reserve_legacy_session_effect(
            &store,
            &LegacyEffectResumeRequest {
                owner_user_id: OWNER_ALICE,
                admission_id: "adm-cap-over-spend",
                session_id: &pre_p7_id,
                effect_id: "eff-cap-1",
                operation_id: "op-cap-1",
                intent_digest: &"1".repeat(64),
                policy_revision: 1,
                pricing_revision: 1,
                lease_epoch: 1,
                runtime_enrollment: "Hawk",
                execution_enrollment: "Hawk",
                supply_generation: "g1",
                floor_digest: &"a".repeat(64),
                current_floors: &floors,
                recorded_pre_p7_legacy_maximum: Some(&capped_max),
                budget_limits: &[
                    (
                        "pool-cap".into(),
                        "w-1".into(),
                        HardKind::UsdMicros,
                        1_000_000,
                        Some(60_000),
                    ),
                    (
                        "pool-cap".into(),
                        "w-1".into(),
                        HardKind::Concurrency,
                        99,
                        Some(1),
                    ),
                ],
                freeze_scopes: &["global"],
                freeze_capabilities: &["launch"],
                now_ms: 20_000,
            },
        )
        .await
        .is_err()
    );

    // (b) Empty budget_limits slice MUST be refused when derived_maximum has spend or concurrency cap.
    for capped in [
        EffectivePolicy {
            spend_micros: Some(50_000),
            ..EffectivePolicy::default()
        },
        EffectivePolicy {
            concurrency: Some(2),
            ..EffectivePolicy::default()
        },
    ] {
        assert!(
            admit_and_reserve_legacy_session_effect(
                &store,
                &LegacyEffectResumeRequest {
                    owner_user_id: OWNER_ALICE,
                    admission_id: "adm-cap-empty",
                    session_id: &pre_p7_id,
                    effect_id: "eff-cap-empty",
                    operation_id: "op-cap-empty",
                    intent_digest: &"2".repeat(64),
                    policy_revision: 1,
                    pricing_revision: 1,
                    lease_epoch: 1,
                    runtime_enrollment: "Hawk",
                    execution_enrollment: "Hawk",
                    supply_generation: "g1",
                    floor_digest: &"a".repeat(64),
                    current_floors: &floors,
                    recorded_pre_p7_legacy_maximum: Some(&capped),
                    budget_limits: &[],
                    freeze_scopes: &["global"],
                    freeze_capabilities: &["launch"],
                    now_ms: 20_100,
                },
            )
            .await
            .is_err()
        );
    }

    // Missing concurrency demand when concurrency is capped is also refused.
    assert!(
        admit_and_reserve_legacy_session_effect(
            &store,
            &LegacyEffectResumeRequest {
                owner_user_id: OWNER_ALICE,
                admission_id: "adm-cap-no-conc",
                session_id: &pre_p7_id,
                effect_id: "eff-cap-no-conc",
                operation_id: "op-cap-no-conc",
                intent_digest: &"3".repeat(64),
                policy_revision: 1,
                pricing_revision: 1,
                lease_epoch: 1,
                runtime_enrollment: "Hawk",
                execution_enrollment: "Hawk",
                supply_generation: "g1",
                floor_digest: &"a".repeat(64),
                current_floors: &floors,
                recorded_pre_p7_legacy_maximum: Some(&capped_max),
                budget_limits: &[(
                    "pool-cap".into(),
                    "w-1".into(),
                    HardKind::UsdMicros,
                    1_000_000,
                    Some(20_000),
                )],
                freeze_scopes: &["global"],
                freeze_capabilities: &["launch"],
                now_ms: 20_200,
            },
        )
        .await
        .is_err()
    );

    // Valid demand within derived_maximum succeeds AND persists clamped limits (50_000 & 2).
    let ok = admit_and_reserve_legacy_session_effect(
        &store,
        &LegacyEffectResumeRequest {
            owner_user_id: OWNER_ALICE,
            admission_id: "adm-cap-ok",
            session_id: &pre_p7_id,
            effect_id: "eff-cap-ok",
            operation_id: "op-cap-ok",
            intent_digest: &"4".repeat(64),
            policy_revision: 1,
            pricing_revision: 1,
            lease_epoch: 1,
            runtime_enrollment: "Hawk",
            execution_enrollment: "Hawk",
            supply_generation: "g1",
            floor_digest: &"a".repeat(64),
            current_floors: &floors,
            recorded_pre_p7_legacy_maximum: Some(&capped_max),
            budget_limits: &[
                (
                    "pool-cap".into(),
                    "w-1".into(),
                    HardKind::UsdMicros,
                    1_000_000,
                    Some(30_000),
                ),
                (
                    "pool-cap".into(),
                    "w-1".into(),
                    HardKind::Concurrency,
                    99,
                    Some(2),
                ),
            ],
            freeze_scopes: &["global"],
            freeze_capabilities: &["launch"],
            now_ms: 20_300,
        },
    )
    .await
    .unwrap();
    let spend_row = ok
        .reservations
        .iter()
        .find(|r| r.kind == P10HardKind::UsdMicros)
        .unwrap();
    let conc_row = ok
        .reservations
        .iter()
        .find(|r| r.kind == P10HardKind::Concurrency)
        .unwrap();
    assert_eq!(spend_row.limit_amount, 50_000);
    assert_eq!(conc_row.limit_amount, 2);

    // Multi-kind replay matches cleanly regardless of SQL vs enum ordering!
    let replayed = admit_and_reserve_legacy_session_effect(
        &store,
        &LegacyEffectResumeRequest {
            owner_user_id: OWNER_ALICE,
            admission_id: "adm-cap-ok",
            session_id: &pre_p7_id,
            effect_id: "eff-cap-ok",
            operation_id: "op-cap-ok",
            intent_digest: &"4".repeat(64),
            policy_revision: 1,
            pricing_revision: 1,
            lease_epoch: 1,
            runtime_enrollment: "Hawk",
            execution_enrollment: "Hawk",
            supply_generation: "g1",
            floor_digest: &"a".repeat(64),
            current_floors: &floors,
            recorded_pre_p7_legacy_maximum: Some(&capped_max),
            budget_limits: &[
                (
                    "pool-cap".into(),
                    "w-1".into(),
                    HardKind::UsdMicros,
                    1_000_000,
                    Some(30_000),
                ),
                (
                    "pool-cap".into(),
                    "w-1".into(),
                    HardKind::Concurrency,
                    99,
                    Some(2),
                ),
            ],
            freeze_scopes: &["global"],
            freeze_capabilities: &["launch"],
            now_ms: 20_300,
        },
    )
    .await
    .unwrap();
    assert_eq!(replayed.admission, ok.admission);
    assert_eq!(replayed.reservations.len(), 2);

    store.close_for_test().await;
}

/// Finding 3 & Finding 4: `MarkDispatched` allowed ONLY from `Prepared` (refuses
/// duplicate `Dispatched` and `Unknown`), `p10_hold_bound` requires non-empty freeze
/// keys and blocks when frozen, and freezing blocks `MarkDispatched` on `Prepared`.
#[tokio::test]
async fn r1_mark_dispatched_single_use_and_freeze_fences_dispatch_and_hold_bound() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_sqlite_store(&dir, "r1-dispatch-freeze.sqlite").await;

    let make_res = |op: &str, eff: &str| NewP10Reservation {
        owner_user_id: OWNER_ALICE.into(),
        operation_id: op.into(),
        effect_id: eff.into(),
        pool: "pool-d".into(),
        window_id: "w-d".into(),
        kind: P10HardKind::UsdMicros,
        intent_digest: "a".repeat(64),
        policy_revision: 1,
        pricing_revision: 1,
        lease_epoch: 1,
        limit_amount: 500_000,
        bound_amount: Some(10_000),
        admission_id: None,
        now_ms: 30_000,
    };

    // Finding 4: empty freeze scopes or capabilities MUST be refused by p10_hold_bound.
    assert!(
        store
            .p10_hold_bound(&[], &["launch"], &make_res("op-empty-1", "eff-empty-1"))
            .await
            .is_err()
    );
    assert!(
        store
            .p10_hold_bound(&["global"], &[], &make_res("op-empty-2", "eff-empty-2"))
            .await
            .is_err()
    );

    // Reserve op-d1 (will test double MarkDispatched) and op-d2 (will test Unknown -> MarkDispatched).
    store
        .p10_hold_bound(&["global"], &["launch"], &make_res("op-d1", "eff-d1"))
        .await
        .unwrap();
    store
        .p10_hold_bound(&["global"], &["launch"], &make_res("op-d2", "eff-d2"))
        .await
        .unwrap();
    store
        .p10_hold_bound(&["global"], &["launch"], &make_res("op-d3", "eff-d3"))
        .await
        .unwrap();

    let key = |op: &str, eff: &str| P10ReservationKey {
        owner_user_id: OWNER_ALICE.into(),
        operation_id: op.into(),
        effect_id: eff.into(),
        pool: "pool-d".into(),
        window_id: "w-d".into(),
        kind: P10HardKind::UsdMicros,
    };

    // Finding 3a: First MarkDispatched from Prepared succeeds; second MarkDispatched MUST fail!
    let k1 = key("op-d1", "eff-d1");
    let d1 = store
        .p10_transition_reservation(&k1, &P10ReservationTransition::MarkDispatched, 30_100)
        .await
        .unwrap();
    assert_eq!(d1.state, P10ReservationState::Dispatched);
    assert!(
        store
            .p10_transition_reservation(&k1, &P10ReservationTransition::MarkDispatched, 30_101)
            .await
            .is_err(),
        "duplicate MarkDispatched must be refused"
    );

    // Finding 3b: Prepared -> Unknown -> MarkDispatched MUST fail; Unknown only transitions via
    // receipt-backed Final or proven NonDispatch.
    let k2 = key("op-d2", "eff-d2");
    store
        .p10_transition_reservation(&k2, &P10ReservationTransition::MarkUnknown, 30_110)
        .await
        .unwrap();
    assert!(
        store
            .p10_transition_reservation(&k2, &P10ReservationTransition::MarkDispatched, 30_111)
            .await
            .is_err(),
        "Unknown -> MarkDispatched must be refused"
    );
    // Dispatched -> Unknown -> MarkDispatched MUST also fail.
    store
        .p10_transition_reservation(&k1, &P10ReservationTransition::MarkUnknown, 30_115)
        .await
        .unwrap();
    assert!(
        store
            .p10_transition_reservation(&k1, &P10ReservationTransition::MarkDispatched, 30_116)
            .await
            .is_err(),
        "Dispatched -> Unknown -> MarkDispatched must be refused"
    );
    // Reconcile k2 via proven NonDispatch (never dispatched) and k1 via receipt-backed SettleFinal.
    assert_eq!(
        store
            .p10_transition_reservation(
                &k2,
                &P10ReservationTransition::MarkNonDispatch {
                    receipt_ref: "rcpt-d2-nd".into(),
                },
                30_120,
            )
            .await
            .unwrap()
            .state,
        P10ReservationState::NonDispatch
    );
    assert_eq!(
        store
            .p10_transition_reservation(
                &k1,
                &P10ReservationTransition::SettleFinal {
                    receipt_ref: "rcpt-d1-final".into(),
                    charged_amount: 4_000,
                },
                30_125,
            )
            .await
            .unwrap()
            .state,
        P10ReservationState::Final
    );

    // Finding 4: Freeze ("global", "launch") -> blocks BOTH p10_hold_bound AND MarkDispatched on
    // already-Prepared op-d3!
    store
        .p10_freeze_admission(&P10FreezeRequest {
            scope: "global".into(),
            capability: "launch".into(),
            reason: "fence-dispatch".into(),
            in_flight_drained: false,
            min_reader_schema: 1,
            now_ms: 30_200,
        })
        .await
        .unwrap();
    assert!(
        store
            .p10_hold_bound(&["global"], &["launch"], &make_res("op-d4", "eff-d4"))
            .await
            .is_err(),
        "frozen scope must block p10_hold_bound"
    );
    let k3 = key("op-d3", "eff-d3");
    assert!(
        store
            .p10_transition_reservation(&k3, &P10ReservationTransition::MarkDispatched, 30_210)
            .await
            .is_err(),
        "frozen scope must block MarkDispatched on already-Prepared reservation"
    );

    store.close_for_test().await;
}

/// Finding 5: `p10_mark_freeze_drained` and `check_class_b_rollback` refuse while
/// ANY `prepared` or `dispatched` row remains, or while ANY freeze row is `open` /
/// `enforcement_enabled = TRUE` / missing an affected capability.
#[tokio::test]
async fn r1_class_b_downgrade_refuses_undrained_holds_and_open_or_missing_freezes() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_sqlite_store(&dir, "r1-downgrade.sqlite").await;

    let make_res = |op: &str, eff: &str| NewP10Reservation {
        owner_user_id: OWNER_ALICE.into(),
        operation_id: op.into(),
        effect_id: eff.into(),
        pool: "pool-dg".into(),
        window_id: "w-dg".into(),
        kind: P10HardKind::UsdMicros,
        intent_digest: "c".repeat(64),
        policy_revision: 1,
        pricing_revision: 1,
        lease_epoch: 1,
        limit_amount: 500_000,
        bound_amount: Some(15_000),
        admission_id: None,
        now_ms: 40_000,
    };

    store
        .p10_hold_bound(&["global"], &["launch"], &make_res("op-prep", "eff-prep"))
        .await
        .unwrap();
    store
        .p10_hold_bound(&["global"], &["deliver"], &make_res("op-disp", "eff-disp"))
        .await
        .unwrap();
    let k_prep = P10ReservationKey {
        owner_user_id: OWNER_ALICE.into(),
        operation_id: "op-prep".into(),
        effect_id: "eff-prep".into(),
        pool: "pool-dg".into(),
        window_id: "w-dg".into(),
        kind: P10HardKind::UsdMicros,
    };
    let k_disp = P10ReservationKey {
        owner_user_id: OWNER_ALICE.into(),
        operation_id: "op-disp".into(),
        effect_id: "eff-disp".into(),
        pool: "pool-dg".into(),
        window_id: "w-dg".into(),
        kind: P10HardKind::UsdMicros,
    };
    store
        .p10_transition_reservation(&k_disp, &P10ReservationTransition::MarkDispatched, 40_010)
        .await
        .unwrap();

    // Freeze ONLY ("global", "launch"): missing ("global", "deliver") AND undrained holds remain!
    assert!(
        store
            .p10_freeze_admission(&P10FreezeRequest {
                scope: "global".into(),
                capability: "launch".into(),
                reason: "rollback".into(),
                in_flight_drained: true,
                min_reader_schema: 1,
                now_ms: 40_100,
            })
            .await
            .is_err()
    );
    store
        .p10_freeze_admission(&P10FreezeRequest {
            scope: "global".into(),
            capability: "launch".into(),
            reason: "rollback".into(),
            in_flight_drained: false,
            min_reader_schema: 1,
            now_ms: 40_100,
        })
        .await
        .unwrap();
    assert!(
        store
            .p10_mark_freeze_drained("global", "launch", 40_110)
            .await
            .is_err()
    );
    let partial = check_class_b_rollback(&store, &compatible_target())
        .await
        .unwrap();
    assert!(!partial.allowed);
    assert!(
        partial
            .refusals
            .contains(&ClassBDowngradeRefusal::FreezeNotPersisted)
    );
    assert!(
        partial
            .refusals
            .contains(&ClassBDowngradeRefusal::InFlightNotDrained)
    );

    // Freeze ("global", "deliver") too, then drain op-prep -> op-disp is STILL dispatched, so
    // p10_mark_freeze_drained and downgrade MUST still refuse!
    store
        .p10_freeze_admission(&P10FreezeRequest {
            scope: "global".into(),
            capability: "deliver".into(),
            reason: "rollback".into(),
            in_flight_drained: false,
            min_reader_schema: 1,
            now_ms: 40_120,
        })
        .await
        .unwrap();
    store
        .p10_transition_reservation(
            &k_prep,
            &P10ReservationTransition::MarkNonDispatch {
                receipt_ref: "rcpt-prep-nd".into(),
            },
            40_130,
        )
        .await
        .unwrap();
    assert!(
        store
            .p10_mark_freeze_drained("global", "launch", 40_140)
            .await
            .is_err()
    );

    // Move op-disp to reconciled Unknown hold -> 0 prepared/dispatched remain!
    store
        .p10_transition_reservation(&k_disp, &P10ReservationTransition::MarkUnknown, 40_150)
        .await
        .unwrap();
    store
        .p10_mark_freeze_drained("global", "launch", 40_160)
        .await
        .unwrap();
    store
        .p10_mark_freeze_drained("global", "deliver", 40_170)
        .await
        .unwrap();

    // Add a third capability that is OPEN with enforcement_enabled = TRUE -> downgrade MUST refuse!
    store
        .p10_freeze_admission(&P10FreezeRequest {
            scope: "global".into(),
            capability: "browse".into(),
            reason: "temp".into(),
            in_flight_drained: true,
            min_reader_schema: 1,
            now_ms: 40_180,
        })
        .await
        .unwrap();
    store
        .p10_unfreeze_admission(&P10UnfreezeRequest {
            scope: "global".into(),
            capability: "browse".into(),
            expected_freeze_epoch: 1,
            evidence_digest: "d".repeat(64),
            evidence_observed_at_ms: 40_190,
            explicit_unfreeze: true,
            enable_enforcement: true,
            now_ms: 40_200,
        })
        .await
        .unwrap();
    let open_row_refused = check_class_b_rollback(&store, &compatible_target())
        .await
        .unwrap();
    assert!(!open_row_refused.allowed);
    assert!(
        open_row_refused
            .refusals
            .contains(&ClassBDowngradeRefusal::FreezeNotPersisted)
    );

    // Re-freeze ("global", "browse") with in_flight_drained=true -> enforcement_enabled resets to
    // false and downgrade is NOW allowed while preserving the reconciled unknown hold!
    let refrozen = store
        .p10_freeze_admission(&P10FreezeRequest {
            scope: "global".into(),
            capability: "browse".into(),
            reason: "rollback-all".into(),
            in_flight_drained: true,
            min_reader_schema: 1,
            now_ms: 40_250,
        })
        .await
        .unwrap();
    assert!(!refrozen.enforcement_enabled);

    let ok = check_class_b_rollback(&store, &compatible_target())
        .await
        .unwrap();
    assert!(ok.allowed);
    assert!(ok.refusals.is_empty());
    assert_eq!(ok.preserved_uncertain_holds, 1);

    store.close_for_test().await;
}

/// Finding 7: Legacy resume verifies `runtime_enrollment`, `execution_enrollment`,
/// and `supply_generation` against the verified session's `machine_id`, decoded
/// `BindingV1`, and `provider_generation_digest` on both pre-P7 and P7-required cohorts.
#[tokio::test]
async fn r1_legacy_resume_refuses_enrollment_and_supply_generation_mismatches() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_sqlite_store(&dir, "r1-enroll.sqlite").await;
    let (pre_p7_id, p7_id, _, _) = seed_pre_p7_and_p7_sessions(&store).await;
    let floors = p7_floors(500_000);
    let legacy_max = EffectivePolicy {
        spend_micros: Some(250_000),
        ..EffectivePolicy::default()
    };

    // Pre-P7 (machine_id = "Hawk", execution_binding = None => execution = "Hawk", supply = "g1"):
    for (idx, (rt, ex, sg)) in [
        ("Ovh", "Hawk", "g1"),  // wrong runtime_enrollment
        ("Hawk", "Ovh", "g1"),  // wrong execution_enrollment
        ("Hawk", "Hawk", "g2"), // wrong supply_generation
    ]
    .into_iter()
    .enumerate()
    {
        let adm_id = format!("adm-pre-bad-{idx}");
        assert!(
            admit_and_reserve_legacy_session_effect(
                &store,
                &LegacyEffectResumeRequest {
                    owner_user_id: OWNER_ALICE,
                    admission_id: &adm_id,
                    session_id: &pre_p7_id,
                    effect_id: &format!("eff-pre-bad-{idx}"),
                    operation_id: &format!("op-pre-bad-{idx}"),
                    intent_digest: &"1".repeat(64),
                    policy_revision: 1,
                    pricing_revision: 1,
                    lease_epoch: 1,
                    runtime_enrollment: rt,
                    execution_enrollment: ex,
                    supply_generation: sg,
                    floor_digest: &"a".repeat(64),
                    current_floors: &floors,
                    recorded_pre_p7_legacy_maximum: Some(&legacy_max),
                    budget_limits: &[(
                        "pool-e".into(),
                        "w-e".into(),
                        HardKind::UsdMicros,
                        250_000,
                        Some(10_000),
                    )],
                    freeze_scopes: &["global"],
                    freeze_capabilities: &["launch"],
                    now_ms: 50_000 + i64::try_from(idx).unwrap(),
                },
            )
            .await
            .is_err(),
            "pre-P7 mismatch ({rt}, {ex}, {sg}) must be refused"
        );
        assert!(
            store
                .load_p10_admission(OWNER_ALICE, &adm_id)
                .await
                .unwrap()
                .is_none()
        );
    }

    // P7-required (machine_id = "Ovh", BindingV1 runtime="Ovh" / env="Hawk", supply="g1"):
    for (idx, (rt, ex, sg)) in [
        ("Hawk", "Hawk", "g1"), // wrong runtime_enrollment
        ("Ovh", "Ovh", "g1"),   // wrong execution_enrollment (disagrees with BindingV1 env="Hawk")
        ("Ovh", "Hawk", "g2"),  // wrong supply_generation
    ]
    .into_iter()
    .enumerate()
    {
        let adm_id = format!("adm-p7-bad-{idx}");
        assert!(
            admit_and_reserve_legacy_session_effect(
                &store,
                &LegacyEffectResumeRequest {
                    owner_user_id: OWNER_ALICE,
                    admission_id: &adm_id,
                    session_id: &p7_id,
                    effect_id: &format!("eff-p7-bad-{idx}"),
                    operation_id: &format!("op-p7-bad-{idx}"),
                    intent_digest: &"2".repeat(64),
                    policy_revision: 1,
                    pricing_revision: 1,
                    lease_epoch: 1,
                    runtime_enrollment: rt,
                    execution_enrollment: ex,
                    supply_generation: sg,
                    floor_digest: &"b".repeat(64),
                    current_floors: &floors,
                    recorded_pre_p7_legacy_maximum: None,
                    budget_limits: &[(
                        "pool-e".into(),
                        "w-e".into(),
                        HardKind::UsdMicros,
                        500_000,
                        Some(10_000),
                    )],
                    freeze_scopes: &["global"],
                    freeze_capabilities: &["launch"],
                    now_ms: 50_100 + i64::try_from(idx).unwrap(),
                },
            )
            .await
            .is_err(),
            "P7 mismatch ({rt}, {ex}, {sg}) must be refused"
        );
        assert!(
            store
                .load_p10_admission(OWNER_ALICE, &adm_id)
                .await
                .unwrap()
                .is_none()
        );
    }

    store.close_for_test().await;
}

/// Finding 8: Direct SQL insert of `('p7_schema_v1', NULL)` is rejected by the
/// database CHECK constraint on SQLite (PostgreSQL covered in `p10b_enforcement`).
#[tokio::test]
async fn r1_sql_check_rejects_null_required_policy_schema_for_p7_cohort() {
    let dir = tempfile::tempdir().unwrap();
    let store = open_sqlite_store(&dir, "r1-check.sqlite").await;
    let sql = format!(
        "INSERT INTO p10_admission_records VALUES ('{OWNER_ALICE}','adm-null-p7','sess-1',1,'eff-1','op-1','{}',1,1,'[[\"global\",\"launch\"]]','{}','p7_schema_v1',NULL,'{}','{{}}','Ovh','Hawk','g1','{}',1,'admitted',NULL,60000)",
        "4".repeat(64),
        "1".repeat(64),
        "2".repeat(64),
        "3".repeat(64),
    );
    assert!(
        store.execute_for_test(&sql).await.is_err(),
        "DB CHECK constraint must reject cohort='p7_schema_v1' with required_policy_schema IS NULL"
    );
    store.close_for_test().await;
}

/// R2 Finding:
/// (a) Uncapped empty-budget admission attempt is refused rather than creating an
///     untracked reservation-less admitted row (and standalone `p10_append_admission`
///     refuses `Admitted` while still allowing `Denied` audit rows with all 4 fields).
/// (b) Replaying an admission with changed `intent_digest`, `policy_revision`,
///     `pricing_revision`, or `freeze_keys_json` (`freeze_scopes`/`freeze_capabilities`)
///     is refused.
/// (c) `evaluate_class_b_downgrade` includes `p10_admission_records.freeze_keys_json`
///     and refuses downgrade if any admitted freeze pair is unfrozen.
#[tokio::test]
async fn r2_uncapped_empty_budget_refused_replay_checks_all_fields_and_downgrade_checks_admitted_freezes()
 {
    let dir = tempfile::tempdir().unwrap();
    let store = open_sqlite_store(&dir, "r2-admission-invariants.sqlite").await;
    let (pre_p7_id, _, _, _) = seed_pre_p7_and_p7_sessions(&store).await;
    let uncapped_floors = p7_floors(500_000)
        .into_iter()
        .map(|mut f| {
            f.policy.spend_micros = None;
            f.policy.concurrency = None;
            f
        })
        .collect::<Vec<_>>();
    let uncapped_max = EffectivePolicy::default();

    // (a1) Uncapped legacy session with empty budget_limits MUST be refused.
    assert!(
        admit_and_reserve_legacy_session_effect(
            &store,
            &LegacyEffectResumeRequest {
                owner_user_id: OWNER_ALICE,
                admission_id: "adm-r2-empty",
                session_id: &pre_p7_id,
                effect_id: "eff-r2-empty",
                operation_id: "op-r2-empty",
                intent_digest: &"1".repeat(64),
                policy_revision: 1,
                pricing_revision: 1,
                lease_epoch: 1,
                runtime_enrollment: "Hawk",
                execution_enrollment: "Hawk",
                supply_generation: "g1",
                floor_digest: &"a".repeat(64),
                current_floors: &uncapped_floors,
                recorded_pre_p7_legacy_maximum: Some(&uncapped_max),
                budget_limits: &[],
                freeze_scopes: &["global"],
                freeze_capabilities: &["launch"],
                now_ms: 70_000,
            },
        )
        .await
        .is_err(),
        "uncapped empty-budget admission must be refused"
    );
    assert!(
        store
            .load_p10_admission(OWNER_ALICE, "adm-r2-empty")
            .await
            .unwrap()
            .is_none()
    );

    // (a2) Standalone p10_append_admission refuses Admitted (cannot create orphan admitted row),
    //      while recording a Denied audit row persists all 4 fields cleanly.
    let shadow = store
        .read_shadow_session(OWNER_ALICE, &pre_p7_id)
        .await
        .unwrap()
        .unwrap();
    let legacy_digest = compute_legacy_binding_digest(&shadow).unwrap();
    let orphan_admitted = NewP10AdmissionRecord {
        owner_user_id: OWNER_ALICE.into(),
        admission_id: "adm-r2-orphan".into(),
        session_id: pre_p7_id.clone(),
        incarnation: shadow.incarnation,
        effect_id: "eff-r2-orphan".into(),
        operation_id: "op-r2-orphan".into(),
        intent_digest: "2".repeat(64),
        policy_revision: 3,
        pricing_revision: 4,
        legacy_binding_digest: legacy_digest.clone(),
        cohort: P10AdmissionCohort::PreP7,
        required_policy_schema: None,
        policy_digest: None,
        derived_maximum_json: "{}".into(),
        runtime_enrollment: "Hawk".into(),
        execution_enrollment: "Hawk".into(),
        supply_generation: "g1".into(),
        floor_digest: "a".repeat(64),
        lease_epoch: 1,
        decision: P10AdmissionDecision::Admitted,
        refusal_code: None,
        verify_legacy_session: true,
        freeze_scopes: vec!["global".into()],
        freeze_capabilities: vec!["launch".into()],
        now_ms: 70_050,
    };
    assert!(store.p10_append_admission(&orphan_admitted).await.is_err());

    let mut denied_audit = orphan_admitted;
    denied_audit.admission_id = "adm-r2-denied".into();
    denied_audit.effect_id = "eff-r2-denied".into();
    denied_audit.decision = P10AdmissionDecision::Denied;
    denied_audit.refusal_code = Some("budget".into());
    let denied_row = store.p10_append_admission(&denied_audit).await.unwrap();
    assert_eq!(denied_row.intent_digest, "2".repeat(64));
    assert_eq!(denied_row.policy_revision, 3);
    assert_eq!(denied_row.pricing_revision, 4);
    assert_eq!(
        denied_row.freeze_keys,
        vec![("global".to_owned(), "launch".to_owned())]
    );

    // (b) Admit with valid reservation, then verify changed intent_digest, policy_revision,
    //     pricing_revision, or freeze_scopes/freeze_capabilities are ALL refused on replay.
    let base_req = LegacyEffectResumeRequest {
        owner_user_id: OWNER_ALICE,
        admission_id: "adm-r2-ok",
        session_id: &pre_p7_id,
        effect_id: "eff-r2-ok",
        operation_id: "op-r2-ok",
        intent_digest: &"3".repeat(64),
        policy_revision: 5,
        pricing_revision: 7,
        lease_epoch: 1,
        runtime_enrollment: "Hawk",
        execution_enrollment: "Hawk",
        supply_generation: "g1",
        floor_digest: &"a".repeat(64),
        current_floors: &uncapped_floors,
        recorded_pre_p7_legacy_maximum: Some(&uncapped_max),
        budget_limits: &[(
            "pool-r2".into(),
            "w-r2".into(),
            HardKind::Concurrency,
            4,
            Some(1),
        )],
        freeze_scopes: &["global"],
        freeze_capabilities: &["launch"],
        now_ms: 70_100,
    };
    let admitted = admit_and_reserve_legacy_session_effect(&store, &base_req)
        .await
        .unwrap();
    assert_eq!(admitted.admission.intent_digest, "3".repeat(64));
    assert_eq!(admitted.admission.policy_revision, 5);
    assert_eq!(admitted.admission.pricing_revision, 7);
    assert_eq!(
        admitted.admission.freeze_keys,
        vec![("global".to_owned(), "launch".to_owned())]
    );
    // Identical replay succeeds.
    assert_eq!(
        admit_and_reserve_legacy_session_effect(&store, &base_req)
            .await
            .unwrap(),
        admitted
    );
    // Changed intent_digest, policy_revision, pricing_revision, freeze_scopes, or freeze_capabilities fail closed.
    let bad_intent = "4".repeat(64);
    for bad_req in [
        LegacyEffectResumeRequest {
            intent_digest: &bad_intent,
            ..base_req
        },
        LegacyEffectResumeRequest {
            policy_revision: 6,
            ..base_req
        },
        LegacyEffectResumeRequest {
            pricing_revision: 8,
            ..base_req
        },
        LegacyEffectResumeRequest {
            freeze_scopes: &["tenant-x"],
            ..base_req
        },
        LegacyEffectResumeRequest {
            freeze_capabilities: &["deliver"],
            ..base_req
        },
    ] {
        assert!(
            admit_and_reserve_legacy_session_effect(&store, &bad_req)
                .await
                .is_err(),
            "changed replay fields must be refused"
        );
    }

    // (c) Drain the reservation, freeze ("global","launch"), and insert an admitted record
    //     whose freeze_keys_json includes an unfrozen pair ("global","deliver"):
    //     evaluate_class_b_downgrade MUST refuse with FreezeNotPersisted until ("global","deliver")
    //     is also frozen!
    let k_ok = P10ReservationKey {
        owner_user_id: OWNER_ALICE.into(),
        operation_id: "op-r2-ok".into(),
        effect_id: "eff-r2-ok".into(),
        pool: "pool-r2".into(),
        window_id: "w-r2".into(),
        kind: P10HardKind::Concurrency,
    };
    store
        .p10_transition_reservation(
            &k_ok,
            &P10ReservationTransition::MarkNonDispatch {
                receipt_ref: "rcpt-r2-nd".into(),
            },
            70_150,
        )
        .await
        .unwrap();
    store
        .p10_freeze_admission(&P10FreezeRequest {
            scope: "global".into(),
            capability: "launch".into(),
            reason: "r2-downgrade".into(),
            in_flight_drained: true,
            min_reader_schema: 1,
            now_ms: 70_200,
        })
        .await
        .unwrap();
    let extra_adm_sql = format!(
        "INSERT INTO p10_admission_records VALUES ('{OWNER_ALICE}','adm-r2-extra','{pre_p7_id}',{},'eff-r2-extra','op-r2-extra','{}',1,1,'[[\"global\",\"deliver\"]]','{legacy_digest}','pre_p7',NULL,NULL,'{{}}','Hawk','Hawk','g1','{}',1,'admitted',NULL,70210)",
        shadow.incarnation,
        "8".repeat(64),
        "a".repeat(64),
    );
    store.execute_for_test(&extra_adm_sql).await.unwrap();

    let refused = check_class_b_rollback(&store, &compatible_target())
        .await
        .unwrap();
    assert!(!refused.allowed);
    assert!(
        refused
            .refusals
            .contains(&ClassBDowngradeRefusal::FreezeNotPersisted),
        "unfrozen freeze_keys_json on p10_admission_records must block Class B downgrade"
    );

    store
        .p10_freeze_admission(&P10FreezeRequest {
            scope: "global".into(),
            capability: "deliver".into(),
            reason: "r2-downgrade-deliver".into(),
            in_flight_drained: true,
            min_reader_schema: 1,
            now_ms: 70_250,
        })
        .await
        .unwrap();
    let allowed = check_class_b_rollback(&store, &compatible_target())
        .await
        .unwrap();
    assert!(allowed.allowed);
    assert!(allowed.refusals.is_empty());

    store.close_for_test().await;
}
