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
