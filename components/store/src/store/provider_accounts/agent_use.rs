//! Owner policy for agent-initiated use of an Account (`req-ap7s01`).
//!
//! The Controller evaluates this at admission, never in prompts. The rule is
//! pure so every entry point resolves it identically.
use cowboy_provider_sdk::backend::{BackendMethod, CredentialKind};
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

/// Pi is interactive-only even when the underlying subscription or stored
/// account policy allows agents. Keep the stored preference for other runtimes.
pub fn interactive_only(provider: &str) -> bool {
    provider == "matrix-pi" || provider.starts_with("matrix-pi-")
}

/// Restrict method evidence to the authenticated package and Account issuer.
pub fn pi_methods(
    manifest: &cowboy_provider_sdk::ProviderManifest,
    vendor: &str,
) -> Vec<BackendMethod> {
    if manifest.id != "matrix-pi" || vendor.is_empty() {
        return vec![];
    }
    manifest
        .backends
        .iter()
        .flatten()
        .filter(|b| b.available && b.vendor == vendor)
        .flat_map(|b| b.methods.iter().cloned())
        .collect()
}

/// Choose a unique signed method by schema before consulting owner policy.
/// A kind supplied by metadata cannot disambiguate conflicting signed methods.
#[must_use]
pub fn effective_agent_initiated_use(
    account: Option<&crate::store::reader_floor::AccountMetadata>,
    methods: &[BackendMethod],
) -> AgentInitiatedUse {
    let Some(row) = account else {
        return AgentInitiatedUse::Deny;
    };
    let Some(default) = verified_default(&row.kind, &row.credential_schema, &row.custody, methods)
    else {
        return AgentInitiatedUse::Deny;
    };
    owner_policy(default, row.agent_initiated_use.as_deref())
}

/// Missing or contradictory method evidence is distinct from a paid API
/// default. Even a manual launch requires a proven method.
pub fn verified_default(
    kind: &str,
    schema: &str,
    custody: &str,
    methods: &[BackendMethod],
) -> Option<AgentInitiatedUse> {
    use AgentInitiatedUse::{Allow, Deny};
    use cowboy_provider_sdk::backend::Custody;
    let mut candidates = methods
        .iter()
        .filter(|m| !schema.is_empty() && m.credential_schema == schema);
    let method = candidates.next()?;
    if candidates.next().is_some()
        || method.id.is_empty()
        || !matches!(
            (method.custody, custody),
            (Custody::Portable, "portable") | (Custody::MachineNative, "machine_native")
        )
    {
        return None;
    }
    match (method.kind, kind) {
        (CredentialKind::ApiKey, "api_key") => Some(Deny),
        (CredentialKind::Subscription, "subscription") => Some(Allow),
        _ => None,
    }
}

fn owner_policy(default: AgentInitiatedUse, explicit: Option<&str>) -> AgentInitiatedUse {
    use AgentInitiatedUse::Deny;
    explicit.map_or(default, |value| {
        AgentInitiatedUse::parse(value).unwrap_or(Deny)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use cowboy_provider_sdk::backend::Custody;
    fn classify(
        kind: &str,
        schema: &str,
        explicit: Option<&str>,
        methods: &[BackendMethod],
    ) -> AgentInitiatedUse {
        verified_default(kind, schema, "portable", methods)
            .map_or(AgentInitiatedUse::Deny, |v| owner_policy(v, explicit))
    }
    #[test]
    fn contradictory_custody_precedes_default_and_override() {
        let mut native = method("signed", CredentialKind::Subscription);
        native.custody = Custody::MachineNative;
        let methods = [native];
        assert_eq!(
            verified_default("subscription", "signed", "machine_native", &methods),
            Some(AgentInitiatedUse::Allow)
        );
        for policy in [None, Some("allow")] {
            assert_eq!(
                classify("subscription", "signed", policy, &methods),
                AgentInitiatedUse::Deny
            );
        }
    }
    fn method(schema: &str, kind: CredentialKind) -> BackendMethod {
        BackendMethod {
            id: schema.into(),
            kind,
            credential_schema: schema.into(),
            custody: Custody::Portable,
            requires_host_placement_pin: false,
            service_admission_required: true,
            network_constraints: vec![],
            identity_extractor: String::new(),
        }
    }
    fn schema(plugin: &str) -> String {
        use cowboy_provider_sdk::{StandardProviderSource, build_package};
        let bytes = std::fs::read(format!(
            "{}/../../plugins/{plugin}/provider.json",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();
        let source: StandardProviderSource = serde_json::from_slice(&bytes).unwrap();
        build_package(source.compile().unwrap())
            .unwrap()
            .manifest
            .authentication
            .portable_schema
    }
    #[test]
    fn api_key_accounts_default_to_deny() {
        for plugin in [
            "matrix-pi-openai",
            "matrix-pi-deepseek",
            "matrix-pi-anthropic",
        ] {
            let schema = schema(plugin);
            let methods = [method(&schema, CredentialKind::ApiKey)];
            assert_eq!(
                classify("api_key", &schema, None, &methods),
                AgentInitiatedUse::Deny
            );
            assert_eq!(
                classify("api_key", &schema, Some("allow"), &methods),
                AgentInitiatedUse::Allow
            );
        }
    }
    #[test]
    fn subscriptions_default_to_allow() {
        for plugin in ["claude-code", "codex", "antigravity"] {
            let schema = schema(plugin);
            let methods = [method(&schema, CredentialKind::Subscription)];
            assert_eq!(
                classify("subscription", &schema, None, &methods),
                AgentInitiatedUse::Allow
            );
            assert_eq!(
                classify("subscription", &schema, Some("deny"), &methods),
                AgentInitiatedUse::Deny
            );
        }
    }
    #[test]
    fn missing_metadata_fails_closed_for_secret_input_providers_only() {
        // Native ambient login is resolved separately. Named Accounts require evidence.
        for plugin in ["matrix-pi-anthropic", "codex-deepseek"] {
            let methods = [method(&schema(plugin), CredentialKind::ApiKey)];
            assert_eq!(
                effective_agent_initiated_use(None, &methods),
                AgentInitiatedUse::Deny
            );
        }
    }
    #[test]
    fn mixed_pi_requires_unique_signed_schema_before_policy() {
        use AgentInitiatedUse::{Allow, Deny};
        let mut methods = vec![
            method("ordinary-api-key-v1", CredentialKind::ApiKey),
            method("pi-google-ai-ultra-v1", CredentialKind::Subscription),
        ];
        assert_eq!(effective_agent_initiated_use(None, &methods), Deny);
        assert_eq!(
            classify(
                "subscription",
                "ordinary-api-key-v1",
                Some("allow"),
                &methods
            ),
            Deny
        );
        assert_eq!(
            classify("api_key", "ordinary-api-key-v1", None, &methods),
            Deny
        );
        assert_eq!(
            classify("api_key", "ordinary-api-key-v1", Some("allow"), &methods),
            Allow
        );
        assert_eq!(
            classify("subscription", "pi-google-ai-ultra-v1", None, &methods),
            Allow
        );
        assert_eq!(
            classify(
                "subscription",
                "pi-google-ai-ultra-v1",
                Some("deny"),
                &methods
            ),
            Deny
        );
        methods.push(method("pi-google-ai-ultra-v1", CredentialKind::ApiKey));
        assert_eq!(
            classify(
                "subscription",
                "pi-google-ai-ultra-v1",
                Some("allow"),
                &methods
            ),
            Deny
        );
    }
}
