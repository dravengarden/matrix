//! Controller floor conformance. Device custody remains a P3 characterization.
//! These checks exercise admission only. They never start a worker or use credentials.
use crate::core::Hub;
use crate::project_placement::RuntimeRestrictions;
use crate::provider_account::MACHINE_PINNED_CUSTODY_PROVIDERS;
use crate::runtime_router::RuntimeRouter;
use crate::supervisor::Supervisor;
use std::sync::Arc;

const MACHINES: [&str; 5] = ["ovh", "hawk", "falcon", "local", "new-enrollment"];

fn controller(pins: &[&str]) -> Supervisor {
    let bindings = pins
        .iter()
        .map(|id| format!("{id}=ovh"))
        .collect::<Vec<_>>();
    Supervisor::new(
        Hub::new(),
        std::path::PathBuf::new(),
        0,
        RuntimeRouter::new(),
    )
    .with_runtime_restrictions(Arc::new(RuntimeRestrictions::parse(&bindings).unwrap()))
}

#[test]
fn current_pins_cover_runtime_requests_and_delivery() {
    let providers = ["claude-code", "matrix-pi-anthropic", "antigravity"];
    let pinned = controller(&providers);
    let missing = controller(&[]);
    for machine in MACHINES {
        for id in providers {
            let expected = machine == "ovh";
            assert_eq!(
                pinned.runtime_allowed(id, machine),
                expected,
                "{id}/{machine}"
            );
            assert_eq!(pinned.vendor_request_allowed(id, machine), expected);
            assert_eq!(pinned.credential_delivery_allowed(id, machine), expected);
            assert!(!missing.vendor_request_allowed(id, machine));
            assert!(!missing.credential_delivery_allowed(id, machine));
        }
        assert!(!pinned.runtime_allowed("claude-deepseek", machine));
        assert!(!pinned.runtime_allowed("matrix-pi-gemini", machine));
        assert!(!pinned.credential_apply_allowed("matrix-pi-anthropic", machine, None));
    }
}

#[test]
fn g1_floor_manifests_require_ipv4() {
    for (manifest, expected) in [
        (
            include_str!("../plugins/claude-code/provider.json"),
            Some("ipv4_only_v1"),
        ),
        (
            include_str!("../plugins/matrix-pi-anthropic/provider.json"),
            Some("ipv4_only_v1"),
        ),
        (
            include_str!("../plugins/antigravity/provider.json"),
            Some("ipv4_only_v1"),
        ),
        (
            include_str!("../plugins/matrix-pi-gemini/provider.json"),
            Some("ipv4_only_v1"),
        ),
    ] {
        let plugin: serde_json::Value = serde_json::from_str(manifest).unwrap();
        // P3 must also test effective child confinement with an omitted declaration.
        assert_eq!(
            plugin["runtime"]["network"].as_str(),
            expected,
            "{}",
            plugin["id"]
        );
    }
}

#[test]
fn g2_device_custody_only_covers_pi() {
    // P3 must deny even with a permissive Device on a host denying Anthropic.
    assert_eq!(MACHINE_PINNED_CUSTODY_PROVIDERS, &["matrix-pi-anthropic"]);
    assert_eq!(
        crate::config::schema::AUTH_PINNED_CUSTODY_ALLOWED.scope,
        crate::config::Scope::Device
    );
}

#[test]
fn g3_aliases_require_pins_and_unmapped_backends_are_denied() {
    let pinned = controller(&["claude-code", "matrix-pi-anthropic"]);
    let fixture = serde_json::json!({
        "runtime": "fixture", "backend_id": "fixture.anthropic",
        "vendor": "anthropic", "credential_schema": "anthropic-api-key-v1"
    });
    let backend = fixture["backend_id"].as_str().unwrap();
    for machine in MACHINES {
        assert!(!pinned.vendor_request_allowed(backend, machine));
        assert!(!pinned.credential_delivery_allowed(backend, machine));
        for alias in [
            "claude-code.anthropic",
            "claude-code.anthropic.subscription",
        ] {
            assert_eq!(
                pinned.vendor_request_allowed(alias, machine),
                machine == "ovh"
            );
            // Direct predicate only. This does not prove a reachable alias delivery.
            assert_eq!(
                pinned.credential_delivery_allowed(alias, machine),
                machine == "ovh"
            );
            assert_eq!(
                pinned.credential_apply_allowed(alias, machine, None),
                machine == "ovh"
            );
        }
    }
}

