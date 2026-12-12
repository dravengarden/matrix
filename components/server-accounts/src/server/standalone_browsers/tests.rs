use super::lifecycle::{StandaloneInstanceRef, key_of, present, start_url_valid};
use super::*;
use crate::machine_protocol::machine_browser::{InstanceRef, State as BrowserState, StateEvent};

#[test]
fn start_pages_satisfy_both_the_machine_and_the_launcher() {
    assert!(start_url_valid("https://example.com/"));
    assert!(start_url_valid("https://example.com:8443/path?q=1#x"));
    // The Machine navigates only https.
    assert!(!start_url_valid("http://example.com/"));
    assert!(!start_url_valid("https://"));
    assert!(!start_url_valid("https:///path"));
    assert!(!start_url_valid("https://user@example.com/"));
    // The launcher refuses quotes, backslashes and non-ASCII.
    assert!(!start_url_valid("https://example.com/\"x"));
    assert!(!start_url_valid("https://example.com/a\\b"));
    assert!(!start_url_valid("https://exämple.com/"));
    assert!(!start_url_valid(&format!(
        "https://example.com/{}",
        "a".repeat(2048)
    )));
}

#[test]
fn labels_are_normalized_and_bounded() {
    assert_eq!(
        normalize_label("  Docs   browser "),
        Some("Docs browser".into())
    );
    assert_eq!(normalize_label("   "), None);
    assert_eq!(normalize_label(&"x".repeat(81)), None);
    assert_eq!(normalize_label(&"x".repeat(80)), Some("x".repeat(80)));
}

fn auth(caller: crate::prompt_origin::RequestCaller) -> AuthenticatedProductRequest {
    AuthenticatedProductRequest {
        principal: ProductPrincipal {
            user_id: "owner".into(),
            username: "owner".into(),
            role: crate::admin::AdminRole::Owner,
        },
        caller,
        cookie_session: None,
        device_identity: None,
        permissions: None,
    }
}

#[test]
fn only_a_person_drives_a_standalone_browser() {
    assert_eq!(
        human(&auth(crate::prompt_origin::RequestCaller::Person)),
        Ok(())
    );
    assert_eq!(
        human(&auth(crate::prompt_origin::RequestCaller::Automation)),
        Err("human_required")
    );
    assert_eq!(error_status("human_required"), StatusCode::FORBIDDEN);
    assert_eq!(error_status("browser_not_found"), StatusCode::NOT_FOUND);
}

#[test]
fn clients_name_instances_by_browser_id_and_never_see_the_key() {
    let key = key_of("owner", "brw-abc123");
    let shown = StandaloneInstanceRef {
        browser_id: "brw-abc123".into(),
        instance_id: "b-1".into(),
        incarnation: 3,
    };
    let inbound = shown.inbound("owner", "brw-abc123").unwrap();
    assert_eq!(inbound.account_id, key);
    // Another browser's id, another owner's key, an empty instance.
    assert_eq!(
        shown.inbound("owner", "brw-zzzzzz").err(),
        Some("browser_instance_mismatch")
    );
    assert_ne!(
        shown.inbound("other", "brw-abc123").unwrap().account_id,
        key
    );
    let event = StateEvent {
        policy_variant: None,
        request_id: None,
        instance: InstanceRef {
            account_id: key.clone(),
            instance_id: "b-1".into(),
            incarnation: 3,
        },
        state: BrowserState::Detached,
        reason: None,
        geometry: None,
        scale: None,
        deadline_ms: None,
        attachment_id: None,
        snapshot_generation: None,
        snapshot_at_ms: None,
        profile_revision: Some(1),
        network: None,
        unsaved_state_lost: false,
        observed_at_ms: 1,
    };
    let value = present("brw-abc123", &event);
    assert_eq!(value["instance"]["browser_id"], "brw-abc123");
    assert!(!value.to_string().contains(key.as_str()));
}
