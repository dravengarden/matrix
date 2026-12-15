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
