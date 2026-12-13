//! Owner policy for agent-initiated use of an Account (`req-ap7s01`).
//!
//! The Controller evaluates this at admission, never in prompts. The rule is
//! pure so every entry point resolves it identically.
use cowboy_provider_sdk::{AuthExecutor, ProviderManifest, RefreshOwnership};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentInitiatedUse {
    Deny,
    Allow,
}

impl AgentInitiatedUse {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Deny => "deny",
            Self::Allow => "allow",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "deny" => Some(Self::Deny),
            "allow" => Some(Self::Allow),
            _ => None,
        }
    }
}

/// The stored facts the rule reads. `kind` is the metadata `kind` column
/// (`subscription` or `api_key`); `explicit` is the owner's stored choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccountUseFacts<'a> {
    pub kind: &'a str,
    pub explicit: Option<AgentInitiatedUse>,
}

/// Whether the Provider's only account method is a secret-input API key.
fn secret_input_api_key(manifest: &ProviderManifest) -> bool {
    let auth = &manifest.authentication;
    auth.required
        && auth.refresh == RefreshOwnership::Service
        && !auth.native_accounts()
        && !auth.methods.is_empty()
        && auth
            .methods
            .iter()
            .all(|method| matches!(method.executor, AuthExecutor::SecretInputV1 { .. }))
}

/// An explicit value wins. Otherwise API-key Accounts are `deny` and
/// subscriptions `allow`. Missing metadata fails closed when the Provider's
/// method is a secret-input API key, or when neither metadata nor a manifest
/// classifies the Account.
#[must_use]
pub fn effective_agent_initiated_use(
    account: Option<AccountUseFacts<'_>>,
    provider_manifest: Option<&ProviderManifest>,
) -> AgentInitiatedUse {
    match account {
        Some(AccountUseFacts {
            explicit: Some(value),
            ..
        }) => value,
        Some(AccountUseFacts {
            kind: "api_key", ..
        }) => AgentInitiatedUse::Deny,
        // No classification evidence at all fails closed.
        None if provider_manifest.is_none_or(secret_input_api_key) => AgentInitiatedUse::Deny,
        Some(_) | None => AgentInitiatedUse::Allow,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cowboy_provider_sdk::{StandardProviderSource, build_package};

    fn manifest(plugin: &str) -> ProviderManifest {
        let path = format!(
            "{}/../../plugins/{plugin}/provider.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let source: StandardProviderSource =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        build_package(source.compile().unwrap()).unwrap().manifest
    }

    fn facts(kind: &str) -> AccountUseFacts<'_> {
        AccountUseFacts {
            kind,
            explicit: None,
        }
    }

    #[test]
    fn api_key_accounts_default_to_deny() {
        for plugin in [
            "matrix-pi-openai",
            "matrix-pi-anthropic",
            "matrix-pi-deepseek",
        ] {
            assert_eq!(
                effective_agent_initiated_use(Some(facts("api_key")), Some(&manifest(plugin))),
                AgentInitiatedUse::Deny,
                "{plugin}"
            );
        }
    }

    #[test]
    fn subscriptions_default_to_allow() {
        for plugin in ["antigravity", "claude-code", "codex"] {
            assert_eq!(
                effective_agent_initiated_use(Some(facts("subscription")), Some(&manifest(plugin))),
                AgentInitiatedUse::Allow,
                "{plugin}"
            );
        }
    }

    #[test]
    fn explicit_value_wins_both_ways() {
        let explicit = |kind, value| {
            Some(AccountUseFacts {
                kind,
                explicit: Some(value),
            })
        };
        let m = manifest("matrix-pi-openai");
        assert_eq!(
            effective_agent_initiated_use(explicit("api_key", AgentInitiatedUse::Allow), Some(&m)),
            AgentInitiatedUse::Allow
        );
        assert_eq!(
            effective_agent_initiated_use(
                explicit("subscription", AgentInitiatedUse::Deny),
                Some(&m)
            ),
            AgentInitiatedUse::Deny
        );
    }

    #[test]
    fn unclassified_accounts_fail_closed() {
        assert_eq!(
            effective_agent_initiated_use(None, None),
            AgentInitiatedUse::Deny
        );
    }

    #[test]
    fn missing_metadata_fails_closed_for_secret_input_providers_only() {
        assert_eq!(
            effective_agent_initiated_use(None, Some(&manifest("matrix-pi-anthropic"))),
            AgentInitiatedUse::Deny
        );
        assert_eq!(
            effective_agent_initiated_use(None, Some(&manifest("codex-deepseek"))),
            AgentInitiatedUse::Deny
        );
        assert_eq!(
            effective_agent_initiated_use(None, Some(&manifest("claude-code"))),
            AgentInitiatedUse::Allow
        );
    }
}
