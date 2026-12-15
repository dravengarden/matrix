use super::*;
use crate::matrix_policy_floor::tests::{path_owner_uid, write_local_root_fixture};
use crate::store::Store;
use crate::store::admission_ledger::{
    ClassBDowngradeRefusal, DowngradePathDisable, EnforcementGuardSupport, NewP10Reservation,
    P10AdmissionCohort, P10FreezeRequest, P10FreezeState, P10HardKind, P10ReservationKey,
    P10ReservationState, P10ReservationTransition, P10UnfreezeRequest, TargetReaderCapabilities,
};
use crate::store::fixtures::session as fixture_session;
use crate::store::policy_profiles::snapshot::{Pin as SnapshotPin, Scope, Snapshot};
use crate::store::policy_profiles::{EffectivePolicy, Floor, Input};
use ring::signature::Ed25519KeyPair;
use std::collections::BTreeSet;

pub(super) const OWNER_ALICE: &str = "0123456789abcdef0123456789abcdef";

fn test_postgres_url() -> String {
    std::env::var("MATRIX_TEST_POSTGRES_URL")
        .ok()
        .or_else(|| {
            std::env::vars()
                .find(|(key, _)| key.ends_with("_TEST_POSTGRES_URL"))
                .map(|(_, value)| value)
        })
        .expect("isolated PostgreSQL fixture URL required")
}

fn sign_floor_evidence(e: &Evidence) -> (Vec<u8>, Vec<u8>) {
    let signer = Ed25519KeyPair::from_seed_unchecked(&[42; 32]).unwrap();
    let bytes = serde_json::to_vec(e).unwrap();
    let tag: &[u8] = match e.boundary {
        Boundary::Controller => b"matrix-policy-floor/v1/controller\0",
        Boundary::Machine => b"matrix-policy-floor/v1/machine\0",
    };
    let msg = [tag, bytes.as_slice()].concat();
    let sig = signer.sign(&msg).as_ref().to_vec();
    (bytes, sig)
}

pub(super) fn p7_floors(limit_micros: u64) -> Vec<Floor> {
    use Input::*;
    [
        Global,
        Vendor,
        Identity,
        Credential,
        Grant,
        RuntimeMachine,
        WorkspaceMachine,
        RuntimeCapabilities,
        WorkspaceCapabilities,
        Runtime,
        User,
        Agent,
        Workspace,
    ]
    .into_iter()
    .map(|kind| {
        let mut policy = EffectivePolicy::default();
        if kind == User {
            policy.spend_micros = Some(limit_micros);
        }
        Floor {
            kind,
            id: format!("{kind:?}"),
            revision: 1,
            policy,
        }
    })
    .collect()
}

pub(super) async fn seed_pre_p7_and_p7_sessions(store: &Store) -> (String, String, String, String) {
    store
        .execute_for_test(&format!(
            "INSERT INTO users(id, username, password_algo, password_hash) \
             VALUES('{OWNER_ALICE}', 'u_{OWNER_ALICE}', 'argon2id', 'hash')"
        ))
        .await
        .unwrap();
    for machine in ["Hawk", "Ovh"] {
        store
            .execute_for_test(&format!(
                "INSERT INTO machines(id, display_name, connection_mode, platform, architecture) \
                 VALUES('{machine}', '{machine}', 'outbound_wss', 'linux', 'x86_64') ON CONFLICT DO NOTHING"
            ))
            .await
            .unwrap();
    }
    let mut pre_p7 = fixture_session("sess-pre-p7");
    pre_p7.owner_user_id = Some(OWNER_ALICE.to_owned());
    pre_p7.machine_id = "Hawk".to_owned();
    pre_p7.provider_generation_digest = "g1".to_owned();
    pre_p7.created_at_ms = Some(1_700_000_001_000);
    store.insert_session(&pre_p7).await.unwrap();

    let p7_binding =
        crate::execution_environment::ExecutionBinding::from_record(serde_json::json!({
            "schema": 1,
            "id": "binding-p7-v1",
            "revision": 1,
            "runtime": { "machine_id": "Ovh", "cwd": "/runtime/sess-p7-v1" },
            "environment": {
                "machine_id": "Hawk",
                "id": "env-hawk-1",
                "incarnation": "inc-1",
                "executor_digest": format!("sha256:{}", "ab".repeat(32)),
                "protocol": 1,
            },
            "workspace": {
                "id": "matrix",
                "worktree_id": "sess-p7-v1",
                "source_path": "/sources/matrix",
                "cwd": "/tasks/sess-p7-v1",
            },
            "access": "project",
        }));

    let mut p7 = fixture_session("sess-p7-v1");
    p7.owner_user_id = Some(OWNER_ALICE.to_owned());
    p7.machine_id = "Ovh".to_owned();
    p7.provider_generation_digest = "g1".to_owned();
    p7.execution_binding = Some(p7_binding);
    p7.created_at_ms = Some(1_700_000_002_000);
    store.insert_session(&p7).await.unwrap();
    store
        .execute_for_test("UPDATE sessions SET required_policy_schema = 1 WHERE id = 'sess-p7-v1'")
        .await
        .unwrap();

    let scope = Scope {
        owner: OWNER_ALICE.to_owned(),
        session: "sess-p7-v1".to_owned(),
        incarnation: p7.created_at_ms.unwrap(),
        agent_no: 1,
        agent: "agt-00000001".to_owned(),
        revision: 1,
        placement: "Ovh".to_owned(),
    };
    let snapshot = Snapshot::admit(
        scope,
        BTreeSet::from([SnapshotPin {
            id: "prf-00000001".to_owned(),
            revision: 1,
            epoch: None,
        }]),
        p7_floors(500_000),
    )
    .unwrap();
    let (digest, snap_json) = snapshot.encode().unwrap();
    let escaped_snap = snap_json.replace('\'', "''");
    store
        .execute_for_test(&format!(
            "UPDATE session_agents SET agent_id = 'agt-00000001', agent_revision = 1, \
             backend_id = 'claude-code.anthropic', policy_digest = '{digest}', \
             policy_snapshot = '{escaped_snap}' WHERE session_id = 'sess-p7-v1' AND state = 'active'"
        ))
        .await
        .unwrap();

    (pre_p7.id, p7.id, digest, snap_json)
}

