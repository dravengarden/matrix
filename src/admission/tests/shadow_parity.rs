use super::*;
use crate::matrix_policy_floor::tests::write_local_root_fixture;
use crate::store::Store;
use crate::store::admission_shadow::{ShadowReadQuery, ShadowStoreSnapshot};
use crate::store::fixtures::session as fixture_session;
use crate::store::policy_profiles::snapshot::{Scope, Snapshot};
use crate::store::provider_accounts::{Account, Registry};
use crate::store::supply::{Card, Evidence as SupplyEvidence, Lineage, Pin, Protocol, Task};
use ring::signature::Ed25519KeyPair;
use std::collections::{BTreeMap, BTreeSet};

const ALICE: &str = "0123456789abcdef0123456789abcdef";
const BOB: &str = "fedcba9876543210fedcba9876543210";
const ACCOUNT_PI: &str = "12345678-1234-1234-1234-123456789abc";
const ACCOUNT_DISABLED: &str = "22345678-1234-1234-1234-123456789abc";
const ACCOUNT_REVOKING: &str = "32345678-1234-1234-1234-123456789abc";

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

fn sign_evidence(e: &Evidence) -> (Vec<u8>, Vec<u8>) {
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

fn local_root_candidate(provider: Provider, kind: HostKind) -> (Candidate, String) {
    let ctrl_dir = tempfile::tempdir().unwrap();
    let mach_dir = tempfile::tempdir().unwrap();
    let (ctrl_paths, mut ctrl_ev) =
        write_local_root_fixture(ctrl_dir.path(), provider, kind, Boundary::Controller);
    let (mach_paths, mut mach_ev) =
        write_local_root_fixture(mach_dir.path(), provider, kind, Boundary::Machine);

    // Bind owner & account to ALICE / ACCOUNT_PI so store records and local roots agree.
    for (paths, ev) in [(&ctrl_paths, &mut ctrl_ev), (&mach_paths, &mut mach_ev)] {
        let mut doc: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&paths.manifest).unwrap()).unwrap();
        doc["account"]["owner"] = serde_json::json!(ALICE);
        doc["account"]["account"] = serde_json::json!(ACCOUNT_PI);
        std::fs::write(&paths.manifest, serde_json::to_vec(&doc).unwrap()).unwrap();
        ev.scope.identity.owner = ALICE.to_owned();
        ev.scope.identity.account = ACCOUNT_PI.to_owned();
        ev.scope.principal = ALICE.to_owned();
        ev.scope.operation_id = "op-parity-01".to_owned();
        ev.custody = ev.scope.identity.clone();
    }

    let ctrl_verifier = Verifier::from_local_root(&ctrl_paths).unwrap();
    let mach_verifier = Verifier::from_local_root(&mach_paths).unwrap();
    let (cb, cs) = sign_evidence(&ctrl_ev);
    let (mb, ms) = sign_evidence(&mach_ev);
    let ctrl_proof = ctrl_verifier
        .verify(
            SignedEvidence {
                bytes: &cb,
                signature: &cs,
            },
            0,
        )
        .unwrap();
    let mach_proof = mach_verifier
        .verify(
            SignedEvidence {
                bytes: &mb,
                signature: &ms,
            },
            0,
        )
        .unwrap();

    let digest = ctrl_ev.floor_digest.clone();
    let mut runtime = host(&format!("{kind:?}"));
    runtime.facts.expected.digest = digest.clone();
    runtime.status.observed.digest = digest.clone();
    let execution = host("Hawk");
    let candidate = Candidate {
        runtime,
        execution,
        controller: ctrl_proof,
        machine: mach_proof,
        guard_a: Pass,
        guard_b: Pass,
        floors: floors(),
        compatibility: Pass,
    };
    (candidate, digest)
}

async fn seed_user(store: &Store, user_id: &str) {
    let stmt = format!(
        "INSERT INTO users(id, username, password_algo, password_hash) \
         VALUES('{user_id}', 'u_{user_id}', 'argon2id', 'hash')"
    );
    store.execute_for_test(&stmt).await.unwrap();
}

struct SeededIds {
    offering_pin: Pin,
    p7_scope: Scope,
    p7_corrupt_scope: Scope,
}

