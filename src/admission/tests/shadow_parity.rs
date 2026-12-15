use super::*;
use crate::execution_environment::{
    BindingV1, EnvironmentLocation, ExecutionAccess, ExecutionBinding as WireExecutionBinding,
    RecoveryV1, RuntimeLocation, WorkspaceLocation,
};
use crate::matrix_policy_floor::tests::{path_owner_uid, write_local_root_fixture};
use crate::store::Store;
use crate::store::admission_shadow::{
    PiDispatchReservationShadowRecord, ShadowReadQuery, ShadowStoreSnapshot,
};
use crate::store::fixtures::session as fixture_session;
use crate::store::policy_profiles::registry::Resource;
use crate::store::policy_profiles::snapshot::{Scope, Snapshot};
use crate::store::policy_profiles::{EffectivePolicy, Floor, Input};
use crate::store::provider_accounts::{Account, Registry};
use crate::store::supply::{Card, Evidence as SupplyEvidence, Lineage, Pin, Protocol, Task};
use ring::signature::Ed25519KeyPair;
use std::collections::{BTreeMap, BTreeSet};

const ALICE: &str = "0123456789abcdef0123456789abcdef";
const BOB: &str = "fedcba9876543210fedcba9876543210";
const ACCOUNT_PI: &str = "12345678-1234-1234-1234-123456789abc";
const ACCOUNT_LEGACY_PI: &str = "12345678-1234-1234-1234-123456789abd";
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

fn wire_binding_v1(id: &str, runtime_machine: &str, session_id: &str) -> BindingV1 {
    let cwd = format!("/srv/storage/fast0/agent/sessions/{session_id}");
    BindingV1 {
        schema: 1,
        id: id.to_owned(),
        revision: 1,
        runtime: RuntimeLocation {
            machine_id: runtime_machine.to_owned(),
            cwd: cwd.clone(),
        },
        environment: EnvironmentLocation {
            machine_id: "Hawk".to_owned(),
            id: format!("env-{id}"),
            incarnation: format!("inc-{id}"),
            executor_digest: format!("sha256:{}", "a".repeat(64)),
            protocol: 1,
        },
        workspace: WorkspaceLocation {
            id: "matrix".to_owned(),
            worktree_id: session_id.to_owned(),
            source_path: "/home/draven/columbus/projects/matrix".to_owned(),
            cwd,
        },
        access: ExecutionAccess::Project,
        managed: None,
    }
}

fn wire_binding_json(id: &str, runtime_machine: &str, session_id: &str) -> String {
    let binding = wire_binding_v1(id, runtime_machine, session_id);
    binding.validate().unwrap();
    let wrapped = WireExecutionBinding::from_record(serde_json::to_value(&binding).unwrap());
    serde_json::to_string(&wrapped).unwrap()
}

fn wire_recovery_json(id: &str, runtime_machine: &str, session_id: &str) -> String {
    let rec = RecoveryV1 {
        schema: 1,
        phase: "recovering".to_owned(),
        operation_id: "op-rec-01".to_owned(),
        previous: wire_binding_v1(id, runtime_machine, session_id),
    };
    rec.validate().unwrap();
    serde_json::to_string(&rec).unwrap()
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

fn local_root_candidate_for_op(
    provider: Provider,
    kind: HostKind,
    account_id: &str,
    operation_id: &str,
) -> (Candidate, String) {
    let ctrl_dir = tempfile::tempdir().unwrap();
    let mach_dir = tempfile::tempdir().unwrap();
    let (ctrl_paths, mut ctrl_ev) =
        write_local_root_fixture(ctrl_dir.path(), provider, kind, Boundary::Controller);
    let (mach_paths, mut mach_ev) =
        write_local_root_fixture(mach_dir.path(), provider, kind, Boundary::Machine);

    // Controller loads placement.toml while Machine loads machine-floor.toml (distinct
    // file bytes/hashes) yet both resolve to the same machine floor digest in Roots.digest.
    assert_ne!(
        std::fs::read(&ctrl_paths.floor_file).unwrap(),
        std::fs::read(&mach_paths.floor_file).unwrap(),
    );

    for (paths, ev) in [(&ctrl_paths, &mut ctrl_ev), (&mach_paths, &mut mach_ev)] {
        let mut doc: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&paths.manifest).unwrap()).unwrap();
        doc["account"]["owner"] = serde_json::json!(ALICE);
        doc["account"]["account"] = serde_json::json!(account_id);
        std::fs::write(&paths.manifest, serde_json::to_vec(&doc).unwrap()).unwrap();
        ev.scope.identity.owner = ALICE.to_owned();
        ev.scope.identity.account = account_id.to_owned();
        ev.scope.principal = ALICE.to_owned();
        ev.scope.operation_id = operation_id.to_owned();
        ev.custody = ev.scope.identity.clone();
    }

    let ctrl_uid = path_owner_uid(&ctrl_paths.manifest);
    let mach_uid = path_owner_uid(&mach_paths.manifest);
    let ctrl_verifier = Verifier::from_local_root_for_test(&ctrl_paths, ctrl_uid).unwrap();
    let mach_verifier = Verifier::from_local_root_for_test(&mach_paths, mach_uid).unwrap();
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
    assert_eq!(ctrl_proof.digest(), mach_proof.digest());

    let digest = ctrl_proof.digest().to_owned();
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

fn local_root_candidate(
    provider: Provider,
    kind: HostKind,
    account_id: &str,
) -> (Candidate, String) {
    local_root_candidate_for_op(provider, kind, account_id, "op-parity-01")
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

fn canonical_json(v: &serde_json::Value, out: &mut String) {
    match v {
        serde_json::Value::Object(map) => {
            let mut keys: Vec<_> = map.keys().collect();
            keys.sort_unstable_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            out.push('{');
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(k).unwrap());
                out.push(':');
                canonical_json(&map[k], out);
            }
            out.push('}');
        }
        serde_json::Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                canonical_json(item, out);
            }
            out.push(']');
        }
        _ => out.push_str(&serde_json::to_string(v).unwrap()),
    }
}