#[tokio::test]
async fn restart_safe_freeze_survives_reopen_blocks_effects_and_requires_fresh_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", dir.path().join("p10b.sqlite").display());
    let artifacts = dir.path().join("artifacts");

    let store = Store::connect(&url, artifacts.clone()).await.unwrap();
    store.migrate().await.unwrap();

    // Default-off before any freeze/capability row exists.
    assert!(
        !store
            .is_p10_enforcement_enabled("global", "launch")
            .await
            .unwrap()
    );
    assert!(
        !store
            .is_p10_admission_frozen(&["global"], &["launch", "deliver"])
            .await
            .unwrap()
    );
    let default_gate = resolve_controller_guard_gate(
        &store,
        &["global"],
        &["launch"],
        "global",
        "launch",
        Condition::Verified,
        Condition::Verified,
    )
    .await
    .unwrap();
    assert_eq!(default_gate.mode, EnforcementMode::DefaultOff);
    assert!(!default_gate.frozen);

    let (pre_p7_id, _, _, _) = seed_pre_p7_and_p7_sessions(&store).await;

    // Persist freeze for launch & deliver.
    let frozen = store
        .p10_freeze_admission(&P10FreezeRequest {
            scope: "global".into(),
            capability: "launch".into(),
            reason: "p10b-cutover-drain".into(),
            in_flight_drained: false,
            min_reader_schema: 1,
            now_ms: 100_000,
        })
        .await
        .unwrap();
    assert_eq!(frozen.state, P10FreezeState::Frozen);
    assert!(!frozen.enforcement_enabled);
    assert!(frozen.queued_intent_preserved);
    assert!(!frozen.in_flight_drained);
    assert_eq!(frozen.freeze_epoch, 1);

    // Simulate Controller restart: close and reopen SQLite from disk.
    store.close_for_test().await;
    let reopened = Store::connect(&url, artifacts).await.unwrap();
    reopened.migrate().await.unwrap();

    assert!(
        reopened
            .is_p10_admission_frozen(&["global"], &["launch"])
            .await
            .unwrap()
    );
    assert!(
        !reopened
            .is_p10_enforcement_enabled("global", "launch")
            .await
            .unwrap()
    );

    // Blocked while frozen: legacy resume and direct reservations both fail closed.
    let floors = p7_floors(500_000);
    let legacy_max = EffectivePolicy {
        spend_micros: Some(250_000),
        ..EffectivePolicy::default()
    };
    let blocked = admit_and_reserve_legacy_session_effect(
        &reopened,
        &LegacyEffectResumeRequest {
            owner_user_id: OWNER_ALICE,
            admission_id: "adm-blocked-1",
            session_id: &pre_p7_id,
            effect_id: "eff-blocked-1",
            operation_id: "op-blocked-1",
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
                "pool-a".into(),
                "w1".into(),
                HardKind::UsdMicros,
                250_000,
                Some(10_000),
            )],
            freeze_scopes: &["global"],
            freeze_capabilities: &["launch", "deliver"],
            now_ms: 100_500,
        },
    )
    .await;
    assert!(blocked.is_err());

    // Unfreeze fails without explicit_unfreeze.
    assert!(
        reopened
            .p10_unfreeze_admission(&P10UnfreezeRequest {
                scope: "global".into(),
                capability: "launch".into(),
                expected_freeze_epoch: 1,
                evidence_digest: "b".repeat(64),
                evidence_observed_at_ms: 110_000,
                explicit_unfreeze: false,
                enable_enforcement: false,
                now_ms: 110_100,
            })
            .await
            .is_err()
    );
    // Unfreeze fails with stale evidence (>= 90s old).
    assert!(
        reopened
            .p10_unfreeze_admission(&P10UnfreezeRequest {
                scope: "global".into(),
                capability: "launch".into(),
                expected_freeze_epoch: 1,
                evidence_digest: "b".repeat(64),
                evidence_observed_at_ms: 110_000,
                explicit_unfreeze: true,
                enable_enforcement: false,
                now_ms: 200_000,
            })
            .await
            .is_err()
    );
    // Unfreeze fails with stale freeze_epoch.
    assert!(
        reopened
            .p10_unfreeze_admission(&P10UnfreezeRequest {
                scope: "global".into(),
                capability: "launch".into(),
                expected_freeze_epoch: 99,
                evidence_digest: "b".repeat(64),
                evidence_observed_at_ms: 110_000,
                explicit_unfreeze: true,
                enable_enforcement: false,
                now_ms: 110_100,
            })
            .await
            .is_err()
    );

    // Unfreeze succeeds with fresh evidence (< 90s) + explicit unfreeze + matching epoch.
    let opened = reopened
        .p10_unfreeze_admission(&P10UnfreezeRequest {
            scope: "global".into(),
            capability: "launch".into(),
            expected_freeze_epoch: 1,
            evidence_digest: "b".repeat(64),
            evidence_observed_at_ms: 110_000,
            explicit_unfreeze: true,
            enable_enforcement: true,
            now_ms: 110_500,
        })
        .await
        .unwrap();
    assert_eq!(opened.state, P10FreezeState::Open);
    assert!(opened.enforcement_enabled);
    assert_eq!(opened.freeze_epoch, 2);
    assert!(
        !reopened
            .is_p10_admission_frozen(&["global"], &["launch"])
            .await
            .unwrap()
    );
    assert!(
        reopened
            .is_p10_enforcement_enabled("global", "launch")
            .await
            .unwrap()
    );

    reopened.close_for_test().await;
}