#[test]
fn pi_only_admits_the_signed_api_key_contract() {
    let source: cowboy_provider_sdk::StandardProviderSource =
        serde_json::from_str(include_str!("../plugins/matrix-pi-anthropic/provider.json")).unwrap();
    let mut manifest = source.compile().unwrap();
    use crate::project_placement::validate_signed_floor;
    validate_signed_floor(&manifest).unwrap();
    let pinned = controller(&["matrix-pi-anthropic"]);
    assert!(!pinned.credential_apply_allowed("matrix-pi.anthropic", "ovh", None));
    assert!(pinned.credential_apply_allowed(
        "matrix-pi.anthropic",
        "ovh",
        Some(crate::machine_protocol::PINNED_CUSTODY_PROTOCOL_VERSION)
    ));
    for schema in [
        "anthropic-oauth-v1",
        "anthropic-oauth-v99",
        "claude-code-auth-v1",
        "anthropic.subscription",
        "unknown",
        "anthropic-api-key-v2",
    ] {
        manifest.authentication.portable_schema = schema.into();
        assert!(validate_signed_floor(&manifest).is_err());
        for machine in MACHINES {
            let selector = format!("matrix-pi.anthropic.{schema}");
            assert!(!pinned.runtime_allowed(&selector, machine));
            assert!(!pinned.credential_delivery_allowed(&selector, machine));
        }
    }
}

