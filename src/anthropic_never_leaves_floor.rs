//! P0 characterization. Replace each gap assertion when its guard ships.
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
        assert!(pinned.runtime_allowed("claude-deepseek", machine));
        assert!(!pinned.credential_apply_allowed("matrix-pi-anthropic", machine, None));
    }
}

#[test]
fn g1_manifest_network_is_optional_for_claude() {
    for (manifest, expected) in [
        (include_str!("../plugins/claude-code/provider.json"), None),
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
fn g3_aliases_and_a_new_backend_expose_id_only_admission() {
    let pinned = controller(&["claude-code", "matrix-pi-anthropic"]);
    let fixture = serde_json::json!({
        "runtime": "fixture", "backend_id": "fixture.anthropic",
        "vendor": "anthropic", "credential_schema": "anthropic-api-key-v1"
    });
    // P2 must admit by validated Backend, refuse unknown mappings and apply
    // both guards to delivery. Today only the string id reaches the guards.
    let backend = fixture["backend_id"].as_str().unwrap();
    for machine in MACHINES {
        assert!(pinned.vendor_request_allowed(backend, machine));
        assert!(pinned.credential_delivery_allowed(backend, machine));
        for alias in [
            "claude-code.anthropic",
            "claude-code.anthropic.subscription",
        ] {
            assert_eq!(
                pinned.vendor_request_allowed(alias, machine),
                machine == "ovh"
            );
            // Direct predicate only. This does not prove a reachable alias delivery.
            assert!(pinned.credential_delivery_allowed(alias, machine));
        }
    }
}
