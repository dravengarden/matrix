use super::{AppState, network::Identity};
use crate::store::provider_accounts::browser_families;

use cowboy::project_placement::PINNED_VENDOR_PROVIDERS;

pub const RESTRICTED: &str = "browser_machine_restricted";
pub const PROVIDER: &str = "claude-code";

pub fn pins(provider: &str) -> Vec<&'static str> {
    PINNED_VENDOR_PROVIDERS
        .iter()
        .copied()
        .filter(|p| {
            *p == provider
                || (*p == PROVIDER && browser_families::provider(provider) == Some("anthropic"))
        })
        .collect()
}

pub fn pinned(identities: &[Identity]) -> Vec<&'static str> {
    PINNED_VENDOR_PROVIDERS
        .iter()
        .copied()
        .filter(|provider| {
            identities.iter().any(|identity| {
                identity.provider.as_deref() == Some(*provider)
                    || (*provider == PROVIDER && identity.family.as_deref() == Some("anthropic"))
            })
        })
        .collect()
}

pub fn pinned_machine_allowed(
    state: &AppState,
    providers: &[&str],
    machine: &str,
) -> Result<(), &'static str> {
    if providers
        .iter()
        .any(|provider| !state.supervisor.vendor_request_allowed(provider, machine))
    {
        return Err(RESTRICTED);
    }
    Ok(())
}

pub fn login_allowed(state: &AppState, provider: &str, machine: &str) -> Result<(), &'static str> {
    pinned_machine_allowed(state, &pins(provider), machine)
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
    let hosts = PINNED_HOSTS
        .iter()
        .filter(|(family, _)| browser_families::provider(PROVIDER) == Some(*family))
        .flat_map(|(_, hosts)| hosts.iter().map(|host| json!(host)));
    // Everything closed without the guard stays closed with it.
    expected["URLBlocklist"]
        .as_array_mut()
        .unwrap()
        .extend(hosts);
    expected["NTPShortcuts"]
        .as_array_mut()
        .unwrap()
        .retain(|tile| tile["name"] != "Claude");
    assert_eq!(policy("policy-guarded.json"), expected);
}