async fn seed_sessions(store: &Store) -> (Scope, Scope) {
    let mut prep7 = fixture_session("sess-parity-prep7");
    prep7.owner_user_id = Some(ALICE.to_owned());
    prep7.machine_id = "Ovh".to_owned();
    prep7.provider = "claude-code".to_owned();
    prep7.provider_account_id = ACCOUNT_PI.parse().unwrap();
    store.insert_session(&prep7).await.unwrap();

    let mut p7 = fixture_session("sess-parity-p7");
    p7.owner_user_id = Some(ALICE.to_owned());
    p7.machine_id = "Ovh".to_owned();
    p7.provider = "matrix-pi".to_owned();
    p7.provider_account_id = ACCOUNT_PI.parse().unwrap();
    store.insert_session(&p7).await.unwrap();
    let p7_row = store
        .read_shadow_session(ALICE, "sess-parity-p7")
        .await
        .unwrap()
        .unwrap();
    let p7_scope = Scope {
        owner: ALICE.to_owned(),
        session: "sess-parity-p7".to_owned(),
        incarnation: p7_row.incarnation,
        agent_no: 1,
        agent: "agent".to_owned(),
        revision: 1,
        placement: "Ovh".to_owned(),
    };
    let mut snap_floors = floors();
    snap_floors[0].policy.tools = Some(names(&["read", "calls.start"]));
    let snapshot = Snapshot::admit(p7_scope.clone(), BTreeSet::new(), snap_floors).unwrap();
    let (digest, snap_json) = snapshot.encode().unwrap();
    store
        .execute_for_test(
            "UPDATE sessions SET required_policy_schema = 1 WHERE id = 'sess-parity-p7'",
        )
        .await
        .unwrap();
    store
        .execute_for_test(&format!(
            "UPDATE session_agents SET agent_id = 'agent', agent_revision = 1, \
             backend_id = 'pi.anthropic_messages', policy_digest = '{digest}', \
             policy_snapshot = '{}' WHERE session_id = 'sess-parity-p7' AND state = 'active'",
            snap_json.replace('\'', "''")
        ))
        .await
        .unwrap();

    let mut corrupt = fixture_session("sess-parity-corrupt");
    corrupt.owner_user_id = Some(ALICE.to_owned());
    corrupt.machine_id = "Ovh".to_owned();
    corrupt.provider = "matrix-pi".to_owned();
    corrupt.provider_account_id = ACCOUNT_PI.parse().unwrap();
    store.insert_session(&corrupt).await.unwrap();
    let corrupt_row = store
        .read_shadow_session(ALICE, "sess-parity-corrupt")
        .await
        .unwrap()
        .unwrap();
    let p7_corrupt_scope = Scope {
        owner: ALICE.to_owned(),
        session: "sess-parity-corrupt".to_owned(),
        incarnation: corrupt_row.incarnation,
        agent_no: 1,
        agent: "agent".to_owned(),
        revision: 1,
        placement: "Ovh".to_owned(),
    };
    store
        .execute_for_test(
            "UPDATE sessions SET required_policy_schema = 1 WHERE id = 'sess-parity-corrupt'",
        )
        .await
        .unwrap();
    store
        .execute_for_test(&format!(
            "UPDATE session_agents SET agent_id = 'agent', agent_revision = 1, \
             backend_id = 'pi.anthropic_messages', policy_digest = '{}', \
             policy_snapshot = '{{\"corrupt\":true}}' WHERE session_id = 'sess-parity-corrupt' AND state = 'active'",
            "f".repeat(64)
        ))
        .await
        .unwrap();

    let mut ambig = fixture_session("sess-parity-ambig");
    ambig.owner_user_id = Some(ALICE.to_owned());
    ambig.machine_id = "Ovh".to_owned();
    ambig.provider = "legacy-mystery-vendor".to_owned();
    store.insert_session(&ambig).await.unwrap();

    (p7_scope, p7_corrupt_scope)
}