fn encode_profile_payload(policy: EffectivePolicy) -> (String, String) {
    let val = serde_json::to_value(&(1_i32, Resource::Profile(policy))).unwrap();
    let mut payload = String::new();
    canonical_json(&val, &mut payload);
    let sum = ring::digest::digest(&ring::digest::SHA256, payload.as_bytes());
    let mut digest = String::with_capacity(64);
    for byte in sum.as_ref() {
        use std::fmt::Write as _;
        write!(&mut digest, "{byte:02x}").unwrap();
    }
    (digest, payload)
}

async fn seed_profiles_and_agents(store: &Store) {
    let direct_policy = EffectivePolicy {
        tools: Some(names(&["read", "calls.start"])),
        concurrency: Some(4),
        ..Default::default()
    };
    let (direct_digest, direct_payload) = encode_profile_payload(direct_policy);
    let agent_policy = EffectivePolicy {
        tools: Some(names(&["read", "calls.start"])),
        concurrency: Some(3),
        ..Default::default()
    };
    let (agent_digest, agent_payload) = encode_profile_payload(agent_policy);

    for (id, rev, payload, digest, archived) in [
        (
            "pol-direct",
            1,
            direct_payload.as_str(),
            direct_digest.as_str(),
            "FALSE",
        ),
        (
            "pol-agent",
            1,
            agent_payload.as_str(),
            agent_digest.as_str(),
            "FALSE",
        ),
        (
            "pol-archived",
            1,
            direct_payload.as_str(),
            direct_digest.as_str(),
            "FALSE",
        ),
        (
            "pol-archived",
            2,
            direct_payload.as_str(),
            direct_digest.as_str(),
            "TRUE",
        ),
    ] {
        store
            .execute_for_test(&format!(
                "INSERT INTO policy_profiles(owner_user_id, id, revision, schema_version, payload, digest, archived) \
                 VALUES('{ALICE}', '{id}', {rev}, 1, '{}', '{digest}', {archived})",
                payload.replace('\'', "''")
            ))
            .await
            .unwrap();
    }

    for (agent_id, name, current_rev) in [
        ("agent", "Primary Agent", 2),
        ("other-agent", "Other Agent", 1),
    ] {
        store
            .execute_for_test(&format!(
                "INSERT INTO agents(owner_user_id, id, name, archived, current_revision) \
                 VALUES('{ALICE}', '{agent_id}', '{name}', FALSE, {current_rev})"
            ))
            .await
            .unwrap();
    }
    for (agent_id, rev) in [("agent", 1), ("agent", 2), ("other-agent", 1)] {
        store
            .execute_for_test(&format!(
                "INSERT INTO agent_revisions(owner_user_id, agent_id, revision, schema_version, payload) \
                 VALUES('{ALICE}', '{agent_id}', {rev}, 1, '{{}}')"
            ))
            .await
            .unwrap();
        store
            .execute_for_test(&format!(
                "INSERT INTO agent_policy_profiles(owner_user_id, agent_id, agent_revision, resource_id, resource_revision, constraints) \
                 VALUES('{ALICE}', '{agent_id}', {rev}, 'pol-agent', 1, NULL)"
            ))
            .await
            .unwrap();
    }
}

async fn seed_p7_and_p9_sessions(store: &Store) -> (Scope, Scope) {
    let mut prep7 = fixture_session("sess-parity-prep7");
    prep7.owner_user_id = Some(ALICE.to_owned());
    prep7.machine_id = "Ovh".to_owned();
    prep7.provider = "claude-code".to_owned();
    prep7.provider_account_id = ACCOUNT_PI.parse().unwrap();
    store.insert_session(&prep7).await.unwrap();

    // Real shipped legacy Pi package (matrix-pi-anthropic + matrix-pi.anthropic) with valid BindingV1.
    let mut p7 = fixture_session("sess-parity-p7");
    p7.owner_user_id = Some(ALICE.to_owned());
    p7.machine_id = "Ovh".to_owned();
    p7.provider = "matrix-pi-anthropic".to_owned();
    p7.provider_account_id = ACCOUNT_LEGACY_PI.parse().unwrap();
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
    snap_floors.push(Floor {
        kind: Input::Profile,
        id: "pol-direct".into(),
        revision: 1,
        policy: EffectivePolicy {
            tools: Some(names(&["read", "calls.start"])),
            concurrency: Some(4),
            ..Default::default()
        },
    });
    snap_floors.push(Floor {
        kind: Input::Profile,
        id: "pol-agent".into(),
        revision: 1,
        policy: EffectivePolicy {
            tools: Some(names(&["read", "calls.start"])),
            concurrency: Some(3),
            ..Default::default()
        },
    });
    let snapshot = Snapshot::admit(p7_scope.clone(), BTreeSet::new(), snap_floors).unwrap();
    let (digest, snap_json) = snapshot.encode().unwrap();
    let p7_binding = wire_binding_json("bind-p7", "Ovh", "sess-parity-p7");
    store
        .execute_for_test(&format!(
            "UPDATE sessions SET required_policy_schema = 1, execution_binding = '{}' \
             WHERE id = 'sess-parity-p7'",
            p7_binding.replace('\'', "''")
        ))
        .await
        .unwrap();
    store
        .execute_for_test(&format!(
            "UPDATE session_agents SET agent_id = 'agent', agent_revision = 1, \
             backend_id = 'matrix-pi.anthropic', policy_digest = '{digest}', \
             policy_snapshot = '{}', execution_binding = '{}' \
             WHERE session_id = 'sess-parity-p7' AND state = 'active'",
            snap_json.replace('\'', "''"),
            p7_binding.replace('\'', "''")
        ))
        .await
        .unwrap();

    // Separate P9 session (matrix-pi + pi.anthropic_messages) with valid BindingV1.
    let mut p9 = fixture_session("sess-parity-p9");
    p9.owner_user_id = Some(ALICE.to_owned());
    p9.machine_id = "Ovh".to_owned();
    p9.provider = "matrix-pi".to_owned();
    p9.provider_account_id = ACCOUNT_PI.parse().unwrap();
    store.insert_session(&p9).await.unwrap();
    let p9_binding = wire_binding_json("bind-p9", "Ovh", "sess-parity-p9");
    store
        .execute_for_test(&format!(
            "UPDATE sessions SET required_policy_schema = 1, execution_binding = '{}' \
             WHERE id = 'sess-parity-p9'",
            p9_binding.replace('\'', "''")
        ))
        .await
        .unwrap();
    store
        .execute_for_test(&format!(
            "UPDATE session_agents SET agent_id = 'agent', agent_revision = 1, \
             backend_id = 'pi.anthropic_messages', execution_binding = '{}' \
             WHERE session_id = 'sess-parity-p9' AND state = 'active'",
            p9_binding.replace('\'', "''")
        ))
        .await
        .unwrap();

    // Corrupted P7 snapshot session.
    let mut corrupt = fixture_session("sess-parity-corrupt");
    corrupt.owner_user_id = Some(ALICE.to_owned());
    corrupt.machine_id = "Ovh".to_owned();
    corrupt.provider = "matrix-pi-anthropic".to_owned();
    corrupt.provider_account_id = ACCOUNT_LEGACY_PI.parse().unwrap();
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
             backend_id = 'matrix-pi.anthropic', policy_digest = '{}', \
             policy_snapshot = '{{\"corrupt\":true}}' WHERE session_id = 'sess-parity-corrupt' AND state = 'active'",
            "f".repeat(64)
        ))
        .await
        .unwrap();

    (p7_scope, p7_corrupt_scope)
}