#[test]
fn p0_callsite_audit_p10_dual_guard_freeze_and_egress_enforcement() {
    use crate::admission::{
        ControllerGateDecision, EgressEvidenceTracker, EgressInvalidationReason, EgressVendor,
        P10_CAP_CREDENTIAL, P10_CAP_DELIVER, P10_CAP_LAUNCH, P10_SCOPE_GLOBAL,
        evaluate_controller_gate,
    };
    use crate::machine_auth::MachineIdentity;
    use crate::matrix_policy_floor::{
        Boundary, Condition, DualGuardGate, EnforcementDenial, EnforcementMode, Evidence, HostKind,
        MachineGate, MachineLocalStatus, Option2AContext, Provider,
        tests::{fixture, verified},
    };
    use ring::signature::Ed25519KeyPair;
    let sign_evidence = |e: &Evidence| -> (Vec<u8>, Vec<u8>) {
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
    };
    use crate::project_placement::Operation as PlacementOp;

    let providers = [
        "claude-code",
        "claude-code.anthropic",
        "claude-code.anthropic.subscription",
        "matrix-pi-anthropic",
        "matrix-pi.anthropic",
    ];
    let pinned = controller(&["claude-code", "matrix-pi-anthropic", "antigravity"]);

    // 1. DefaultOff preserves exact existing Guard A/B behavior across all P0 paths.
    for machine in MACHINES {
        for id in providers {
            let expected = machine == "ovh";
            assert_eq!(pinned.runtime_allowed(id, machine), expected);
            assert_eq!(pinned.vendor_request_allowed(id, machine), expected);
            assert_eq!(pinned.credential_delivery_allowed(id, machine), expected);
        }
    }
    assert!(pinned.p10_gate().audit_snapshot().default_off_observations > 0);

    // 2. Persisted freeze on launch/deliver/credential fails closed even on OVH.
    pinned.p10_gate().set_capability_state(
        P10_SCOPE_GLOBAL,
        P10_CAP_LAUNCH,
        true,
        EnforcementMode::DefaultOff,
    );
    pinned.p10_gate().set_capability_state(
        P10_SCOPE_GLOBAL,
        P10_CAP_CREDENTIAL,
        true,
        EnforcementMode::DefaultOff,
    );
    pinned.p10_gate().set_capability_state(
        P10_SCOPE_GLOBAL,
        P10_CAP_DELIVER,
        true,
        EnforcementMode::DefaultOff,
    );
    for id in providers {
        assert!(
            !pinned.runtime_allowed(id, "ovh"),
            "freeze must block launch for {id}"
        );
        assert!(
            !pinned.vendor_request_allowed(id, "ovh"),
            "freeze must block vendor request for {id}"
        );
        assert!(
            !pinned.credential_delivery_allowed(id, "ovh"),
            "freeze must block delivery for {id}"
        );
        assert!(!pinned.credential_apply_allowed(
            id,
            "ovh",
            Some(crate::machine_protocol::PINNED_CUSTODY_PROTOCOL_VERSION)
        ));
        assert_eq!(
            pinned.evaluate_p10_operation(id, "ovh", PlacementOp::Runtime, P10_CAP_DELIVER),
            ControllerGateDecision::Denied(EnforcementDenial::Frozen)
        );
    }

    // 3. Active P10 mode without fresh authenticated egress evidence fails closed even on OVH.
    pinned.p10_gate().reset();
    pinned.p10_gate().set_capability_state(
        P10_SCOPE_GLOBAL,
        P10_CAP_LAUNCH,
        false,
        EnforcementMode::Active,
    );
    for id in providers {
        assert!(
            !pinned.runtime_allowed(id, "ovh"),
            "active P10 without fresh egress evidence must deny {id} on ovh"
        );
    }
    // Ordinary non-Anthropic/non-Google provider remains permitted in Active mode.
    assert!(pinned.runtime_allowed("codex", "hawk"));

    // 4. Authenticated egress_facts on Hawk claiming anthropic=true STILL fails Controller Guard A
    //    and fails MachineGate independent local floor even with forged Controller allow.
    let dir = tempfile::tempdir().unwrap();
    let hawk_id = MachineIdentity::load_or_create(dir.path()).unwrap();
    let tracker = EgressEvidenceTracker::new();
    tracker
        .register_connection("hawk", "ep-1", hawk_id.public_key(), 1)
        .unwrap();
    tracker
        .issue_challenge("hawk", "ep-1", "nonce-hawk-1", 10)
        .unwrap();
    let facts = serde_json::json!({
        "authorized": { "anthropic": true, "google": true },
        "ipv4_egress": "192.168.1.10",
        "global_ipv6_route": false,
        "floor_file_digest": "b".repeat(64),
        "confinement_capable": true,
        "boot_id": uuid::Uuid::new_v4().to_string(),
        "observed_at_ms": 10_000i64,
    });
    let proof =
        serde_json::to_vec(&("matrix.egress_facts.v1:", "ep-1", "nonce-hawk-1", &facts)).unwrap();
    let sig = hawk_id.sign(&proof).unwrap();
    let reply = format!(
        "matrix.egress_facts.v1:{}",
        serde_json::json!({ "challenge": "nonce-hawk-1", "facts": facts, "signature": sig })
    );
    assert!(
        tracker
            .record_signed_reply("hawk", "ep-1", &reply, 10_000, 11)
            .is_ok()
    );
    assert_eq!(
        tracker.egress_condition("hawk", EgressVendor::Anthropic, None, None, None, 99),
        Condition::Verified
    );
    // 90s monotonic expiry invalidates immediately.
    assert_ne!(
        tracker.egress_condition("hawk", EgressVendor::Anthropic, None, None, None, 100),
        Condition::Verified
    );
    // Even at 89s when egress is fresh, Controller Guard A denies Anthropic on Hawk.
    let hawk_gate = DualGuardGate {
        guard_a: Condition::Failed,
        guard_b: Condition::Verified,
        frozen: false,
        mode: EnforcementMode::Active,
    };
    assert_eq!(
        evaluate_controller_gate(hawk_gate, false, Some(Condition::Verified)),
        ControllerGateDecision::Denied(EnforcementDenial::GuardA)
    );
    // And MachineGate independently denies Anthropic on Hawk even on a forged Controller allow!
    let (v_hawk, e_hawk) = fixture(Provider::ClaudeCode, HostKind::Hawk, Boundary::Machine);
    let (bytes, sig) = sign_evidence(&e_hawk);
    let mg = MachineGate::new(EnforcementMode::Active);
    let forged = MachineLocalStatus {
        mode: EnforcementMode::Active,
        lease_fenced: false,
        controller_claimed_allow: true,
    };
    assert!(
        mg.verify_independent_floor(
            &v_hawk,
            crate::matrix_policy_floor::SignedEvidence {
                bytes: &bytes,
                signature: &sig
            },
            0,
            &forged,
            &Option2AContext::strict_isolated(),
        )
        .is_err()
    );
    // Sanity: OVH Machine floor admits verified OVH Anthropic evidence.
    let (v_ovh, e_ovh) = fixture(Provider::ClaudeCode, HostKind::Ovh, Boundary::Machine);
    assert!(verified(&v_ovh, &e_ovh).is_ok());

    // Disconnect invalidation clears tracker immediately.
    tracker.invalidate_on_disconnect("hawk", "ep-1");
    assert_eq!(
        tracker.last_invalidation("hawk"),
        Some(EgressInvalidationReason::Disconnect)
    );
}