async fn seed_accounts_and_supply(store: &Store) -> Pin {
    let registry = Registry {
        revision: 4,
        accounts: vec![
            Account {
                id: ACCOUNT_PI.parse().unwrap(),
                provider_id: "matrix-pi".to_owned(),
                label: "Primary Pi".to_owned(),
                enabled: true,
                revoking: false,
                identity_fingerprint: None,
                admission_revision: Some(4),
                browser_enabled: false,
                portable_credentials: true,
            },
            Account {
                id: ACCOUNT_DISABLED.parse().unwrap(),
                provider_id: "matrix-pi".to_owned(),
                label: "Disabled Pi".to_owned(),
                enabled: false,
                revoking: false,
                identity_fingerprint: None,
                admission_revision: Some(4),
                browser_enabled: false,
                portable_credentials: true,
            },
            Account {
                id: ACCOUNT_REVOKING.parse().unwrap(),
                provider_id: "matrix-pi".to_owned(),
                label: "Revoking Pi".to_owned(),
                enabled: true,
                revoking: true,
                identity_fingerprint: None,
                admission_revision: Some(4),
                browser_enabled: false,
                portable_credentials: true,
            },
        ],
        defaults: BTreeMap::new(),
    };
    let registry_json = serde_json::to_string(&registry)
        .unwrap()
        .replace('\'', "''");
    store
        .execute_for_test(&format!(
            "INSERT INTO provider_account_registries(owner_user_id, revision, value) \
             VALUES('{ALICE}', 4, '{registry_json}')"
        ))
        .await
        .unwrap();

    let provider_pin = store
        .append_supply(
            ALICE,
            None,
            &Card::Provider {
                provider_key: "anthropic".to_owned(),
                descriptor_digest: "a".repeat(64),
                label: "Anthropic".to_owned(),
                endpoint: "https://api.anthropic.com".to_owned(),
            },
        )
        .await
        .unwrap();
    let model_pin = store
        .append_supply(
            ALICE,
            None,
            &Card::Model {
                canonical_id: "claude-sonnet-4".to_owned(),
                maker: "anthropic".to_owned(),
                lineage: Lineage::Exact,
            },
        )
        .await
        .unwrap();
    let offering_pin = store
        .append_supply(
            ALICE,
            None,
            &Card::Offering {
                provider: provider_pin,
                model: model_pin,
                remote_id: "claude-sonnet-4".to_owned(),
                endpoint: "/v1/messages".to_owned(),
                protocol: Protocol::AnthropicMessages,
                pricing_revision: 1,
                context_window: 200_000,
                data_policy: "standard".to_owned(),
                capabilities: BTreeMap::from([("tools".to_owned(), SupplyEvidence::Verified)]),
                task: Task::Agentic,
            },
        )
        .await
        .unwrap();

    store
        .reserve_pi_dispatch(
            ALICE,
            4,
            ACCOUNT_PI,
            "op-parity-01",
            &"1".repeat(64),
            &"2".repeat(64),
        )
        .await
        .unwrap();

    offering_pin
}

async fn seed_parity_store(store: &Store) -> SeededIds {
    seed_user(store, ALICE).await;
    seed_user(store, BOB).await;
    store
        .execute_for_test(
            "INSERT INTO machines(id, display_name, connection_mode, platform, architecture) \
             VALUES('Ovh', 'Ovh', 'outbound_wss', 'linux', 'x86_64') ON CONFLICT DO NOTHING",
        )
        .await
        .unwrap();
    let (p7_scope, p7_corrupt_scope) = seed_sessions(store).await;
    let offering_pin = seed_accounts_and_supply(store).await;
    SeededIds {
        offering_pin,
        p7_scope,
        p7_corrupt_scope,
    }
}

