use super::{AppState, network::Identity};
use crate::store::provider_accounts::browser_families;

pub const RESTRICTED: &str = "browser_machine_restricted";
pub const PROVIDER: &str = "claude-code";

pub fn provider_pinned(provider: &str) -> bool {
    browser_families::provider(provider) == Some("anthropic")
}

pub fn pinned(identities: &[Identity]) -> bool {
    identities.iter().any(|identity| {
        identity.family.as_deref() == Some("anthropic")
            || identity.provider.as_deref().is_some_and(provider_pinned)
    })
}

pub fn pinned_machine_allowed(
    state: &AppState,
    pinned: bool,
    machine: &str,
) -> Result<(), &'static str> {
    if pinned && !state.supervisor.vendor_request_allowed(PROVIDER, machine) {
        return Err(RESTRICTED);
    }
    Ok(())
}

pub fn login_allowed(state: &AppState, provider: &str, machine: &str) -> Result<(), &'static str> {
    pinned_machine_allowed(state, provider_pinned(provider), machine)
}

#[cfg(test)]
const PINNED_HOSTS: &[(&str, &[&str])] =
    &[("anthropic", &["claude.ai", "claude.com", "anthropic.com"])];

#[test]
fn guarded_policy_hosts_match_pinned_families() {
    use serde_json::{Value, json};
    let policy = |file: &str| -> Value {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../plugins/machine-browser")
            .join(file);
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    };
    let mut expected = policy("policy.json");
    let hosts: Vec<_> = PINNED_HOSTS
        .iter()
        .filter(|(family, _)| browser_families::provider(PROVIDER) == Some(*family))
        .flat_map(|(_, hosts)| hosts.iter().copied())
        .collect();
    expected["URLBlocklist"] = json!(hosts);
    expected["NTPShortcuts"]
        .as_array_mut()
        .unwrap()
        .retain(|tile| tile["name"] != "Claude");
    assert_eq!(policy("policy-guarded.json"), expected);
}
