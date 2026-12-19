//! Compatibility re-export of the shared wire identity and stop command contract.
pub use matrix_wire::provider_account::account_stop_command_id;
pub use matrix_wire::session_agent_key::SessionAgentKey;

#[cfg(test)]
#[test]
fn agent_distinguishing_controller_interfaces_take_no_bare_session_id() {
    let store = include_str!("store/session_agents/advance.rs");
    let stops = include_str!("store/provider_accounts/revocation/agent_stops.rs");
    assert!(store.contains("key: &SessionAgentKey") || store.contains("key:&SessionAgentKey"));
    assert!(stops.contains("key: &SessionAgentKey"));
    // Controller callers use the shared, agent-keyed hash contract.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for file in [
        "src/remote_runtime/account_stop.rs",
        "components/store/src/store/provider_accounts/revocation/stops.rs",
        "components/server-accounts/src/server/provider_accounts/transitions.rs",
    ] {
        let source = std::fs::read_to_string(root.join(file)).unwrap();
        assert!(
            !source
                .split("#[cfg(test)]")
                .next()
                .unwrap()
                .contains("crate::provider_account::account_stop_command_id("),
            "{file}"
        );
    }
}