async fn seed_negative_sessions(store: &Store) {
    let mut ambig = fixture_session("sess-parity-ambig");
    ambig.owner_user_id = Some(ALICE.to_owned());
    ambig.machine_id = "Ovh".to_owned();
    ambig.provider = "legacy-mystery-vendor".to_owned();
    store.insert_session(&ambig).await.unwrap();

    let binding_cases = [
        (
            "sess-parity-bind-mismatch",
            wire_binding_json("bind-mm", "Hawk", "sess-parity-bind-mismatch"),
            None,
        ),
        (
            "sess-parity-bind-recovering",
            wire_recovery_json("bind-rec", "Ovh", "sess-parity-bind-recovering"),
            None,
        ),
        (
            "sess-parity-bind-corrupt",
            r#"{"machine_id":"Ovh"}"#.to_owned(),
            None,
        ),
        (
            "sess-parity-bind-agent-diff",
            wire_binding_json("bind-s", "Ovh", "sess-parity-bind-agent-diff"),
            Some(wire_binding_json(
                "bind-a",
                "Ovh",
                "sess-parity-bind-agent-diff",
            )),
        ),
    ];

    for (id, session_binding, agent_binding_override) in binding_cases {
        let mut s = fixture_session(id);
        s.owner_user_id = Some(ALICE.to_owned());
        s.machine_id = "Ovh".to_owned();
        s.provider = "claude-code".to_owned();
        s.provider_account_id = ACCOUNT_PI.parse().unwrap();
        store.insert_session(&s).await.unwrap();
        let agent_binding = agent_binding_override.unwrap_or_else(|| session_binding.clone());
        store
            .execute_for_test(&format!(
                "UPDATE sessions SET execution_binding = '{}' WHERE id = '{id}'",
                session_binding.replace('\'', "''")
            ))
            .await
            .unwrap();
        store
            .execute_for_test(&format!(
                "UPDATE session_agents SET execution_binding = '{}' \
                 WHERE session_id = '{id}' AND state = 'active'",
                agent_binding.replace('\'', "''")
            ))
            .await
            .unwrap();
    }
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
                id: ACCOUNT_LEGACY_PI.parse().unwrap(),
                provider_id: "matrix-pi-anthropic".to_owned(),
                label: "Legacy Pi Anthropic".to_owned(),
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
                serving_hosts: Vec::new(),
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
    for machine in ["Ovh", "Hawk"] {
        store
            .execute_for_test(&format!(
                "INSERT INTO machines(id, display_name, connection_mode, platform, architecture) \
                 VALUES('{machine}', '{machine}', 'outbound_wss', 'linux', 'x86_64') ON CONFLICT DO NOTHING"
            ))
            .await
            .unwrap();
    }
    seed_profiles_and_agents(store).await;
    let (p7_scope, p7_corrupt_scope) = seed_p7_and_p9_sessions(store).await;
    seed_negative_sessions(store).await;
    let offering_pin = seed_accounts_and_supply(store).await;
    SeededIds {
        offering_pin,
        p7_scope,
        p7_corrupt_scope,
    }
}