fn base_capture(
    snapshot: ShadowStoreSnapshot,
    provider: Provider,
    offering_id: &str,
    legacy_decision: Option<Decision>,
) -> ShadowCapture {
    let (candidate, _) = local_root_candidate(provider, HostKind::Ovh);
    let mut cp = call();
    cp.offerings.insert(offering_id.to_owned());
    cp.lineages.insert("claude-sonnet-4".to_owned());
    let mut intent = InvocationIntent {
        expected_p7_scope: None,
        required_tools: Names::new(),
        call_purpose: Some(CallPurpose::Standard),
        workload: Roles::default(),
        scope: candidate.controller.scope().clone(),
        kind: InvocationKind::ImplementationReview,
        root_turn: "turn".into(),
        parent: Some("root".into()),
        agent: "agent".into(),
        route: "route".into(),
        task: "agentic".into(),
        tier: "routine".into(),
        risk: "routine".into(),
        effort: "medium".into(),
        target: "review".into(),
        lineage: "claude-sonnet-4".into(),
        offering: offering_id.to_owned(),
        workspace: "project".into(),
        depth: 1,
        task_rounds: 0,
        root_rounds: 0,
        placement: PlacementScope {
            runtime: Default::default(),
            execution: Default::default(),
            descendants: Default::default(),
        },
        inherited: Roles::default(),
        restrictions: Restrictions {
            provider: Network::default(),
            account: Network::default(),
            workspace: Default::default(),
            inherited: Default::default(),
            environment: None,
        },
        required_mounts: Default::default(),
        data: Names::new(),
        distinct: true,
    };
    intent.scope.operation_id = "op-parity-01".into();
    ShadowCapture {
        now: 10,
        stage: Stage::Placement,
        snapshot,
        call: Revision {
            version: 1,
            revision: 1,
            owner: ALICE.to_owned(),
            value: cp,
        },
        intent,
        candidates: vec![candidate],
        legacy_limits: vec![LegacyLimit {
            pool: "owner".into(),
            window: "day".into(),
            unit: LegacyBudgetUnit::UsdMicros,
            limit: 10_000,
            settled: 1_000,
            held: 500,
            bound: Some(500),
        }],
        extra_budgets: vec![],
        recorded_legacy_policy: None,
        binding: None,
        expected_pi_hold: None,
        require_account: false,
        require_portable_credentials: false,
        require_offering: false,
        authority: Pass,
        ancestry: Pass,
        profiles: Pass,
        approval: Pass,
        prior_non_dispatch: Pass,
        legacy_decision,
    }
}

fn expected_hold(dispatch_digest: String) -> ExpectedPiDispatchHold {
    ExpectedPiDispatchHold {
        operation_id: "op-parity-01".into(),
        effect_id: "effect".into(),
        recipient_digest: "1".repeat(64),
        dispatch_digest,
        revision: 4,
        pricing_revision: 1,
        epoch: 1,
        pool: "pi-pool".into(),
        window: "hour".into(),
        kind: HardKind::UsdMicros,
        limit: 5_000,
        bound: 1_000,
    }
}