#[tokio::test]
async fn legacy_pre_p7_and_p7_sessions_resume_on_immutable_bindings_with_separate_p10_rows() {
    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", dir.path().join("legacy.sqlite").display());
    let store = Store::connect(&url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();

    let (pre_p7_id, p7_id, p7_digest, _p7_snap) = seed_pre_p7_and_p7_sessions(&store).await;
    let pre_p7_before = store
        .read_shadow_session(OWNER_ALICE, &pre_p7_id)
        .await
        .unwrap()
        .unwrap();
    let p7_before = store
        .read_shadow_session(OWNER_ALICE, &p7_id)
        .await
        .unwrap()
        .unwrap();

    // Current policy widens spend limit to 1_000_000; pinned/legacy maxima must NOT widen!
    let widened_floors = p7_floors(1_000_000);
    let legacy_recorded = EffectivePolicy {
        spend_micros: Some(250_000),
        ..EffectivePolicy::default()
    };

    // 1. Pre-P7 resume (required_policy_schema IS NULL)
    let res_pre = admit_and_reserve_legacy_session_effect(
        &store,
        &LegacyEffectResumeRequest {
            owner_user_id: OWNER_ALICE,
            admission_id: "adm-pre-p7-1",
            session_id: &pre_p7_id,
            effect_id: "eff-pre-1",
            operation_id: "op-pre-1",
            intent_digest: &"1".repeat(64),
            policy_revision: 1,
            pricing_revision: 1,
            lease_epoch: 1,
            runtime_enrollment: "Hawk",
            execution_enrollment: "Hawk",
            supply_generation: "g1",
            floor_digest: &"a".repeat(64),
            current_floors: &widened_floors,
            recorded_pre_p7_legacy_maximum: Some(&legacy_recorded),
            budget_limits: &[(
                "pool-legacy".into(),
                "w-1".into(),
                HardKind::UsdMicros,
                250_000,
                Some(20_000),
            )],
            freeze_scopes: &["global"],
            freeze_capabilities: &["launch"],
            now_ms: 200_000,
        },
    )
    .await
    .unwrap();
    assert_eq!(res_pre.admission.cohort, P10AdmissionCohort::PreP7);
    assert_eq!(res_pre.admission.required_policy_schema, None);
    assert_eq!(res_pre.admission.policy_digest, None);
    assert_eq!(res_pre.derived_maximum.spend_micros, Some(250_000));
    assert_eq!(res_pre.reservations.len(), 1);
    assert_eq!(res_pre.reservations[0].bound_amount, 20_000);

    // 2. P7-required resume (required_policy_schema = 1)
    let res_p7 = admit_and_reserve_legacy_session_effect(
        &store,
        &LegacyEffectResumeRequest {
            owner_user_id: OWNER_ALICE,
            admission_id: "adm-p7-1",
            session_id: &p7_id,
            effect_id: "eff-p7-1",
            operation_id: "op-p7-1",
            intent_digest: &"2".repeat(64),
            policy_revision: 1,
            pricing_revision: 1,
            lease_epoch: 1,
            runtime_enrollment: "Ovh",
            execution_enrollment: "Hawk",
            supply_generation: "g1",
            floor_digest: &"b".repeat(64),
            current_floors: &widened_floors,
            recorded_pre_p7_legacy_maximum: None,
            budget_limits: &[(
                "pool-p7".into(),
                "w-1".into(),
                HardKind::UsdMicros,
                500_000,
                Some(40_000),
            )],
            freeze_scopes: &["global"],
            freeze_capabilities: &["launch"],
            now_ms: 200_100,
        },
    )
    .await
    .unwrap();
    assert_eq!(res_p7.admission.cohort, P10AdmissionCohort::P7SchemaV1);
    assert_eq!(res_p7.admission.required_policy_schema, Some(1));
    assert_eq!(
        res_p7.admission.policy_digest.as_deref(),
        Some(p7_digest.as_str())
    );
    assert_eq!(res_p7.derived_maximum.spend_micros, Some(500_000));
    assert_eq!(res_p7.reservations.len(), 1);

    // Original sessions + session_agents rows MUST remain completely immutable!
    let pre_p7_after = store
        .read_shadow_session(OWNER_ALICE, &pre_p7_id)
        .await
        .unwrap()
        .unwrap();
    let p7_after = store
        .read_shadow_session(OWNER_ALICE, &p7_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pre_p7_before, pre_p7_after);
    assert_eq!(p7_before, p7_after);

    // Corrupting P7 snapshot MUST refuse recovery.
    store
        .execute_for_test(
            "UPDATE session_agents SET policy_snapshot = '{}' WHERE session_id = 'sess-p7-v1'",
        )
        .await
        .unwrap();
    let corrupt_err = admit_and_reserve_legacy_session_effect(
        &store,
        &LegacyEffectResumeRequest {
            owner_user_id: OWNER_ALICE,
            admission_id: "adm-p7-corrupt",
            session_id: &p7_id,
            effect_id: "eff-p7-2",
            operation_id: "op-p7-2",
            intent_digest: &"3".repeat(64),
            policy_revision: 1,
            pricing_revision: 1,
            lease_epoch: 1,
            runtime_enrollment: "Ovh",
            execution_enrollment: "Hawk",
            supply_generation: "g1",
            floor_digest: &"b".repeat(64),
            current_floors: &widened_floors,
            recorded_pre_p7_legacy_maximum: None,
            budget_limits: &[(
                "pool-p7".into(),
                "w-1".into(),
                HardKind::UsdMicros,
                500_000,
                Some(40_000),
            )],
            freeze_scopes: &["global"],
            freeze_capabilities: &["launch"],
            now_ms: 200_200,
        },
    )
    .await;
    assert!(corrupt_err.is_err());

    store.close_for_test().await;
}

#[test]
fn dual_enforcer_independent_machine_floor_and_option_2a_boundary() {
    // 1. Controller dual-guard (Guard A AND Guard B required) + default-off gate.
    let ctrl_dir = tempfile::tempdir().unwrap();
    let (ctrl_paths, ctrl_ev) = write_local_root_fixture(
        ctrl_dir.path(),
        Provider::ClaudeCode,
        HostKind::Ovh,
        Boundary::Controller,
    );
    let mut ctrl_v =
        Verifier::from_local_root_for_test(&ctrl_paths, path_owner_uid(&ctrl_paths.manifest))
            .unwrap();
    let (cb1, cs1) = sign_floor_evidence(&ctrl_ev);
    let mut ctrl_ev2 = ctrl_ev.clone();
    ctrl_ev2.sequence += 1;
    let (cb2, cs2) = sign_floor_evidence(&ctrl_ev2);

    // Default-off gate refuses live enforcement.
    let p_off = ctrl_v
        .permit_launch(
            SignedEvidence {
                bytes: &cb1,
                signature: &cs1,
            },
            0,
        )
        .unwrap();
    assert_eq!(
        ControllerGate::default_off().enforce_launch(
            &mut ctrl_v,
            p_off,
            SignedEvidence {
                bytes: &cb2,
                signature: &cs2
            },
            5,
            &DualGuardGate::default_off(),
            &Option2AContext::strict_isolated(),
        ),
        Err(EnforcementDenial::DisabledDefaultOff)
    );

    // Guard A failure refuses; Guard B failure refuses; freeze refuses; unanimous passes.
    let ctrl_gate = ControllerGate::new(EnforcementMode::Active);
    for (bad_guards, expected) in [
        (
            DualGuardGate {
                guard_a: Condition::Failed,
                guard_b: Condition::Verified,
                frozen: false,
                mode: EnforcementMode::Active,
            },
            EnforcementDenial::GuardA,
        ),
        (
            DualGuardGate {
                guard_a: Condition::Verified,
                guard_b: Condition::Unknown,
                frozen: false,
                mode: EnforcementMode::Active,
            },
            EnforcementDenial::GuardB,
        ),
        (
            DualGuardGate {
                guard_a: Condition::Verified,
                guard_b: Condition::Verified,
                frozen: true,
                mode: EnforcementMode::Active,
            },
            EnforcementDenial::Frozen,
        ),
    ] {
        let mut ev_a = ctrl_ev.clone();
        ev_a.sequence += 10;
        ev_a.scope.effect_id = format!("eff-{expected:?}");
        let mut ev_b = ev_a.clone();
        ev_b.sequence += 1;
        let (ba, sa) = sign_floor_evidence(&ev_a);
        let (bb, sb) = sign_floor_evidence(&ev_b);
        let mut v_local =
            Verifier::from_local_root_for_test(&ctrl_paths, path_owner_uid(&ctrl_paths.manifest))
                .unwrap();
        let permit = v_local
            .permit_launch(
                SignedEvidence {
                    bytes: &ba,
                    signature: &sa,
                },
                0,
            )
            .unwrap();
        assert_eq!(
            ctrl_gate.enforce_launch(
                &mut v_local,
                permit,
                SignedEvidence {
                    bytes: &bb,
                    signature: &sb
                },
                5,
                &bad_guards,
                &Option2AContext::strict_isolated(),
            ),
            Err(expected)
        );
    }

    let mut v_ok =
        Verifier::from_local_root_for_test(&ctrl_paths, path_owner_uid(&ctrl_paths.manifest))
            .unwrap();
    let permit_ok = v_ok
        .permit_launch(
            SignedEvidence {
                bytes: &cb1,
                signature: &cs1,
            },
            0,
        )
        .unwrap();
    let enforced = ctrl_gate
        .enforce_launch(
            &mut v_ok,
            permit_ok,
            SignedEvidence {
                bytes: &cb2,
                signature: &cs2,
            },
            5,
            &DualGuardGate {
                guard_a: Condition::Verified,
                guard_b: Condition::Verified,
                frozen: false,
                mode: EnforcementMode::Active,
            },
            &Option2AContext::strict_isolated(),
        )
        .unwrap();
    assert_eq!(enforced.boundary(), Boundary::Controller);
    assert!(!enforced.local_root_residual());

    // 2. Independent Machine local floor refuses forged positive Controller decision
    //    (Anthropic attempted on Hawk and on Falcon).
    let mach_gate = MachineGate::new(EnforcementMode::Active);
    for forbidden_host in [HostKind::Hawk, HostKind::Falcon] {
        let dir = tempfile::tempdir().unwrap();
        // Machine's local root is legitimately configured for Antigravity on Hawk/Falcon
        // (with deny_vendors = ["anthropic"] in machine-floor.toml).
        let (paths, mut forged_ev) = write_local_root_fixture(
            dir.path(),
            Provider::Antigravity,
            forbidden_host,
            Boundary::Machine,
        );
        let v_mach =
            Verifier::from_local_root_for_test(&paths, path_owner_uid(&paths.manifest)).unwrap();
        // Attacker forges Anthropic supply in evidence AND passes controller_claimed_allow = true!
        forged_ev.supply.provider = Provider::ClaudeCode;
        forged_ev.supply.runtime = Runtime::Claude;
        forged_ev.supply.schema = CredentialSchema::ClaudeCodeAuth;
        forged_ev.supply.credential_realm = Realm::Anthropic;
        forged_ev.supply.contacts = BTreeSet::from([Realm::Anthropic]);
        let (fb, fs) = sign_floor_evidence(&forged_ev);
        let forged_status = MachineLocalStatus {
            mode: EnforcementMode::Active,
            lease_fenced: false,
            controller_claimed_allow: true,
        };
        assert!(
            mach_gate
                .verify_independent_floor(
                    &v_mach,
                    SignedEvidence {
                        bytes: &fb,
                        signature: &fs
                    },
                    5,
                    &forged_status,
                    &Option2AContext::strict_isolated(),
                )
                .is_err()
        );
    }

    // 3. Option 2A interactive colocated Google worker on Hawk allowed ONLY for root interactive worker,
    //    NEVER transferable to child sessions, browsers, Automations, forks, managed children, or managed-read-only.
    let hawk_dir = tempfile::tempdir().unwrap();
    let (hawk_paths, hawk_ev) = write_local_root_fixture(
        hawk_dir.path(),
        Provider::Antigravity,
        HostKind::Hawk,
        Boundary::Machine,
    );
    let (hb1, hs1) = sign_floor_evidence(&hawk_ev);
    let mut hawk_ev2 = hawk_ev.clone();
    hawk_ev2.sequence += 1;
    let (hb2, hs2) = sign_floor_evidence(&hawk_ev2);
    let local_ok = MachineLocalStatus {
        mode: EnforcementMode::Active,
        lease_fenced: false,
        controller_claimed_allow: false,
    };

    let mut v_hawk =
        Verifier::from_local_root_for_test(&hawk_paths, path_owner_uid(&hawk_paths.manifest))
            .unwrap();
    let p_opt2a = v_hawk
        .permit_launch(
            SignedEvidence {
                bytes: &hb1,
                signature: &hs1,
            },
            0,
        )
        .unwrap();
    let res_opt2a = mach_gate
        .enforce_launch(
            &mut v_hawk,
            p_opt2a,
            SignedEvidence {
                bytes: &hb2,
                signature: &hs2,
            },
            5,
            &local_ok,
            &Option2AContext::interactive_root_worker(),
        )
        .unwrap();
    assert!(res_opt2a.local_root_residual());

    // Fenced lease refuses immediately.
    let mut v_fenced =
        Verifier::from_local_root_for_test(&hawk_paths, path_owner_uid(&hawk_paths.manifest))
            .unwrap();
    let p_fenced = v_fenced
        .permit_launch(
            SignedEvidence {
                bytes: &hb1,
                signature: &hs1,
            },
            0,
        )
        .unwrap();
    assert_eq!(
        mach_gate.enforce_launch(
            &mut v_fenced,
            p_fenced,
            SignedEvidence {
                bytes: &hb2,
                signature: &hs2
            },
            5,
            &MachineLocalStatus {
                mode: EnforcementMode::Active,
                lease_fenced: true,
                controller_claimed_allow: true,
            },
            &Option2AContext::interactive_root_worker(),
        ),
        Err(EnforcementDenial::LeaseFenced)
    );

    // Every non-transfer role MUST be denied with Option2ABoundary.
    for mutate in [
        |c: &mut Option2AContext| c.is_child_session = true,
        |c: &mut Option2AContext| c.is_browser = true,
        |c: &mut Option2AContext| c.is_automation = true,
        |c: &mut Option2AContext| c.is_fork = true,
        |c: &mut Option2AContext| c.is_managed_child = true,
        |c: &mut Option2AContext| c.is_managed_read_only = true,
        |c: &mut Option2AContext| c.is_read_only_subagent = true,
        |c: &mut Option2AContext| c.is_swarm_or_workflow = true,
    ] {
        let mut ctx = Option2AContext::interactive_root_worker();
        mutate(&mut ctx);
        let mut v_case =
            Verifier::from_local_root_for_test(&hawk_paths, path_owner_uid(&hawk_paths.manifest))
                .unwrap();
        let p_case = v_case
            .permit_launch(
                SignedEvidence {
                    bytes: &hb1,
                    signature: &hs1,
                },
                0,
            )
            .unwrap();
        assert_eq!(
            mach_gate.enforce_launch(
                &mut v_case,
                p_case,
                SignedEvidence {
                    bytes: &hb2,
                    signature: &hs2
                },
                5,
                &local_ok,
                &ctx,
            ),
            Err(EnforcementDenial::Option2ABoundary)
        );
    }
}

#[tokio::test]
async fn reservation_ledger_atomicity_idempotency_uncertain_retention_and_class_b_downgrade() {
    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", dir.path().join("ledger.sqlite").display());
    let artifacts = dir.path().join("artifacts");
    let store = Store::connect(&url, artifacts.clone()).await.unwrap();
    store.migrate().await.unwrap();

    // Unknown bound (None) and zero bound refused.
    for bad_bound in [None, Some(0)] {
        assert!(
            store
                .p10_hold_bound(
                    &["global"],
                    &["launch"],
                    &NewP10Reservation {
                        owner_user_id: OWNER_ALICE.into(),
                        operation_id: "op-bad".into(),
                        effect_id: "eff-bad".into(),
                        pool: "pool-usd".into(),
                        window_id: "2026-12".into(),
                        kind: P10HardKind::UsdMicros,
                        intent_digest: "a".repeat(64),
                        policy_revision: 1,
                        pricing_revision: 1,
                        lease_epoch: 1,
                        limit_amount: 100_000,
                        bound_amount: bad_bound,
                        admission_id: None,
                        now_ms: 1000,
                    },
                )
                .await
                .is_err()
        );
    }

    // Reserve 60_000 out of 100_000.
    let r1 = NewP10Reservation {
        owner_user_id: OWNER_ALICE.into(),
        operation_id: "op-1".into(),
        effect_id: "eff-1".into(),
        pool: "pool-usd".into(),
        window_id: "2026-12".into(),
        kind: P10HardKind::UsdMicros,
        intent_digest: "a".repeat(64),
        policy_revision: 1,
        pricing_revision: 1,
        lease_epoch: 1,
        limit_amount: 100_000,
        bound_amount: Some(60_000),
        admission_id: None,
        now_ms: 1000,
    };
    let row1 = store
        .p10_hold_bound(&["global"], &["launch"], &r1)
        .await
        .unwrap();
    assert_eq!(row1.state, P10ReservationState::Prepared);

    // Double reservation refused.
    assert!(
        store
            .p10_hold_bound(&["global"], &["launch"], &r1)
            .await
            .is_err()
    );

    // Conflicting intent_digest on same operation_id refused.
    let mut conflict_intent = r1.clone();
    conflict_intent.effect_id = "eff-1b".into();
    conflict_intent.intent_digest = "b".repeat(64);
    assert!(
        store
            .p10_hold_bound(&["global"], &["launch"], &conflict_intent)
            .await
            .is_err()
    );

    // Exceeding remaining limit (60_000 + 50_000 > 100_000) refused.
    let mut over = r1.clone();
    over.operation_id = "op-over".into();
    over.effect_id = "eff-over".into();
    over.bound_amount = Some(50_000);
    assert!(
        store
            .p10_hold_bound(&["global"], &["launch"], &over)
            .await
            .is_err()
    );

    // Reserve second 30_000 (total held = 90_000), cancel as non_dispatch -> frees 30_000.
    let mut r2 = r1.clone();
    r2.operation_id = "op-2".into();
    r2.effect_id = "eff-2".into();
    r2.bound_amount = Some(30_000);
    store
        .p10_hold_bound(&["global"], &["launch"], &r2)
        .await
        .unwrap();
    let k2 = P10ReservationKey {
        owner_user_id: OWNER_ALICE.into(),
        operation_id: "op-2".into(),
        effect_id: "eff-2".into(),
        pool: "pool-usd".into(),
        window_id: "2026-12".into(),
        kind: P10HardKind::UsdMicros,
    };
    let non_disp = P10ReservationTransition::MarkNonDispatch {
        receipt_ref: "rcpt-cancel-2".into(),
    };
    let canceled = store
        .p10_transition_reservation(&k2, &non_disp, 1010)
        .await
        .unwrap();
    assert_eq!(canceled.state, P10ReservationState::NonDispatch);
    // Idempotent replay of non_dispatch succeeds; contradictory ref fails.
    assert!(
        store
            .p10_transition_reservation(&k2, &non_disp, 1011)
            .await
            .is_ok()
    );
    assert!(
        store
            .p10_transition_reservation(
                &k2,
                &P10ReservationTransition::MarkNonDispatch {
                    receipt_ref: "rcpt-other".into(),
                },
                1012,
            )
            .await
            .is_err()
    );

    // Transition op-1: prepared -> dispatched -> unknown (uncertain hold).
    let k1 = P10ReservationKey {
        owner_user_id: OWNER_ALICE.into(),
        operation_id: "op-1".into(),
        effect_id: "eff-1".into(),
        pool: "pool-usd".into(),
        window_id: "2026-12".into(),
        kind: P10HardKind::UsdMicros,
    };
    store
        .p10_transition_reservation(&k1, &P10ReservationTransition::MarkDispatched, 1020)
        .await
        .unwrap();
    store
        .p10_transition_reservation(&k1, &P10ReservationTransition::MarkUnknown, 1030)
        .await
        .unwrap();
    // Cannot cancel as non_dispatch once dispatched!
    assert!(
        store
            .p10_transition_reservation(&k1, &non_disp, 1035)
            .await
            .is_err()
    );

    // Simulate restart: reopen store and confirm uncertain hold is still retained!
    store.close_for_test().await;
    let reopened = Store::connect(&url, artifacts).await.unwrap();
    reopened.migrate().await.unwrap();

    let exp = reopened
        .p10_pool_exposure(
            OWNER_ALICE,
            "pool-usd",
            "2026-12",
            P10HardKind::UsdMicros,
            100_000,
        )
        .await
        .unwrap();
    assert_eq!(exp.settled, 0);
    assert_eq!(exp.held, 60_000);
    assert_eq!(exp.uncertain_held, 60_000);
    assert_eq!(exp.remaining, 40_000);

    // Class B downgrade check BEFORE freeze -> refused (FreezeNotPersisted).
    let compatible_target = TargetReaderCapabilities {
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
    };
    let pre_freeze = check_class_b_rollback(&reopened, &compatible_target)
        .await
        .unwrap();
    assert!(!pre_freeze.allowed);
    assert!(
        pre_freeze
            .refusals
            .contains(&ClassBDowngradeRefusal::FreezeNotPersisted)
    );
    assert_eq!(pre_freeze.preserved_uncertain_holds, 1);

    // Freeze affected capability without draining -> refused (InFlightNotDrained).
    reopened
        .p10_freeze_admission(&P10FreezeRequest {
            scope: "global".into(),
            capability: "launch".into(),
            reason: "class-b-rollback".into(),
            in_flight_drained: false,
            min_reader_schema: 1,
            now_ms: 2000,
        })
        .await
        .unwrap();
    let undrained = check_class_b_rollback(&reopened, &compatible_target)
        .await
        .unwrap();
    assert!(!undrained.allowed);
    assert_eq!(
        undrained.refusals,
        vec![ClassBDowngradeRefusal::InFlightNotDrained]
    );

    // Mark drained (op-1 is reconciled unknown, op-2 is non_dispatch: 0 prepared/dispatched)
    // -> now check incompatible target (missing Guard B / missing P10 reader).
    reopened
        .p10_mark_freeze_drained("global", "launch", 2100)
        .await
        .unwrap();
    let missing_guard = check_class_b_rollback(
        &reopened,
        &TargetReaderCapabilities {
            guards: EnforcementGuardSupport {
                guard_b: false,
                ..compatible_target.guards
            },
            ..compatible_target.clone()
        },
    )
    .await
    .unwrap();
    assert!(!missing_guard.allowed);
    assert!(
        missing_guard
            .refusals
            .contains(&ClassBDowngradeRefusal::MissingEnforcementGuard)
    );

    let incompatible_reader = check_class_b_rollback(
        &reopened,
        &TargetReaderCapabilities {
            supports_p10_admission_ledger: false,
            ..compatible_target.clone()
        },
    )
    .await
    .unwrap();
    assert!(!incompatible_reader.allowed);
    assert!(
        incompatible_reader
            .refusals
            .contains(&ClassBDowngradeRefusal::IncompatibleReader)
    );

    // Compatible target passes and preserves uncertain holds + additive rows!
    let ok = check_class_b_rollback(&reopened, &compatible_target)
        .await
        .unwrap();
    assert!(ok.allowed);
    assert!(ok.refusals.is_empty());
    assert_eq!(ok.preserved_freeze_rows, 1);
    assert_eq!(ok.preserved_uncertain_holds, 1);

    // Also passes when older reader independently disables affected + legacy paths across restart.
    let disabled_ok = check_class_b_rollback(
        &reopened,
        &TargetReaderCapabilities {
            supports_p10_admission_ledger: false,
            disabled_paths: DowngradePathDisable {
                affected_paths_across_restart: true,
                legacy_entry_points_across_restart: true,
            },
            ..compatible_target
        },
    )
    .await
    .unwrap();
    assert!(disabled_ok.allowed);

    // Finally settle op-1 with receipt (charged 42_000 <= 60_000), verify idempotency & overrun refusal.
    let settle = P10ReservationTransition::SettleFinal {
        receipt_ref: "rcpt-final-1".into(),
        charged_amount: 42_000,
    };
    let settled = reopened
        .p10_transition_reservation(&k1, &settle, 3000)
        .await
        .unwrap();
    assert_eq!(settled.state, P10ReservationState::Final);
    assert_eq!(settled.charged_amount, Some(42_000));
    // Idempotent replay succeeds.
    assert!(
        reopened
            .p10_transition_reservation(&k1, &settle, 3001)
            .await
            .is_ok()
    );
    // Contradictory replay refuses.
    assert!(
        reopened
            .p10_transition_reservation(
                &k1,
                &P10ReservationTransition::SettleFinal {
                    receipt_ref: "rcpt-final-1".into(),
                    charged_amount: 43_000,
                },
                3002,
            )
            .await
            .is_err()
    );
    let exp_after = reopened
        .p10_pool_exposure(
            OWNER_ALICE,
            "pool-usd",
            "2026-12",
            P10HardKind::UsdMicros,
            100_000,
        )
        .await
        .unwrap();
    assert_eq!(exp_after.settled, 42_000);
    assert_eq!(exp_after.held, 0);
    assert_eq!(exp_after.uncertain_held, 0);
    assert_eq!(exp_after.remaining, 58_000);

    reopened.close_for_test().await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres"]
async fn postgres_p10b_ledger_freeze_legacy_resume_and_copy_parity() {
    let pg_url = test_postgres_url();
    let dir = tempfile::tempdir().unwrap();
    let artifacts = dir.path().join("artifacts");
    let store = Store::connect(&pg_url, artifacts.clone()).await.unwrap();
    store.migrate().await.unwrap();

    let (pre_p7_id, p7_id, _digest, _snap) = seed_pre_p7_and_p7_sessions(&store).await;
    let floors = p7_floors(500_000);
    let legacy_max = EffectivePolicy {
        spend_micros: Some(200_000),
        ..EffectivePolicy::default()
    };

    let pre = admit_and_reserve_legacy_session_effect(
        &store,
        &LegacyEffectResumeRequest {
            owner_user_id: OWNER_ALICE,
            admission_id: "adm-pg-pre-1",
            session_id: &pre_p7_id,
            effect_id: "eff-pg-1",
            operation_id: "op-pg-1",
            intent_digest: &"a".repeat(64),
            policy_revision: 1,
            pricing_revision: 1,
            lease_epoch: 1,
            runtime_enrollment: "Hawk",
            execution_enrollment: "Hawk",
            supply_generation: "g1",
            floor_digest: &"c".repeat(64),
            current_floors: &floors,
            recorded_pre_p7_legacy_maximum: Some(&legacy_max),
            budget_limits: &[(
                "pool-pg".into(),
                "w-pg".into(),
                HardKind::UsdMicros,
                200_000,
                Some(50_000),
            )],
            freeze_scopes: &["global"],
            freeze_capabilities: &["launch"],
            now_ms: 500_000,
        },
    )
    .await
    .unwrap();
    assert_eq!(pre.admission.cohort, P10AdmissionCohort::PreP7);

    let p7 = admit_and_reserve_legacy_session_effect(
        &store,
        &LegacyEffectResumeRequest {
            owner_user_id: OWNER_ALICE,
            admission_id: "adm-pg-p7-1",
            session_id: &p7_id,
            effect_id: "eff-pg-2",
            operation_id: "op-pg-2",
            intent_digest: &"b".repeat(64),
            policy_revision: 1,
            pricing_revision: 1,
            lease_epoch: 1,
            runtime_enrollment: "Ovh",
            execution_enrollment: "Hawk",
            supply_generation: "g1",
            floor_digest: &"d".repeat(64),
            current_floors: &floors,
            recorded_pre_p7_legacy_maximum: None,
            budget_limits: &[(
                "pool-pg".into(),
                "w-pg".into(),
                HardKind::UsdMicros,
                200_000,
                Some(75_000),
            )],
            freeze_scopes: &["global"],
            freeze_capabilities: &["launch"],
            now_ms: 500_100,
        },
    )
    .await
    .unwrap();
    assert_eq!(p7.admission.cohort, P10AdmissionCohort::P7SchemaV1);

    let k1 = P10ReservationKey {
        owner_user_id: OWNER_ALICE.into(),
        operation_id: "op-pg-1".into(),
        effect_id: "eff-pg-1".into(),
        pool: "pool-pg".into(),
        window_id: "w-pg".into(),
        kind: P10HardKind::UsdMicros,
    };
    let k2 = P10ReservationKey {
        owner_user_id: OWNER_ALICE.into(),
        operation_id: "op-pg-2".into(),
        effect_id: "eff-pg-2".into(),
        pool: "pool-pg".into(),
        window_id: "w-pg".into(),
        kind: P10HardKind::UsdMicros,
    };
    store
        .p10_transition_reservation(&k2, &P10ReservationTransition::MarkDispatched, 500_200)
        .await
        .unwrap();
    store
        .p10_transition_reservation(&k2, &P10ReservationTransition::MarkUnknown, 500_300)
        .await
        .unwrap();

    // Finding 8 on PostgreSQL: direct SQL insert with cohort='p7_schema_v1' and NULL required_policy_schema is rejected.
    let null_p7_sql = format!(
        "INSERT INTO p10_admission_records VALUES ('{OWNER_ALICE}','adm-bad-pg','{p7_id}',1,'eff-bad','op-bad','{}',1,1,'[[\"global\",\"launch\"]]','{}','p7_schema_v1',NULL,'{}','{{}}','Ovh','Hawk','g1','{}',1,'admitted',NULL,500350)",
        "4".repeat(64),
        "1".repeat(64),
        "2".repeat(64),
        "3".repeat(64),
    );
    assert!(store.execute_for_test(&null_p7_sql).await.is_err());

    // R2 Finding on PostgreSQL:
    // (a) Uncapped empty-budget admission attempt is refused with zero stranded rows.
    let uncapped_floors = p7_floors(500_000)
        .into_iter()
        .map(|mut f| {
            f.policy.spend_micros = None;
            f.policy.concurrency = None;
            f
        })
        .collect::<Vec<_>>();
    let uncapped_legacy = EffectivePolicy::default();
    assert!(
        admit_and_reserve_legacy_session_effect(
            &store,
            &LegacyEffectResumeRequest {
                owner_user_id: OWNER_ALICE,
                admission_id: "adm-pg-empty-budget",
                session_id: &pre_p7_id,
                effect_id: "eff-pg-empty",
                operation_id: "op-pg-empty",
                intent_digest: &"9".repeat(64),
                policy_revision: 1,
                pricing_revision: 1,
                lease_epoch: 1,
                runtime_enrollment: "Hawk",
                execution_enrollment: "Hawk",
                supply_generation: "g1",
                floor_digest: &"c".repeat(64),
                current_floors: &uncapped_floors,
                recorded_pre_p7_legacy_maximum: Some(&uncapped_legacy),
                budget_limits: &[],
                freeze_scopes: &["global"],
                freeze_capabilities: &["launch"],
                now_ms: 500_360,
            },
        )
        .await
        .is_err()
    );
    assert!(
        store
            .load_p10_admission(OWNER_ALICE, "adm-pg-empty-budget")
            .await
            .unwrap()
            .is_none()
    );

    // (b) Replaying adm-pg-pre-1 with changed intent_digest, policy_revision, pricing_revision,
    // or freeze_keys is refused on PostgreSQL.
    for (bad_intent, bad_pol, bad_price, bad_caps) in [
        ("f".repeat(64), 1, 1, &["launch"][..]),
        ("a".repeat(64), 2, 1, &["launch"][..]),
        ("a".repeat(64), 1, 2, &["launch"][..]),
        ("a".repeat(64), 1, 1, &["deliver"][..]),
    ] {
        assert!(
            admit_and_reserve_legacy_session_effect(
                &store,
                &LegacyEffectResumeRequest {
                    owner_user_id: OWNER_ALICE,
                    admission_id: "adm-pg-pre-1",
                    session_id: &pre_p7_id,
                    effect_id: "eff-pg-1",
                    operation_id: "op-pg-1",
                    intent_digest: &bad_intent,
                    policy_revision: bad_pol,
                    pricing_revision: bad_price,
                    lease_epoch: 1,
                    runtime_enrollment: "Hawk",
                    execution_enrollment: "Hawk",
                    supply_generation: "g1",
                    floor_digest: &"c".repeat(64),
                    current_floors: &floors,
                    recorded_pre_p7_legacy_maximum: Some(&legacy_max),
                    budget_limits: &[(
                        "pool-pg".into(),
                        "w-pg".into(),
                        HardKind::UsdMicros,
                        200_000,
                        Some(50_000),
                    )],
                    freeze_scopes: &["global"],
                    freeze_capabilities: bad_caps,
                    now_ms: 500_000,
                },
            )
            .await
            .is_err()
        );
    }

    // (c) Direct admitted row carrying extra freeze pair ("global","deliver") blocks downgrade on
    // PostgreSQL until ("global","deliver") is also frozen (proving p10_admission_records.freeze_keys_json
    // is included in evaluate_class_b_downgrade's affected_freeze_pairs).
    let extra_adm_sql = format!(
        "INSERT INTO p10_admission_records VALUES ('{OWNER_ALICE}','adm-pg-extra-freeze','{pre_p7_id}',1700000001000,'eff-pg-extra','op-pg-extra','{}',1,1,'[[\"global\",\"deliver\"]]','{}','pre_p7',NULL,NULL,'{{}}','Hawk','Hawk','g1','{}',1,'admitted',NULL,500370)",
        "5".repeat(64),
        "6".repeat(64),
        "7".repeat(64),
    );
    store.execute_for_test(&extra_adm_sql).await.unwrap();

    // Finding 5 on PostgreSQL: freezing with in_flight_drained=true is refused while op-pg-1 is still prepared.
    assert!(
        store
            .p10_freeze_admission(&P10FreezeRequest {
                scope: "global".into(),
                capability: "launch".into(),
                reason: "pg-copy-check".into(),
                in_flight_drained: true,
                min_reader_schema: 1,
                now_ms: 500_400,
            })
            .await
            .is_err()
    );
    store
        .p10_freeze_admission(&P10FreezeRequest {
            scope: "global".into(),
            capability: "launch".into(),
            reason: "pg-copy-check".into(),
            in_flight_drained: false,
            min_reader_schema: 1,
            now_ms: 500_400,
        })
        .await
        .unwrap();

    // Finding 4 on PostgreSQL: frozen scope blocks MarkDispatched on already-Prepared op-pg-1.
    assert!(
        store
            .p10_transition_reservation(&k1, &P10ReservationTransition::MarkDispatched, 500_410)
            .await
            .is_err()
    );
    // Marking freeze drained is refused while op-pg-1 remains prepared.
    assert!(
        store
            .p10_mark_freeze_drained("global", "launch", 500_420)
            .await
            .is_err()
    );

    let pg_target = TargetReaderCapabilities {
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
    };
    // Downgrade is REFUSED while op-pg-1 is still prepared.
    let undrained_pg = check_class_b_rollback(&store, &pg_target).await.unwrap();
    assert!(!undrained_pg.allowed);
    assert!(
        undrained_pg
            .refusals
            .contains(&ClassBDowngradeRefusal::InFlightNotDrained)
    );

    // Drain op-pg-1 via proven non_dispatch (op-pg-2 remains reconciled unknown hold).
    store
        .p10_transition_reservation(
            &k1,
            &P10ReservationTransition::MarkNonDispatch {
                receipt_ref: "rcpt-pg-drain-1".into(),
            },
            500_450,
        )
        .await
        .unwrap();
    store
        .p10_mark_freeze_drained("global", "launch", 500_460)
        .await
        .unwrap();

    // Downgrade MUST STILL BE REFUSED because adm-pg-extra-freeze references unfrozen ("global","deliver")!
    let unfrozen_adm_pair = check_class_b_rollback(&store, &pg_target).await.unwrap();
    assert!(!unfrozen_adm_pair.allowed);
    assert!(
        unfrozen_adm_pair
            .refusals
            .contains(&ClassBDowngradeRefusal::FreezeNotPersisted)
    );

    // Freeze ("global","deliver") too -> now all reservation & admission freeze pairs are frozen and drained!
    store
        .p10_freeze_admission(&P10FreezeRequest {
            scope: "global".into(),
            capability: "deliver".into(),
            reason: "pg-copy-check-deliver".into(),
            in_flight_drained: true,
            min_reader_schema: 1,
            now_ms: 500_470,
        })
        .await
        .unwrap();

    // Copy PostgreSQL -> SQLite and verify exact parity across all P10-B tables.
    let copy_url = format!("sqlite://{}", dir.path().join("pg-copy.sqlite").display());
    crate::store::postgres_to_sqlite(&pg_url, &copy_url, artifacts.clone())
        .await
        .unwrap();
    let copied = Store::connect(&copy_url, artifacts).await.unwrap();
    copied.migrate().await.unwrap();

    assert!(
        copied
            .is_p10_admission_frozen(&["global"], &["launch"])
            .await
            .unwrap()
    );
    assert_eq!(
        copied
            .list_p10_admissions_for_session(OWNER_ALICE, &pre_p7_id, 1_700_000_001_000)
            .await
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        copied
            .list_p10_admissions_for_session(OWNER_ALICE, &p7_id, 1_700_000_002_000)
            .await
            .unwrap()
            .len(),
        1
    );
    let copied_pre = copied
        .load_p10_admission(OWNER_ALICE, "adm-pg-pre-1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(copied_pre.intent_digest, "a".repeat(64));
    assert_eq!(copied_pre.policy_revision, 1);
    assert_eq!(copied_pre.pricing_revision, 1);
    assert_eq!(
        copied_pre.freeze_keys,
        vec![("global".to_owned(), "launch".to_owned())]
    );
    let copied_exp = copied
        .p10_pool_exposure(
            OWNER_ALICE,
            "pool-pg",
            "w-pg",
            P10HardKind::UsdMicros,
            200_000,
        )
        .await
        .unwrap();
    assert_eq!(copied_exp.held, 75_000);
    assert_eq!(copied_exp.uncertain_held, 75_000);
    assert_eq!(copied_exp.remaining, 125_000);

    let copied_rollback = check_class_b_rollback(&copied, &pg_target).await.unwrap();
    assert!(copied_rollback.allowed);
    assert_eq!(copied_rollback.preserved_admission_rows, 3);
    assert_eq!(copied_rollback.preserved_reservation_rows, 2);
    assert_eq!(copied_rollback.preserved_uncertain_holds, 1);

    copied.close_for_test().await;
    store.close_for_test().await;
}