fn base_capture_for_account(
    snapshot: ShadowStoreSnapshot,
    provider: Provider,
    account_id: &str,
    offering_id: &str,
    legacy_decision: Option<Decision>,
) -> ShadowCapture {
    let (candidate, _) = local_root_candidate(provider, HostKind::Ovh, account_id);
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
            included_operations: BTreeSet::new(),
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

fn base_capture(
    snapshot: ShadowStoreSnapshot,
    provider: Provider,
    offering_id: &str,
    legacy_decision: Option<Decision>,
) -> ShadowCapture {
    base_capture_for_account(snapshot, provider, ACCOUNT_PI, offering_id, legacy_decision)
}

fn empty_snapshot() -> ShadowStoreSnapshot {
    ShadowStoreSnapshot {
        owner_user_id: ALICE.to_owned(),
        requested_session_id: None,
        session: None,
        requested_policy_profiles: vec![],
        policy_profiles: vec![],
        missing_policy_profiles: vec![],
        requested_agent_policy_pin: None,
        agent_policy_profiles: vec![],
        requested_account: None,
        account: None,
        requested_offering: None,
        offering: None,
        requested_pi_dispatch_operation_id: None,
        pi_dispatch_reservation: None,
    }
}

fn concurrency_limit() -> LegacyLimit {
    LegacyLimit {
        pool: "owner".into(),
        window: "active".into(),
        unit: LegacyBudgetUnit::Concurrency,
        limit: 3,
        settled: 0,
        held: 0,
        bound: Some(1),
        included_operations: BTreeSet::new(),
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
) -> (
    Vec<(&'static str, ShadowEvaluation)>,
    ExecutionBinding,
    ExecutionBinding,
) {
    let mut results = Vec::new();

    // 1. Pre-P7 legacy session.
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
    let prep7_eval = evaluate_shadow(base_capture(
        prep7_snap,
        Provider::ClaudeCode,
        "offer",
        Some(Decision::Eligible),
    ));
    assert_eq!(prep7_eval.comparison, Comparison::Agreement);
    assert_eq!(
        prep7_eval.decision.as_ref().unwrap().explain.decision,
        Decision::Eligible
    );
    results.push(("valid_prep7", prep7_eval));

    // 2. Real legacy P7 session (matrix-pi-anthropic + matrix-pi.anthropic) with real
    //    BindingV1, policy_profiles, AND agent_policy_profiles (agent_policy_pin: Some).
    let p7_snap = store
        .read_shadow_snapshot(&ShadowReadQuery {
            owner_user_id: ALICE.to_owned(),
            session_id: Some("sess-parity-p7".into()),
            policy_profiles: vec![("pol-direct".into(), 1)],
            agent_policy_pin: Some(("agent".into(), 1)),
            account: Some((ACCOUNT_LEGACY_PI.into(), 4)),
            offering: None,
            pi_dispatch_operation_id: None,
        })
        .await
        .unwrap();
    assert_eq!(p7_snap.policy_profiles.len(), 1);
    assert_eq!(p7_snap.agent_policy_profiles.len(), 1);
    let mut p7_cap = base_capture_for_account(
        p7_snap.clone(),
        Provider::MatrixPiAnthropic,
        ACCOUNT_LEGACY_PI,
        "offer",
        Some(Decision::Eligible),
    );
    p7_cap.require_account = true;
    p7_cap.require_portable_credentials = true;
    p7_cap.legacy_limits.push(concurrency_limit());
    let p7_plan = evaluate_shadow(p7_cap);
    assert_eq!(p7_plan.comparison, Comparison::Agreement);
    let pinned_binding = p7_plan
        .decision
        .as_ref()
        .unwrap()
        .plan
        .as_ref()
        .unwrap()
        .binding
        .clone();
    results.push(("valid_legacy_p7_with_profiles_and_binding", p7_plan));

    // 3. Real legacy P7 recovery with policy_profiles + agent_policy_profiles.
    let mut rec_cap = base_capture_for_account(
        p7_snap,
        Provider::MatrixPiAnthropic,
        ACCOUNT_LEGACY_PI,
        "offer",
        Some(Decision::Eligible),
    );
    rec_cap.require_account = true;
    rec_cap.legacy_limits.push(concurrency_limit());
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
    results.push(("valid_legacy_p7_recovery", rec_eval));

    // 4. Separate P9 session (matrix-pi + pi.anthropic_messages) with offering & P9 hold
    //    verifying zero double-charging (checked_total == 1_000, not 2_000).
    let p9_snap = store
        .read_shadow_snapshot(&ShadowReadQuery {
            owner_user_id: ALICE.to_owned(),
            session_id: Some("sess-parity-p9".into()),
            policy_profiles: vec![("pol-direct".into(), 1)],
            agent_policy_pin: Some(("agent".into(), 1)),
            account: Some((ACCOUNT_PI.into(), 4)),
            offering: Some(ids.offering_pin.clone()),
            pi_dispatch_operation_id: Some("op-parity-01".into()),
        })
        .await
        .unwrap();
    let mut p9_cap = base_capture(
        p9_snap.clone(),
        Provider::MatrixPiAnthropic,
        &ids.offering_pin.id,
        Some(Decision::Eligible),
    );
    p9_cap.require_account = true;
    p9_cap.require_portable_credentials = true;
    p9_cap.require_offering = true;
    p9_cap.legacy_limits.push(concurrency_limit());
    p9_cap.expected_pi_hold = Some(expected_hold("2".repeat(64)));
    let p9_eval = evaluate_shadow(p9_cap);
    assert_eq!(p9_eval.comparison, Comparison::Agreement);
    assert_eq!(
        p9_eval.exposure,
        Some(Exposure {
            held: 1_000,
            settled: 0,
            uncertain: true,
        })
    );
    let p9_plan = p9_eval.decision.as_ref().unwrap().plan.as_ref().unwrap();
    let pi_demand = p9_plan.demand.iter().find(|d| d.pool == "pi-pool").unwrap();
    assert_eq!(pi_demand.checked_total, 1_000);
    let p9_binding = p9_plan.binding.clone();
    results.push(("valid_p9_placement_with_hold", p9_eval));

    // 5. Stage::Effect succeeds when the requested P9 reservation is present and verified.
    let mut effect_ok = base_capture(
        p9_snap,
        Provider::MatrixPiAnthropic,
        &ids.offering_pin.id,
        Some(Decision::Eligible),
    );
    effect_ok.stage = Stage::Effect;
    effect_ok.binding = Some(p9_binding.clone());
    effect_ok.require_account = true;
    effect_ok.require_offering = true;
    effect_ok.legacy_limits.push(concurrency_limit());
    effect_ok.expected_pi_hold = Some(expected_hold("2".repeat(64)));
    let effect_ok_eval = evaluate_shadow(effect_ok);
    assert_eq!(effect_ok_eval.comparison, Comparison::Agreement);
    assert_eq!(
        effect_ok_eval.decision.as_ref().unwrap().explain.decision,
        Decision::Eligible
    );
    results.push(("stage_effect_verified_reservation", effect_ok_eval));

    (results, pinned_binding, p9_binding)
}

async fn evaluate_identity_and_policy_negatives(
    store: &Store,
    ids: &SeededIds,
) -> Vec<(&'static str, ShadowEvaluation)> {
    let mut results = Vec::new();

    // Ambiguous legacy provider -> Quarantine.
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

    // Cross-owner refusal WITHOUT require_* flags (Finding 4).
    let cross_snap = store
        .read_shadow_snapshot(&ShadowReadQuery {
            owner_user_id: BOB.to_owned(),
            session_id: Some("sess-parity-p9".into()),
            policy_profiles: vec![],
            agent_policy_pin: None,
            account: Some((ACCOUNT_PI.into(), 4)),
            offering: Some(ids.offering_pin.clone()),
            pi_dispatch_operation_id: Some("op-parity-01".into()),
        })
        .await
        .unwrap();
    let cross_cap = base_capture(
        cross_snap,
        Provider::MatrixPiAnthropic,
        &ids.offering_pin.id,
        Some(Decision::Deny),
    );
    let cross_eval = evaluate_shadow(cross_cap);
    assert_eq!(cross_eval.comparison, Comparison::Agreement);
    assert_eq!(
        cross_eval.decision.as_ref().unwrap().explain.decision,
        Decision::Deny
    );
    results.push(("cross_owner_refusal_no_require_flags", cross_eval));

    // Wrong-account refusal: snapshot has ACCOUNT_LEGACY_PI while intent binds ACCOUNT_PI (Finding 4).
    let wrong_acct_snap = store
        .read_shadow_snapshot(&ShadowReadQuery {
            owner_user_id: ALICE.to_owned(),
            session_id: None,
            policy_profiles: vec![],
            agent_policy_pin: None,
            account: Some((ACCOUNT_LEGACY_PI.into(), 4)),
            offering: None,
            pi_dispatch_operation_id: None,
        })
        .await
        .unwrap();
    let wrong_acct_eval = evaluate_shadow(base_capture(
        wrong_acct_snap,
        Provider::MatrixPiAnthropic,
        "offer",
        Some(Decision::Deny),
    ));
    assert_eq!(wrong_acct_eval.comparison, Comparison::Agreement);
    assert_eq!(
        wrong_acct_eval
            .decision
            .as_ref()
            .unwrap()
            .explain
            .refusal_code,
        Some(Refusal::Context)
    );
    results.push(("wrong_account_refusal", wrong_acct_eval));

    // Disabled / revoking / stale account refusals.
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
        let mut cap = base_capture_for_account(
            snap,
            Provider::MatrixPiAnthropic,
            acct_id,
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

    // Archived policy profile head & missing requested pin (Finding 5).
    for (label, pin) in [
        ("archived_policy_profile_head", ("pol-archived", 1_i64)),
        ("missing_policy_profile_pin", ("pol-missing", 7_i64)),
    ] {
        let snap = store
            .read_shadow_snapshot(&ShadowReadQuery {
                owner_user_id: ALICE.to_owned(),
                session_id: None,
                policy_profiles: vec![(pin.0.to_owned(), pin.1)],
                agent_policy_pin: None,
                account: None,
                offering: None,
                pi_dispatch_operation_id: None,
            })
            .await
            .unwrap();
        let eval = evaluate_shadow(base_capture(
            snap,
            Provider::ClaudeCode,
            "offer",
            Some(Decision::Deny),
        ));
        assert_eq!(eval.comparison, Comparison::Agreement, "{label}");
        assert_eq!(
            eval.decision.as_ref().unwrap().explain.refusal_code,
            Some(Refusal::Policy),
            "{label}"
        );
        results.push((label, eval));
    }

    // Missing requested agent_policy_pin revision & mismatched intent/session agent pin (R2 Finding 2).
    for (label, session_id, agent_pin, expect_rows) in [
        (
            "missing_agent_policy_revision",
            None,
            ("agent", 99_i64),
            false,
        ),
        (
            "mismatched_agent_policy_pin_intent",
            None,
            ("other-agent", 1_i64),
            true,
        ),
        (
            "mismatched_agent_policy_pin_session",
            Some("sess-parity-p7"),
            ("agent", 2_i64),
            true,
        ),
    ] {
        let snap = store
            .read_shadow_snapshot(&ShadowReadQuery {
                owner_user_id: ALICE.to_owned(),
                session_id: session_id.map(str::to_owned),
                policy_profiles: vec![],
                agent_policy_pin: Some((agent_pin.0.to_owned(), agent_pin.1)),
                account: session_id.map(|_| (ACCOUNT_LEGACY_PI.into(), 4)),
                offering: None,
                pi_dispatch_operation_id: None,
            })
            .await
            .unwrap();
        assert_eq!(
            !snap.agent_policy_profiles.is_empty(),
            expect_rows,
            "{label}"
        );
        let eval = evaluate_shadow(if session_id.is_some() {
            let mut cap = base_capture_for_account(
                snap,
                Provider::MatrixPiAnthropic,
                ACCOUNT_LEGACY_PI,
                "offer",
                Some(Decision::Deny),
            );
            cap.legacy_limits.push(concurrency_limit());
            cap
        } else {
            let mut cap = base_capture(snap, Provider::ClaudeCode, "offer", Some(Decision::Deny));
            cap.legacy_limits.push(concurrency_limit());
            cap
        });
        assert_eq!(eval.comparison, Comparison::Agreement, "{label}");
        assert_eq!(
            eval.decision.as_ref().unwrap().explain.refusal_code,
            Some(Refusal::Policy),
            "{label}"
        );
        results.push((label, eval));
    }

    results
}

async fn evaluate_recovery_and_binding_negatives(
    store: &Store,
    ids: &SeededIds,
    pinned_binding: ExecutionBinding,
    p9_binding: ExecutionBinding,
) -> Vec<(&'static str, ShadowEvaluation)> {
    let mut results = Vec::new();

    // Corrupted P7 recovery snapshot -> Refusal::Recovery.
    let corrupt_snap = store
        .read_shadow_snapshot(&ShadowReadQuery {
            owner_user_id: ALICE.to_owned(),
            session_id: Some("sess-parity-corrupt".into()),
            policy_profiles: vec![],
            agent_policy_pin: None,
            account: Some((ACCOUNT_LEGACY_PI.into(), 4)),
            offering: None,
            pi_dispatch_operation_id: None,
        })
        .await
        .unwrap();
    let mut corrupt_cap = base_capture_for_account(
        corrupt_snap,
        Provider::MatrixPiAnthropic,
        ACCOUNT_LEGACY_PI,
        "offer",
        Some(Decision::Deny),
    );
    corrupt_cap.require_account = true;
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

    // Mismatched P9 dispatch hold digest -> Refusal::Binding.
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

    // Stage::Effect with requested operation_id having no matching reservation row -> Refusal::Binding (R2 Finding 3).
    let absent_hold_snap = store
        .read_shadow_snapshot(&ShadowReadQuery {
            owner_user_id: ALICE.to_owned(),
            session_id: Some("sess-parity-p9".into()),
            policy_profiles: vec![("pol-direct".into(), 1)],
            agent_policy_pin: Some(("agent".into(), 1)),
            account: Some((ACCOUNT_PI.into(), 4)),
            offering: Some(ids.offering_pin.clone()),
            pi_dispatch_operation_id: Some("op-missing-hold".into()),
        })
        .await
        .unwrap();
    assert!(absent_hold_snap.pi_dispatch_reservation.is_none());
    let (effect_cand, _) = local_root_candidate_for_op(
        Provider::MatrixPiAnthropic,
        HostKind::Ovh,
        ACCOUNT_PI,
        "op-missing-hold",
    );
    let mut absent_effect = base_capture(
        absent_hold_snap,
        Provider::MatrixPiAnthropic,
        &ids.offering_pin.id,
        Some(Decision::Deny),
    );
    absent_effect.stage = Stage::Effect;
    absent_effect.binding = Some(p9_binding);
    absent_effect.intent.scope = effect_cand.controller.scope().clone();
    absent_effect.candidates = vec![effect_cand];
    absent_effect.require_account = true;
    absent_effect.require_offering = true;
    absent_effect.legacy_limits.push(concurrency_limit());
    absent_effect.expected_pi_hold = None;
    let absent_effect_eval = evaluate_shadow(absent_effect);
    assert_eq!(absent_effect_eval.comparison, Comparison::Agreement);
    assert_eq!(
        absent_effect_eval
            .decision
            .as_ref()
            .unwrap()
            .explain
            .refusal_code,
        Some(Refusal::Binding)
    );
    results.push((
        "stage_effect_absent_requested_reservation",
        absent_effect_eval,
    ));

    // Typed wire ExecutionBinding negative fixtures (Finding 6).
    for (label, session_id) in [
        ("binding_runtime_mismatch", "sess-parity-bind-mismatch"),
        ("binding_recovering", "sess-parity-bind-recovering"),
        ("binding_undecodable", "sess-parity-bind-corrupt"),
        (
            "binding_session_agent_disagree",
            "sess-parity-bind-agent-diff",
        ),
    ] {
        let snap = store
            .read_shadow_snapshot(&ShadowReadQuery {
                owner_user_id: ALICE.to_owned(),
                session_id: Some(session_id.to_owned()),
                policy_profiles: vec![],
                agent_policy_pin: None,
                account: None,
                offering: None,
                pi_dispatch_operation_id: None,
            })
            .await
            .unwrap();
        let eval = evaluate_shadow(base_capture(
            snap,
            Provider::ClaudeCode,
            "offer",
            Some(Decision::Eligible),
        ));
        assert_eq!(eval.comparison, Comparison::Quarantine, "{label}");
        assert_eq!(
            eval.quarantine,
            Some(QuarantineReason::AmbiguousExecutionBinding),
            "{label}"
        );
        results.push((label, eval));
    }

    results
}

async fn evaluate_all_fixtures(
    store: &Store,
    ids: &SeededIds,
) -> Vec<(&'static str, ShadowEvaluation)> {
    let (mut results, pinned_binding, p9_binding) = evaluate_positive_fixtures(store, ids).await;
    results.extend(evaluate_identity_and_policy_negatives(store, ids).await);
    results.extend(
        evaluate_recovery_and_binding_negatives(store, ids, pinned_binding, p9_binding).await,
    );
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
    let empty_snap = empty_snapshot();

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
        included_operations: BTreeSet::new(),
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
    let res = evaluate_shadow(base_capture(
        empty_snap.clone(),
        Provider::ClaudeCode,
        "offer",
        None,
    ));
    assert_eq!(res.comparison, Comparison::Quarantine);
    assert_eq!(
        res.quarantine,
        Some(QuarantineReason::MissingLegacyDecision)
    );

    // Explicit legacy disagreement -> Divergence.
    let res = evaluate_shadow(base_capture(
        empty_snap.clone(),
        Provider::ClaudeCode,
        "offer",
        Some(Decision::Deny),
    ));
    assert_eq!(res.comparison, Comparison::Divergence);

    // Finding 2: P9 hold with NO matching legacy limit -> single charge (1_000, NOT 2_000).
    let mut with_hold_snap = empty_snap;
    with_hold_snap.pi_dispatch_reservation = Some(PiDispatchReservationShadowRecord {
        owner_user_id: ALICE.to_owned(),
        operation_id: "op-parity-01".into(),
        recipient_digest: "1".repeat(64),
        dispatch_digest: "2".repeat(64),
    });
    let mut single_charge = base_capture(
        with_hold_snap.clone(),
        Provider::MatrixPiAnthropic,
        "offer",
        Some(Decision::Eligible),
    );
    single_charge.legacy_limits.clear();
    single_charge.expected_pi_hold = Some(expected_hold("2".repeat(64)));
    let res = evaluate_shadow(single_charge);
    assert_eq!(res.comparison, Comparison::Agreement);
    let demand = &res.decision.unwrap().plan.unwrap().demand;
    assert_eq!(demand.len(), 1);
    assert_eq!(demand[0].checked_total, 1_000);

    // Finding 2: P9 hold WITH matching legacy limit explicitly declaring op-parity-01 included:
    // held = 1_500 (500 other ops + 1_000 this op) -> checked_total == 1_500, zero double charge.
    let mut merged = base_capture(
        with_hold_snap.clone(),
        Provider::MatrixPiAnthropic,
        "offer",
        Some(Decision::Eligible),
    );
    merged.expected_pi_hold = Some(expected_hold("2".repeat(64)));
    merged.legacy_limits = vec![LegacyLimit {
        pool: "pi-pool".into(),
        window: "hour".into(),
        unit: LegacyBudgetUnit::UsdMicros,
        limit: 5_000,
        settled: 0,
        held: 1_500,
        bound: Some(1_000),
        included_operations: BTreeSet::from(["op-parity-01".into()]),
    }];
    let res = evaluate_shadow(merged);
    assert_eq!(res.comparison, Comparison::Agreement);
    let demand = &res.decision.unwrap().plan.unwrap().demand;
    assert_eq!(demand.len(), 1);
    assert_eq!(demand[0].checked_total, 1_500);

    // Finding 2: P9 hold WITH matching legacy limit having held > 0 but WITHOUT inclusion proof
    // -> Quarantine rather than guessing.
    let mut unproven = base_capture(
        with_hold_snap,
        Provider::MatrixPiAnthropic,
        "offer",
        Some(Decision::Eligible),
    );
    unproven.expected_pi_hold = Some(expected_hold("2".repeat(64)));
    unproven.legacy_limits = vec![LegacyLimit {
        pool: "pi-pool".into(),
        window: "hour".into(),
        unit: LegacyBudgetUnit::UsdMicros,
        limit: 5_000,
        settled: 0,
        held: 1_000,
        bound: Some(1_000),
        included_operations: BTreeSet::new(),
    }];
    let res = evaluate_shadow(unproven);
    assert_eq!(res.comparison, Comparison::Quarantine);
    assert!(matches!(
        res.quarantine,
        Some(QuarantineReason::AmbiguousLegacyBudget(_))
    ));
}

#[tokio::test]
async fn shadow_translator_supply_intent_and_operation_identity_mismatches() {
    let dir = tempfile::tempdir().unwrap();
    let url = format!(
        "sqlite://{}",
        dir.path().join("supply-mismatch.sqlite").display()
    );
    let store = Store::connect(&url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let ids = seed_parity_store(&store).await;
    let snap = store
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

    // Finding 3: mismatched offering / task / lineage must Quarantine, never overwrite intent.
    for (field, mutate) in [
        (
            "offering",
            Box::new(|c: &mut ShadowCapture| c.intent.offering = "other-offering".into())
                as Box<dyn FnOnce(&mut ShadowCapture)>,
        ),
        (
            "task",
            Box::new(|c: &mut ShadowCapture| c.intent.task = "completion".into()),
        ),
        (
            "lineage",
            Box::new(|c: &mut ShadowCapture| c.intent.lineage = "other-model".into()),
        ),
    ] {
        let mut cap = base_capture(
            snap.clone(),
            Provider::MatrixPiAnthropic,
            &ids.offering_pin.id,
            Some(Decision::Eligible),
        );
        cap.expected_pi_hold = Some(expected_hold("2".repeat(64)));
        mutate(&mut cap);
        let res = evaluate_shadow(cap);
        assert_eq!(res.comparison, Comparison::Quarantine, "{field}");
        assert_eq!(
            res.quarantine,
            Some(QuarantineReason::MismatchedSupplyIntent(field)),
            "{field}"
        );
    }

    // Finding 4: mismatched expected_pi_hold.operation_id -> Quarantine.
    let mut bad_op = base_capture(
        snap.clone(),
        Provider::MatrixPiAnthropic,
        &ids.offering_pin.id,
        Some(Decision::Eligible),
    );
    let mut hold = expected_hold("2".repeat(64));
    hold.operation_id = "op-other-99".into();
    bad_op.expected_pi_hold = Some(hold);
    let res = evaluate_shadow(bad_op);
    assert_eq!(res.comparison, Comparison::Quarantine);
    assert_eq!(
        res.quarantine,
        Some(QuarantineReason::MismatchedOperationIdentity)
    );

    // Finding 4: mismatched expected_pi_hold.pricing_revision -> Quarantine.
    let mut bad_price = base_capture(
        snap,
        Provider::MatrixPiAnthropic,
        &ids.offering_pin.id,
        Some(Decision::Eligible),
    );
    let mut hold = expected_hold("2".repeat(64));
    hold.pricing_revision = 99;
    bad_price.expected_pi_hold = Some(hold);
    let res = evaluate_shadow(bad_price);
    assert_eq!(res.comparison, Comparison::Quarantine);
    assert_eq!(
        res.quarantine,
        Some(QuarantineReason::MismatchedOperationIdentity)
    );

    store.close_for_test().await;
}

#[test]
fn shadow_translator_maps_shipped_legacy_pi_and_rejects_contradictory_backends() {
    // Finding 7: shipped legacy Pi packages & non-Pi providers map cleanly with exact backends.
    for (provider, backend, expected) in [
        (
            "matrix-pi-anthropic",
            Some("matrix-pi.anthropic"),
            (Provider::MatrixPiAnthropic, Runtime::Pi),
        ),
        (
            "matrix-pi-openai",
            Some("matrix-pi.openai"),
            (Provider::Ordinary, Runtime::Pi),
        ),
        (
            "matrix-pi-deepseek",
            Some("matrix-pi.deepseek"),
            (Provider::Ordinary, Runtime::Pi),
        ),
        (
            "matrix-pi-gemini",
            Some("matrix-pi.google"),
            (Provider::Ordinary, Runtime::Pi),
        ),
        (
            "matrix-pi",
            Some("pi.google_ai_ultra"),
            (Provider::PiGoogleAiUltra, Runtime::Pi),
        ),
        (
            "claude-code",
            Some("claude-code.anthropic"),
            (Provider::ClaudeCode, Runtime::Claude),
        ),
        (
            "codex",
            Some("codex.openai"),
            (Provider::Ordinary, Runtime::Native),
        ),
        (
            "antigravity",
            Some("antigravity.google"),
            (Provider::Antigravity, Runtime::Antigravity),
        ),
    ] {
        assert_eq!(
            map_legacy_provider(provider, backend, None),
            Ok(expected),
            "{provider}/{backend:?}"
        );
    }

    // Contradictory (provider, backend_id) pairs quarantine for BOTH Pi and non-Pi providers.
    for (provider, bad_backend) in [
        ("matrix-pi-anthropic", "matrix-pi.openai"),
        ("matrix-pi-gemini", "matrix-pi.deepseek"),
        ("claude-code", "codex.openai"),
        ("codex", "claude-code.anthropic"),
        ("matrix-pi", "matrix-pi.anthropic"),
    ] {
        assert!(
            matches!(
                map_legacy_provider(provider, Some(bad_backend), None),
                Err(QuarantineReason::AmbiguousProviderMapping(_))
            ),
            "expected quarantine for {provider}/{bad_backend}"
        );
    }
}

#[tokio::test]
async fn shadow_recovery_is_invariant_to_candidate_order() {
    // Finding 10: two candidates with different floors must yield the exact same
    // recovery decision regardless of order [bad, good] vs [good, bad].
    let dir = tempfile::tempdir().unwrap();
    let url = format!(
        "sqlite://{}",
        dir.path().join("recovery-order.sqlite").display()
    );
    let store = Store::connect(&url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let ids = seed_parity_store(&store).await;
    let p7_snap = store
        .read_shadow_snapshot(&ShadowReadQuery {
            owner_user_id: ALICE.to_owned(),
            session_id: Some("sess-parity-p7".into()),
            policy_profiles: vec![("pol-direct".into(), 1)],
            agent_policy_pin: Some(("agent".into(), 1)),
            account: Some((ACCOUNT_LEGACY_PI.into(), 4)),
            offering: None,
            pi_dispatch_operation_id: None,
        })
        .await
        .unwrap();

    // First obtain a valid pinned binding on Ovh.
    let mut place = base_capture_for_account(
        p7_snap.clone(),
        Provider::MatrixPiAnthropic,
        ACCOUNT_LEGACY_PI,
        "offer",
        Some(Decision::Eligible),
    );
    place.require_account = true;
    place.legacy_limits.push(concurrency_limit());
    let pinned_binding = evaluate_shadow(place)
        .decision
        .unwrap()
        .plan
        .unwrap()
        .binding;

    let make_good = || {
        local_root_candidate(
            Provider::MatrixPiAnthropic,
            HostKind::Ovh,
            ACCOUNT_LEGACY_PI,
        )
        .0
    };
    let make_bad = || {
        let (mut bad_cand, _) = local_root_candidate(
            Provider::MatrixPiAnthropic,
            HostKind::Ovh,
            ACCOUNT_LEGACY_PI,
        );
        // Give bad_cand a narrower floor that denies required tool "read" so RecoveryContext
        // / relaunch rejects bad_cand while good_cand succeeds.
        bad_cand.floors[0].policy.denials.insert("read".into());
        bad_cand
    };

    let run = |cands: Vec<Candidate>| {
        let mut cap = base_capture_for_account(
            p7_snap.clone(),
            Provider::MatrixPiAnthropic,
            ACCOUNT_LEGACY_PI,
            "offer",
            Some(Decision::Eligible),
        );
        cap.require_account = true;
        cap.legacy_limits.push(concurrency_limit());
        cap.candidates = cands;
        cap.intent.kind = InvocationKind::Recovery;
        cap.intent.expected_p7_scope = Some(ids.p7_scope.clone());
        cap.intent.required_tools = names(&["read"]);
        cap.binding = Some(pinned_binding.clone());
        evaluate_shadow(cap)
    };

    let bad_first = run(vec![make_bad(), make_good()]);
    let good_first = run(vec![make_good(), make_bad()]);
    assert_eq!(bad_first.comparison, Comparison::Agreement);
    assert_eq!(
        bad_first.decision.as_ref().unwrap().explain.decision,
        Decision::Eligible
    );
    assert_eq!(bad_first, good_first);

    store.close_for_test().await;
}