async fn evaluate_positive_fixtures(
    store: &Store,
    ids: &SeededIds,
) -> (Vec<(&'static str, ShadowEvaluation)>, ExecutionBinding) {
    let mut results = Vec::new();

    let prep7_snap = store
        .read_shadow_snapshot(&ShadowReadQuery {
            owner_user_id: ALICE.to_owned(),
            session_id: Some("sess-parity-prep7".into()),
            policy_profiles: vec![],
            agent_policy_pin: None,
            account: None,
            offering: None,
            pi_dispatch_operation_id: None,
        })
        .await
        .unwrap();
    let prep7_cap = base_capture(
        prep7_snap,
        Provider::ClaudeCode,
        "offer",
        Some(Decision::Eligible),
    );
    let prep7_eval = evaluate_shadow(prep7_cap);
    assert_eq!(prep7_eval.comparison, Comparison::Agreement);
    assert_eq!(
        prep7_eval.decision.as_ref().unwrap().explain.decision,
        Decision::Eligible
    );
    results.push(("valid_prep7", prep7_eval));

    let p7_snap = store
        .read_shadow_snapshot(&ShadowReadQuery {
            owner_user_id: ALICE.to_owned(),
            session_id: Some("sess-parity-p7".into()),
            policy_profiles: vec![],
            agent_policy_pin: None,
            account: Some((ACCOUNT_PI.into(), 4)),
            offering: Some(ids.offering_pin.clone()),
            pi_dispatch_operation_id: Some("op-parity-01".into()),
        })
        .await
        .unwrap();
    let mut p7_cap = base_capture(
        p7_snap.clone(),
        Provider::MatrixPiAnthropic,
        &ids.offering_pin.id,
        Some(Decision::Eligible),
    );
    p7_cap.require_account = true;
    p7_cap.require_portable_credentials = true;
    p7_cap.require_offering = true;
    p7_cap.expected_pi_hold = Some(expected_hold("2".repeat(64)));
    let placement_plan = evaluate_shadow(p7_cap);
    assert_eq!(placement_plan.comparison, Comparison::Agreement);
    assert_eq!(
        placement_plan.exposure,
        Some(Exposure {
            held: 1_000,
            settled: 0,
            uncertain: true,
        })
    );
    let pinned_binding = placement_plan
        .decision
        .as_ref()
        .unwrap()
        .plan
        .as_ref()
        .unwrap()
        .binding
        .clone();
    results.push(("valid_p7_p9_placement", placement_plan));

    let mut rec_cap = base_capture(
        p7_snap,
        Provider::MatrixPiAnthropic,
        &ids.offering_pin.id,
        Some(Decision::Eligible),
    );
    rec_cap.require_account = true;
    rec_cap.require_offering = true;
    rec_cap.expected_pi_hold = Some(expected_hold("2".repeat(64)));
    rec_cap.intent.kind = InvocationKind::Recovery;
    rec_cap.intent.expected_p7_scope = Some(ids.p7_scope.clone());
    rec_cap.intent.required_tools = names(&["read"]);
    rec_cap.binding = Some(pinned_binding.clone());
    let rec_eval = evaluate_shadow(rec_cap);
    assert_eq!(rec_eval.comparison, Comparison::Agreement);
    assert_eq!(
        rec_eval.decision.as_ref().unwrap().explain.decision,
        Decision::Eligible
    );
    results.push(("valid_p7_recovery", rec_eval));

    (results, pinned_binding)
}

async fn evaluate_negative_fixtures(
    store: &Store,
    ids: &SeededIds,
    pinned_binding: ExecutionBinding,
) -> Vec<(&'static str, ShadowEvaluation)> {
    let mut results = Vec::new();

    let ambig_snap = store
        .read_shadow_snapshot(&ShadowReadQuery {
            owner_user_id: ALICE.to_owned(),
            session_id: Some("sess-parity-ambig".into()),
            policy_profiles: vec![],
            agent_policy_pin: None,
            account: None,
            offering: None,
            pi_dispatch_operation_id: None,
        })
        .await
        .unwrap();
    let ambig_eval = evaluate_shadow(base_capture(
        ambig_snap,
        Provider::ClaudeCode,
        "offer",
        Some(Decision::Eligible),
    ));
    assert_eq!(ambig_eval.comparison, Comparison::Quarantine);
    assert!(matches!(
        ambig_eval.quarantine,
        Some(QuarantineReason::AmbiguousProviderMapping(_))
    ));
    results.push(("ambiguous_legacy_quarantine", ambig_eval));

    let cross_snap = store
        .read_shadow_snapshot(&ShadowReadQuery {
            owner_user_id: BOB.to_owned(),
            session_id: Some("sess-parity-p7".into()),
            policy_profiles: vec![],
            agent_policy_pin: None,
            account: Some((ACCOUNT_PI.into(), 4)),
            offering: Some(ids.offering_pin.clone()),
            pi_dispatch_operation_id: Some("op-parity-01".into()),
        })
        .await
        .unwrap();
    let mut cross_cap = base_capture(
        cross_snap,
        Provider::MatrixPiAnthropic,
        &ids.offering_pin.id,
        Some(Decision::Deny),
    );
    cross_cap.require_account = true;
    cross_cap.require_offering = true;
    let cross_eval = evaluate_shadow(cross_cap);
    assert_eq!(cross_eval.comparison, Comparison::Agreement);
    assert_eq!(
        cross_eval.decision.as_ref().unwrap().explain.decision,
        Decision::Deny
    );
    results.push(("cross_owner_refusal", cross_eval));

    for (label, acct_id, rev) in [
        ("disabled_account", ACCOUNT_DISABLED, 4),
        ("revoking_account", ACCOUNT_REVOKING, 4),
        ("stale_revision", ACCOUNT_PI, 3),
    ] {
        let snap = store
            .read_shadow_snapshot(&ShadowReadQuery {
                owner_user_id: ALICE.to_owned(),
                session_id: None,
                policy_profiles: vec![],
                agent_policy_pin: None,
                account: Some((acct_id.into(), rev)),
                offering: Some(ids.offering_pin.clone()),
                pi_dispatch_operation_id: None,
            })
            .await
            .unwrap();
        let mut cap = base_capture(
            snap,
            Provider::MatrixPiAnthropic,
            &ids.offering_pin.id,
            Some(Decision::Deny),
        );
        cap.require_account = true;
        cap.require_offering = true;
        let eval = evaluate_shadow(cap);
        assert_eq!(eval.comparison, Comparison::Agreement, "{label}");
        assert_eq!(
            eval.decision.as_ref().unwrap().explain.decision,
            Decision::Deny,
            "{label}"
        );
        results.push((label, eval));
    }

    let corrupt_snap = store
        .read_shadow_snapshot(&ShadowReadQuery {
            owner_user_id: ALICE.to_owned(),
            session_id: Some("sess-parity-corrupt".into()),
            policy_profiles: vec![],
            agent_policy_pin: None,
            account: Some((ACCOUNT_PI.into(), 4)),
            offering: Some(ids.offering_pin.clone()),
            pi_dispatch_operation_id: None,
        })
        .await
        .unwrap();
    let mut corrupt_cap = base_capture(
        corrupt_snap,
        Provider::MatrixPiAnthropic,
        &ids.offering_pin.id,
        Some(Decision::Deny),
    );
    corrupt_cap.require_account = true;
    corrupt_cap.require_offering = true;
    corrupt_cap.intent.kind = InvocationKind::Recovery;
    corrupt_cap.intent.expected_p7_scope = Some(ids.p7_corrupt_scope.clone());
    corrupt_cap.binding = Some(pinned_binding);
    let corrupt_eval = evaluate_shadow(corrupt_cap);
    assert_eq!(corrupt_eval.comparison, Comparison::Agreement);
    assert_eq!(
        corrupt_eval.decision.as_ref().unwrap().explain.refusal_code,
        Some(Refusal::Recovery)
    );
    results.push(("corrupted_p7_recovery", corrupt_eval));

    let hold_snap = store
        .read_shadow_snapshot(&ShadowReadQuery {
            owner_user_id: ALICE.to_owned(),
            session_id: None,
            policy_profiles: vec![],
            agent_policy_pin: None,
            account: Some((ACCOUNT_PI.into(), 4)),
            offering: Some(ids.offering_pin.clone()),
            pi_dispatch_operation_id: Some("op-parity-01".into()),
        })
        .await
        .unwrap();
    let mut hold_cap = base_capture(
        hold_snap,
        Provider::MatrixPiAnthropic,
        &ids.offering_pin.id,
        Some(Decision::Deny),
    );
    hold_cap.expected_pi_hold = Some(expected_hold("9".repeat(64)));
    let hold_eval = evaluate_shadow(hold_cap);
    assert_eq!(hold_eval.comparison, Comparison::Agreement);
    assert_eq!(hold_eval.exposure_refusal, Some(Refusal::Binding));
    results.push(("mismatched_pi_hold", hold_eval));

    results
}

async fn evaluate_all_fixtures(
    store: &Store,
    ids: &SeededIds,
) -> Vec<(&'static str, ShadowEvaluation)> {
    let (mut results, pinned_binding) = evaluate_positive_fixtures(store, ids).await;
    results.extend(evaluate_negative_fixtures(store, ids, pinned_binding).await);
    results
}

#[tokio::test]
async fn sqlite_shadow_admission_parity_and_negative_fixtures() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("shadow-parity.sqlite");
    let url = format!("sqlite://{}", db_path.display());
    let artifacts = dir.path().join("artifacts");

    let store = Store::connect(&url, artifacts.clone()).await.unwrap();
    store.migrate().await.unwrap();
    let ids = seed_parity_store(&store).await;
    let first = evaluate_all_fixtures(&store, &ids).await;
    store.close_for_test().await;

    let reopened = Store::connect(&url, artifacts).await.unwrap();
    let second = evaluate_all_fixtures(&reopened, &ids).await;
    assert_eq!(first, second);
    reopened.close_for_test().await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_shadow_admission_copy_parity() {
    let pg_url = test_postgres_url();
    let dir = tempfile::tempdir().unwrap();
    let artifacts = dir.path().join("artifacts");

    let pg_store = Store::connect(&pg_url, artifacts.clone()).await.unwrap();
    pg_store.migrate().await.unwrap();
    let ids = seed_parity_store(&pg_store).await;
    let pg_results = evaluate_all_fixtures(&pg_store, &ids).await;

    let sqlite_url = format!("sqlite://{}", dir.path().join("copied.sqlite").display());
    crate::store::postgres_to_sqlite(&pg_url, &sqlite_url, artifacts.clone())
        .await
        .unwrap();

    let sqlite_store = Store::connect(&sqlite_url, artifacts).await.unwrap();
    let sqlite_results = evaluate_all_fixtures(&sqlite_store, &ids).await;

    assert_eq!(pg_results, sqlite_results);
    sqlite_store.close_for_test().await;
    pg_store.close_for_test().await;
}

#[test]
fn shadow_translator_quarantines_ambiguous_inputs_and_avoids_double_reservation() {
    let empty_snap = ShadowStoreSnapshot {
        owner_user_id: ALICE.to_owned(),
        session: None,
        policy_profiles: vec![],
        agent_policy_profiles: vec![],
        account: None,
        offering: None,
        pi_dispatch_reservation: None,
    };

    // Unknown legacy budget unit -> Quarantine.
    let mut bad_budget = base_capture(
        empty_snap.clone(),
        Provider::ClaudeCode,
        "offer",
        Some(Decision::Eligible),
    );
    bad_budget.legacy_limits.push(LegacyLimit {
        pool: "x".into(),
        window: "day".into(),
        unit: LegacyBudgetUnit::Unknown("mystery_credits".into()),
        limit: 10,
        settled: 0,
        held: 0,
        bound: Some(1),
    });
    let res = evaluate_shadow(bad_budget);
    assert_eq!(res.comparison, Comparison::Quarantine);
    assert_eq!(
        res.quarantine,
        Some(QuarantineReason::AmbiguousLegacyBudget(
            "mystery_credits".into()
        ))
    );

    // Missing legacy decision -> Quarantine.
    let no_legacy = base_capture(empty_snap.clone(), Provider::ClaudeCode, "offer", None);
    let res = evaluate_shadow(no_legacy);
    assert_eq!(res.comparison, Comparison::Quarantine);
    assert_eq!(
        res.quarantine,
        Some(QuarantineReason::MissingLegacyDecision)
    );

    // Explicit legacy disagreement -> Divergence.
    let diverge = base_capture(
        empty_snap.clone(),
        Provider::ClaudeCode,
        "offer",
        Some(Decision::Deny),
    );
    let res = evaluate_shadow(diverge);
    assert_eq!(res.comparison, Comparison::Divergence);

    // Zero double reservation: when legacy_limits already reflects the P9 hold on
    // the same (pool, window, kind), folding the P9 hold does not duplicate it.
    let mut with_hold_snap = empty_snap;
    with_hold_snap.pi_dispatch_reservation = Some(
        crate::store::admission_shadow::PiDispatchReservationShadowRecord {
            owner_user_id: ALICE.to_owned(),
            operation_id: "op-parity-01".into(),
            recipient_digest: "1".repeat(64),
            dispatch_digest: "2".repeat(64),
        },
    );
    let mut no_double = base_capture(
        with_hold_snap,
        Provider::MatrixPiAnthropic,
        "offer",
        Some(Decision::Eligible),
    );
    no_double.expected_pi_hold = Some(expected_hold("2".repeat(64)));
    no_double.legacy_limits = vec![LegacyLimit {
        pool: "pi-pool".into(),
        window: "hour".into(),
        unit: LegacyBudgetUnit::UsdMicros,
        limit: 5_000,
        settled: 0,
        held: 1_000,
        bound: Some(1_000),
    }];
    let res = evaluate_shadow(no_double);
    assert_eq!(res.comparison, Comparison::Agreement);
    let demand = &res.decision.unwrap().plan.unwrap().demand;
    assert_eq!(demand.len(), 1);
    assert_eq!(demand[0].checked_total, 2_000);
}
