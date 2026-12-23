//! Service-owned runtime policy. Project roots remain owned by their Machines.
#[cfg(test)]
mod decision_tests;
mod floor;
// The resident release excludes Controller placement sources. Both releases
// include these two resident contracts, independent of the retained wire.

#[path = "../components/machine/src/machine_floor/immutable.rs"]
mod immutable;
#[path = "../components/machine/src/machine_floor/observation.rs"]
pub(crate) mod observation;
use anyhow::ensure;
pub use floor::EgressConnection;
#[cfg(test)]
pub(crate) use floor::test_host;
pub(crate) use floor::{Operation, validate_signed_floor};
use floor::{PlacementFloor, Refusal, Vendor};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

/// Host-owned admission intersected with the editable project preference.
/// CLI arguments keep this out of durable reader formats: an older Controller
/// rejects the unknown flag instead of silently ignoring a new restriction.
#[derive(Debug, Default)]
pub struct RuntimeRestrictions(BTreeMap<String, BTreeSet<String>>, HostFloor);

#[derive(Debug, Default)]
enum HostFloor {
    #[default]
    Missing,
    Enforced(PlacementFloor),
    #[cfg(any(test, feature = "test-support"))]
    GuardAFixture,
}

/// Host-owned preference order, independent of the hard admission policy.
/// No persistent schema or Machine wire field is needed for this hint.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RuntimePreferences(BTreeMap<String, Vec<String>>);

/// Providers whose sessions and usage operations contact the vendor only from a
/// Machine host policy names explicitly (fail closed without a pin).
pub const PINNED_VENDOR_PROVIDERS: &[&str] = &[
    "claude-code",
    "antigravity",
    "matrix-pi-anthropic",
    "matrix-pi-gemini",
];

fn runtime_binding<'a>(binding: &'a str, kind: &str) -> anyhow::Result<(&'a str, &'a str)> {
    let (provider, machine) = binding
        .split_once('=')
        .ok_or_else(|| anyhow::anyhow!("Provider runtime {kind} must be provider=machine"))?;
    let valid = |value: &str| {
        !value.is_empty()
            && value.len() <= 128
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    };
    ensure!(
        valid(provider) && valid(machine),
        "invalid Provider runtime {kind}"
    );
    Ok((provider, machine))
}

pub(crate) fn restriction_key(name: &str) -> &str {
    match name {
        "claude-code" | "claude-code.anthropic.subscription" => "claude-code.anthropic",
        "matrix-pi.anthropic" => "matrix-pi-anthropic",
        "matrix-pi.google" => "matrix-pi-gemini",
        "antigravity.google" => "antigravity",
        value => value,
    }
}

impl RuntimeRestrictions {
    // The shared server test fixtures exercise Guard A in isolation.
    // Host startup always goes through from_host, even in all-features builds.
    #[cfg(any(test, feature = "test-support"))]
    pub fn parse(bindings: &[String]) -> anyhow::Result<Self> {
        Ok(Self(
            Self::parse_bindings(bindings)?,
            HostFloor::GuardAFixture,
        ))
    }

    fn parse_bindings(bindings: &[String]) -> anyhow::Result<BTreeMap<String, BTreeSet<String>>> {
        let mut providers: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut antigravity_aliases = BTreeSet::new();
        for binding in bindings {
            let (provider, machine) = runtime_binding(binding, "restriction")?;
            if provider == "antigravity.google" {
                antigravity_aliases.insert(machine.to_owned());
                continue;
            }
            let key = restriction_key(provider);
            let machines = providers.entry(key.into()).or_default();
            // A predecessor interprets repeated flags as a union after rollback.
            if matches!(key, "claude-code.anthropic" | "matrix-pi-anthropic") {
                ensure!(
                    machines.is_empty(),
                    "{provider} accepts only one --provider-runtime-machine entry"
                );
            }
            machines.insert(machine.into());
        }
        // An alias may narrow the legacy allowlist, never establish a pin
        // that the predecessor would not enforce after rollback.
        if !antigravity_aliases.is_empty() {
            ensure!(
                providers
                    .get("antigravity")
                    .is_some_and(|pins| antigravity_aliases.is_subset(pins)),
                "antigravity.google requires matching legacy antigravity pins"
            );
            providers.insert("antigravity".into(), antigravity_aliases);
        }
        Ok(providers)
    }

    pub fn from_host(bindings: &[String], path: Option<&Path>) -> anyhow::Result<Self> {
        let floor = match path {
            None => HostFloor::Missing,
            Some(path) => HostFloor::Enforced(PlacementFloor::load(path)?),
        };
        Ok(Self(Self::parse_bindings(bindings)?, floor))
    }

    pub fn allows(&self, provider: &str, machine: &str) -> bool {
        if restriction_key(provider) == "claude-code.anthropic" {
            return self.single_allowed(provider) == Some(machine);
        }
        self.0
            .get(restriction_key(provider))
            .is_none_or(|machines| machines.contains(machine))
    }

    pub fn single_allowed(&self, provider: &str) -> Option<&str> {
        self.0
            .get(restriction_key(provider))
            .filter(|machines| machines.len() == 1)
            .and_then(BTreeSet::first)
            .map(String::as_str)
    }

    /// Whether host policy names this exact Machine for the Provider. Unlike
    /// [`Self::allows`], an unrestricted Provider is refused: native-only
    /// Providers (Claude and Antigravity) send vendor requests only from a
    /// pinned Machine, so a missing restriction fails closed instead of
    /// allowing every Machine.
    pub fn pinned(&self, provider: &str, machine: &str) -> bool {
        if restriction_key(provider) == "claude-code.anthropic" {
            return self.single_allowed(provider) == Some(machine);
        }
        self.0
            .get(restriction_key(provider))
            .is_some_and(|machines| machines.contains(machine))
    }

    /// [`Self::allows`], and [`Self::pinned`] for a Provider whose vendor
    /// requests must come from an explicitly pinned Machine (Claude and
    /// Antigravity).
    pub fn allows_vendor_request(&self, provider: &str, machine: &str) -> bool {
        self.admit(provider, machine, Operation::Request)
    }

    pub(crate) fn admit(&self, provider: &str, machine: &str, operation: Operation) -> bool {
        let (vendor, pinned, unmapped) = self.static_guards(provider, machine, operation);
        let live = match unmapped {
            Some(reason) => Err(reason),
            None => self.guard_b(vendor, machine),
        };
        floor::record(operation, vendor, pinned, live)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn with_test_inventory(bindings: &[String], text: &str) -> anyhow::Result<Self> {
        Ok(Self(
            Self::parse_bindings(bindings)?,
            HostFloor::Enforced(PlacementFloor::fixture(text)?),
        ))
    }

    pub(crate) fn can_await_evidence(&self, provider: &str, machine: &str, key: &str) -> bool {
        let (vendor, pinned, unmapped) = self.static_guards(provider, machine, Operation::Runtime);
        pinned
            && unmapped.is_none()
            && vendor != Vendor::Other
            && matches!(&self.1, HostFloor::Enforced(floor) if floor.enrolled(vendor, key))
    }

    /// Every static guard admits this vendor request and only the Machine's
    /// live egress evidence is missing, as right after it connects. Not an
    /// admission decision, so it is not recorded as a refusal.
    pub(crate) fn awaits_live_evidence(&self, provider: &str, machine: &str) -> bool {
        let (vendor, pinned, unmapped) = self.static_guards(provider, machine, Operation::Request);
        pinned && unmapped.is_none() && self.guard_b(vendor, machine).is_err()
    }

    pub(crate) fn policy_current(&self) -> bool {
        matches!(&self.1, HostFloor::Enforced(floor) if floor.current())
    }

    pub(crate) fn policy_replaced(&self) -> bool {
        matches!(&self.1, HostFloor::Enforced(floor) if !floor.current())
    }

    fn static_guards(
        &self,
        provider: &str,
        machine: &str,
        operation: Operation,
    ) -> (Vendor, bool, Option<Refusal>) {
        use cowboy_provider_sdk::backend::{backend_parts, legacy_backend};
        let key = restriction_key(provider);
        let backend = legacy_backend(key).unwrap_or(key);
        let guard = PINNED_VENDOR_PROVIDERS
            .iter()
            .find(|id| legacy_backend(id) == Some(backend));
        // A selector can narrow eligibility, never establish a new mapping.
        // Reject unregistered method suffixes on both legacy and Backend IDs.
        let (base, method) = backend.split_once('.').unwrap_or((backend, ""));
        let selector = method.split('.').next().unwrap_or_default();
        let vendor = match backend_parts(backend) {
            Some((_, "anthropic")) => Vendor::Anthropic,
            Some(("antigravity", "google")) => Vendor::Antigravity,
            Some(("matrix-pi", "google")) => Vendor::GoogleUltra,
            _ if selector == "anthropic" || base == "matrix-pi-anthropic" => Vendor::Anthropic,
            _ if base == "antigravity" => Vendor::Antigravity,
            _ if base == "matrix-pi-gemini" => Vendor::GoogleUltra,
            _ => Vendor::Other,
        };
        let a = match guard {
            Some(id) => self.pinned(id, machine),
            None if vendor != Vendor::Other => false,
            None => {
                matches!(operation, Operation::Delivery | Operation::Apply)
                    || self.allows(provider, machine)
            }
        };
        let unmapped = if crate::supply::requires_supply_evidence(provider) {
            Some(Refusal::ForbiddenSchema)
        } else if vendor != Vendor::Other && guard.is_none() {
            Some(
                if matches!(
                    base,
                    "pi" | "matrix-pi" | "matrix-pi-anthropic" | "matrix-pi-gemini"
                ) {
                    Refusal::ForbiddenSchema
                } else {
                    Refusal::InvalidEvidence
                },
            )
        } else {
            None
        };
        (vendor, a, unmapped)
    }

    fn guard_b(&self, vendor: Vendor, machine: &str) -> Result<(), Refusal> {
        if vendor == Vendor::Other {
            return Ok(());
        }
        match &self.1 {
            HostFloor::Missing => Err(Refusal::MissingPolicy),
            HostFloor::Enforced(floor) => floor.check(vendor, machine),
            #[cfg(any(test, feature = "test-support"))]
            HostFloor::GuardAFixture => Ok(()),
        }
    }

    pub fn check(&self, provider: &str, machine: &str) -> Result<(), String> {
        if self.admit(provider, machine, Operation::Runtime) {
            Ok(())
        } else {
            Err(format!(
                "Provider {provider} is not permitted to run on Machine {machine}"
            ))
        }
    }
}

/// Preference token for the request's execution (project) Machine: native
/// placement on whichever Machine owns the project.
pub const EXECUTION_RUNTIME_TOKEN: &str = "@execution";
/// Preference token for the authenticated parent session's runtime Machine.
pub const PARENT_RUNTIME_TOKEN: &str = "@parent";
const RUNTIME_TOKENS: [&str; 2] = [EXECUTION_RUNTIME_TOKEN, PARENT_RUNTIME_TOKEN];

/// The leading automatic runtime candidates for one request, before each
/// caller's own fallbacks (execution Machine, defaults, enrolled Machines).
///
/// Without a placement token this is the established order: the parent's
/// runtime, then the literal preference list. A list naming `@execution` or
/// `@parent` alone defines the order, with each token resolved in place and
/// an unresolvable `@parent` skipped. Callers still apply every admission
/// filter to each candidate.
pub fn automatic_runtime_order<'a>(
    preferred: &'a [String],
    execution: &'a str,
    parent: Option<&'a str>,
) -> Vec<&'a str> {
    if !preferred
        .iter()
        .any(|machine| RUNTIME_TOKENS.contains(&machine.as_str()))
    {
        return parent
            .into_iter()
            .chain(preferred.iter().map(String::as_str))
            .collect();
    }
    let mut order: Vec<&str> = Vec::with_capacity(preferred.len());
    for machine in preferred.iter().map(String::as_str) {
        let resolved = match machine {
            EXECUTION_RUNTIME_TOKEN => Some(execution),
            PARENT_RUNTIME_TOKEN => parent,
            literal => Some(literal),
        };
        if let Some(resolved) = resolved
            && !order.contains(&resolved)
        {
            order.push(resolved);
        }
    }
    order
}

/// Preference Provider that applies to every Provider without entries of its
/// own. Hard restrictions name exact Providers only.
pub const ANY_PROVIDER: &str = "*";

impl RuntimePreferences {
    pub fn parse(bindings: &[String]) -> anyhow::Result<Self> {
        let mut providers: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for binding in bindings {
            // Validate the identifiers the generic rules do not admit by
            // substituting placeholders, then keep the original values.
            let (provider, machine) = binding.split_once('=').unwrap_or((binding, ""));
            if machine.starts_with('@') {
                ensure!(
                    RUNTIME_TOKENS.contains(&machine),
                    "unknown Provider runtime preference token {machine:?}; expected @execution or @parent"
                );
            }
            let provider_check = if provider == ANY_PROVIDER {
                "any"
            } else {
                provider
            };
            let machine_check = if machine.starts_with('@') {
                "token"
            } else {
                machine
            };
            runtime_binding(&format!("{provider_check}={machine_check}"), "preference")?;
            let machines = providers.entry(provider.into()).or_default();
            if !machines.iter().any(|id| id == machine) {
                machines.push(machine.into());
            }
        }
        Ok(Self(providers))
    }

    /// The Provider's own list, else the `*` list, else none.
    pub fn preferred(&self, provider: &str) -> &[String] {
        self.0
            .get(provider)
            .or_else(|| self.0.get(ANY_PROVIDER))
            .map_or(&[], Vec::as_slice)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Disabled,
    Local,
    Remote,
    #[default]
    Either,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub agent_mode: Mode,
    pub hosts_projects: bool,
    /// None permits any enrolled target; an empty set permits none.
    pub remote_targets: Option<Vec<String>>,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            agent_mode: Mode::Either,
            hosts_projects: true,
            remote_targets: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Configuration {
    pub schema: u16,
    pub revision: String,
    pub default_runtime_machine_id: Option<String>,
    pub machines: BTreeMap<String, Policy>,
}

impl Configuration {
    pub fn policy(&self, machine: &str) -> Policy {
        self.machines.get(machine).cloned().unwrap_or_default()
    }

    pub fn allows(&self, runtime: &str, target: &str) -> bool {
        let policy = self.policy(runtime);
        if !self.policy(target).hosts_projects {
            return false;
        }
        if runtime == target {
            return matches!(policy.agent_mode, Mode::Local | Mode::Either);
        }
        matches!(policy.agent_mode, Mode::Remote | Mode::Either)
            && policy
                .remote_targets
                .as_ref()
                .is_none_or(|targets| targets.iter().any(|id| id == target))
    }
}

pub struct Store {
    path: PathBuf,
    value: parking_lot::Mutex<Configuration>,
}

impl Store {
    pub fn new(
        directory: &Path,
        default_runtime_machine_id: Option<String>,
    ) -> anyhow::Result<Self> {
        let path = directory.join("project-placement.json");
        let value: Configuration = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Configuration {
                schema: 1,
                revision: "bootstrap".into(),
                default_runtime_machine_id,
                machines: BTreeMap::new(),
            },
            Err(error) => return Err(error.into()),
        };
        ensure!(
            value.schema == 1 && !value.revision.is_empty(),
            "invalid project placement configuration"
        );
        Ok(Self {
            path,
            value: parking_lot::Mutex::new(value),
        })
    }

    pub fn snapshot(&self) -> Configuration {
        self.value.lock().clone()
    }

    pub fn update(
        &self,
        expected_revision: &str,
        machine: String,
        policy: Policy,
        preferred: bool,
    ) -> anyhow::Result<Configuration> {
        let mut current = self.value.lock();
        ensure!(
            current.revision == expected_revision,
            "Machine policies changed; reload before saving"
        );
        let mut next = current.clone();
        next.machines.insert(machine.clone(), policy);
        if preferred {
            next.default_runtime_machine_id = Some(machine);
        } else if next.default_runtime_machine_id.as_ref() == Some(&machine) {
            next.default_runtime_machine_id = None;
        }
        next.revision = format!("placement-{:032x}", rand::random::<u128>());
        crate::owned_json::write(&self.path, &next)?;
        *current = next.clone();
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_preferences_preserve_provider_order_and_deduplicate() {
        let preferences = RuntimePreferences::parse(&[
            "codex=ovh".into(),
            "antigravity=hawk".into(),
            "codex=hawk".into(),
            "codex=ovh".into(),
            "codex=backup_1.example".into(),
            "antigravity=ovh".into(),
            "antigravity=hawk".into(),
        ])
        .unwrap();
        assert_eq!(
            preferences.preferred("codex"),
            ["ovh", "hawk", "backup_1.example"]
        );
        assert_eq!(preferences.preferred("antigravity"), ["hawk", "ovh"]);
        assert!(preferences.preferred("codex-deepseek").is_empty());
        let empty = RuntimePreferences::parse(&[]).unwrap();
        assert_eq!(empty, RuntimePreferences::default());
        assert!(empty.preferred("codex").is_empty());
    }

    #[test]
    fn runtime_preferences_use_the_same_identifier_rules_as_restrictions() {
        for malformed in [
            "".into(),
            "codex".into(),
            "=ovh".into(),
            "codex=".into(),
            "codex=ovh=hawk".into(),
            "codex= ovh".into(),
            "code/x=ovh".into(),
            "codex=机器".into(),
            format!("{}=ovh", "c".repeat(129)),
            format!("codex={}", "m".repeat(129)),
        ] {
            assert!(RuntimePreferences::parse(std::slice::from_ref(&malformed)).is_err());
            assert!(RuntimeRestrictions::parse(&[malformed]).is_err());
        }
    }

    #[test]
    fn runtime_preference_tokens_parse_and_unknown_tokens_are_rejected() {
        let preferences = RuntimePreferences::parse(&[
            "codex=@execution".into(),
            "codex=ovh".into(),
            "codex=@execution".into(),
            "antigravity=@parent".into(),
        ])
        .unwrap();
        assert_eq!(preferences.preferred("codex"), ["@execution", "ovh"]);
        assert_eq!(preferences.preferred("antigravity"), ["@parent"]);
        for malformed in [
            "codex=@local",
            "codex=@",
            "codex=@Execution",
            "=@parent",
            "co/dex=@parent",
        ] {
            let error = RuntimePreferences::parse(&[malformed.into()]).unwrap_err();
            if malformed.ends_with("@parent") {
                assert!(
                    error
                        .to_string()
                        .contains("invalid Provider runtime preference")
                );
            } else {
                assert!(
                    error.to_string().contains("expected @execution or @parent"),
                    "{error}"
                );
            }
        }
        // Hard restrictions name Machines and exact Providers only.
        assert!(RuntimeRestrictions::parse(&["codex=@execution".into()]).is_err());
        assert!(RuntimeRestrictions::parse(&["*=ovh".into()]).is_err());
    }

    #[test]
    fn wildcard_runtime_preferences_apply_only_without_provider_entries() {
        let preferences = RuntimePreferences::parse(&[
            "*=@execution".into(),
            "*=ovh".into(),
            "*=@execution".into(),
            "antigravity=hawk".into(),
        ])
        .unwrap();
        assert_eq!(preferences.preferred("codex"), ["@execution", "ovh"]);
        assert_eq!(preferences.preferred("claude-code"), ["@execution", "ovh"]);
        assert_eq!(preferences.preferred("antigravity"), ["hawk"]);
        assert!(RuntimePreferences::parse(&["*=@local".into()]).is_err());
        assert!(RuntimePreferences::parse(&["**=ovh".into()]).is_err());
        assert!(RuntimePreferences::parse(&["*=".into()]).is_err());
        assert!(RuntimePreferences::parse(&["*=ovh=hawk".into()]).is_err());
        assert!(RuntimePreferences::parse(&["*=@parent=x".into()]).is_err());
    }

    #[test]
    fn automatic_runtime_order_keeps_parent_first_without_tokens() {
        let literal: Vec<String> = vec!["ovh".into(), "hawk".into()];
        assert_eq!(
            automatic_runtime_order(&literal, "falcon", Some("ovh")),
            ["ovh", "ovh", "hawk"]
        );
        assert_eq!(
            automatic_runtime_order(&literal, "falcon", None),
            ["ovh", "hawk"]
        );
        assert_eq!(automatic_runtime_order(&[], "falcon", Some("ovh")), ["ovh"]);
    }

    #[test]
    fn automatic_runtime_order_tokens_replace_the_implicit_parent() {
        let tokens: Vec<String> = vec!["@execution".into(), "ovh".into()];
        // The parent (OVH) is no longer first: the project Machine is.
        assert_eq!(
            automatic_runtime_order(&tokens, "falcon", Some("ovh")),
            ["falcon", "ovh"]
        );
        assert_eq!(
            automatic_runtime_order(&tokens, "ovh", Some("hawk")),
            ["ovh"]
        );
        let parent_later: Vec<String> = vec!["hawk".into(), "@parent".into(), "@execution".into()];
        assert_eq!(
            automatic_runtime_order(&parent_later, "falcon", Some("ovh")),
            ["hawk", "ovh", "falcon"]
        );
        // Without an authenticated parent the token is skipped.
        assert_eq!(
            automatic_runtime_order(&parent_later, "falcon", None),
            ["hawk", "falcon"]
        );
    }

    #[test]
    fn single_allowed_runtime_requires_exactly_one_distinct_machine() {
        let policy = RuntimeRestrictions::parse(&[
            "claude-code=ovh".into(),
            "antigravity=ovh".into(),
            "antigravity=hawk".into(),
        ])
        .unwrap();
        assert_eq!(policy.single_allowed("claude-code"), Some("ovh"));
        assert_eq!(policy.single_allowed("antigravity"), None);
        assert_eq!(policy.single_allowed("codex"), None);
        assert_eq!(policy.single_allowed("claude-deepseek"), None);
        assert_eq!(
            RuntimeRestrictions::default().single_allowed("claude-code"),
            None
        );
    }

    #[test]
    fn runtime_restrictions_fail_closed_for_new_machines_and_keep_variants_independent() {
        let policy =
            RuntimeRestrictions::parse(&["codex=ovh".into(), "claude-code=ovh".into()]).unwrap();
        assert!(policy.allows("codex", "ovh"));
        assert!(!policy.allows("claude-code", "backup"));
        for machine in ["hawk", "falcon", "macbook-air", "local", "new-machine"] {
            assert!(!policy.allows("codex", machine));
            assert!(!policy.allows("claude-code", machine));
            assert!(policy.allows("codex-deepseek", machine));
            assert!(policy.allows("claude-deepseek", machine));
        }
        for malformed in [
            "",
            "codex",
            "=ovh",
            "codex=",
            "codex=ovh=hawk",
            "codex= ovh",
        ] {
            assert!(RuntimeRestrictions::parse(&[malformed.into()]).is_err());
        }
    }

    #[test]
    fn anthropic_backend_preserves_legacy_pin_and_refuses_absence() {
        let names = [
            "claude-code",
            "claude-code.anthropic",
            "claude-code.anthropic.subscription",
        ];
        for name in names {
            let allowed = RuntimeRestrictions::parse(&[format!("{name}=ovh")]).unwrap();
            assert!(
                RuntimeRestrictions::parse(&["claude-code=ovh".into(), format!("{name}=other")])
                    .is_err()
            );
            for key in names {
                assert!(allowed.check(key, "ovh").is_ok());
                assert!(allowed.check(key, "other").is_err());
                assert!(RuntimeRestrictions::default().check(key, "ovh").is_err());
            }
            assert!(allowed.check("claude-code.deepseek", "other").is_err());
        }
    }

    #[test]
    fn antigravity_alias_cannot_widen_legacy_pins() {
        for bindings in [
            vec!["antigravity=ovh", "antigravity.google=hawk"],
            vec!["antigravity.google=hawk", "antigravity=ovh"],
            vec!["antigravity.google=hawk"],
        ] {
            assert!(
                RuntimeRestrictions::parse(
                    &bindings.into_iter().map(String::from).collect::<Vec<_>>()
                )
                .is_err()
            );
        }
        let mut bindings = ["ovh", "hawk", "falcon"]
            .map(|id| format!("antigravity={id}"))
            .to_vec();
        let legacy = RuntimeRestrictions::parse(&bindings).unwrap();
        bindings.push("antigravity.google=ovh".into());
        let narrowed = RuntimeRestrictions::parse(&bindings).unwrap();
        for provider in ["antigravity", "antigravity.google"] {
            for machine in ["ovh", "hawk", "falcon"] {
                assert!(legacy.allows_vendor_request(provider, machine));
                assert_eq!(
                    narrowed.allows_vendor_request(provider, machine),
                    machine == "ovh"
                );
            }
        }
    }

    #[test]
    fn controller_rejects_repeated_anthropic_pins_before_rollback() {
        for provider in ["claude-code", "matrix-pi-anthropic"] {
            for other in ["ovh", "hawk"] {
                assert!(
                    RuntimeRestrictions::parse(&[
                        format!("{provider}=ovh"),
                        format!("{provider}={other}")
                    ])
                    .is_err()
                );
            }
        }
        let policy =
            RuntimeRestrictions::parse(&["antigravity=ovh".into(), "antigravity=hawk".into()])
                .unwrap();
        for machine in ["ovh", "hawk"] {
            assert!(policy.allows_vendor_request("antigravity", machine));
        }
    }

    #[test]
    fn pinned_vendor_runtime_placement_fails_closed() {
        for provider in PINNED_VENDOR_PROVIDERS {
            assert!(
                RuntimeRestrictions::default()
                    .check(provider, "ovh")
                    .is_err()
            );
            let policy = RuntimeRestrictions::parse(&[format!("{provider}=ovh")]).unwrap();
            assert!(policy.check(provider, "ovh").is_ok());
            assert!(policy.check(provider, "hawk").is_err());
        }
    }

    #[test]
    fn pinned_vendor_providers_need_an_explicit_pinned_machine() {
        let none = RuntimeRestrictions::parse(&[]).unwrap();
        // The raw restriction lookup alone does not enforce vendor policy.
        assert!(!none.allows("claude-code", "hawk"));
        assert!(none.allows("antigravity", "hawk"));
        assert!(none.allows_vendor_request("codex", "hawk"));
        for provider in ["claude-code", "antigravity"] {
            assert!(!none.allows_vendor_request(provider, "ovh"));
            assert!(!none.allows_vendor_request(provider, "hawk"));
            assert!(!none.allows_vendor_request(provider, "local"));
            let ovh = RuntimeRestrictions::parse(&[format!("{provider}=ovh")]).unwrap();
            assert!(ovh.allows_vendor_request(provider, "ovh"));
            assert!(!ovh.allows_vendor_request(provider, "hawk"));
            assert!(!ovh.allows_vendor_request(provider, "falcon"));
            // Controller-local bootstrap is never pinned unless named.
            assert!(!ovh.allows_vendor_request(provider, "local"));
        }
    }

    #[test]
    fn remote_only_policy_is_durable_and_enforces_both_ends() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path(), Some("ovh".into())).unwrap();
        let policy = Policy {
            agent_mode: Mode::Remote,
            hosts_projects: false,
            remote_targets: Some(vec!["hawk".into()]),
        };
        let saved = store
            .update("bootstrap", "ovh".into(), policy.clone(), true)
            .unwrap();
        assert!(saved.allows("ovh", "hawk"));
        assert!(!saved.allows("ovh", "ovh"));
        assert!(!saved.allows("ovh", "falcon"));
        assert!(!saved.allows("hawk", "ovh"));
        assert!(
            store
                .update("bootstrap", "ovh".into(), policy, false)
                .is_err()
        );
        let restart = Store::new(dir.path(), None).unwrap();
        assert_eq!(restart.snapshot().revision, saved.revision);
        assert!(!restart.snapshot().allows("ovh", "ovh"));
    }

    #[test]
    fn machine_floor_host_requires_policy_even_with_pins() {
        let pins = RuntimeRestrictions::from_host(&["claude-code=ovh".into()], None).unwrap();
        assert_eq!(
            pins.guard_b(Vendor::Anthropic, "ovh"),
            Err(Refusal::MissingPolicy)
        );
        assert!(pins.check("claude-code", "ovh").is_err());
        assert!(pins.check("matrix-pi-openai", "hawk").is_ok());
        for provider in ["matrix-pi", "matrix-pi-gemini", "claude-deepseek"] {
            for host in ["hawk", "ovh"] {
                assert!(pins.check(provider, host).is_err());
                assert!(!pins.can_await_evidence(provider, host, "unverified"));
            }
        }
    }

    #[tokio::test]
    async fn ultra_floor_enforces_pins_and_optional_ultra_policy_fail_closed() {
        let (base, prove) = test_host("test-ultra-ovh");
        let _link = prove();
        let bindings = [
            "matrix-pi-gemini=test-ultra-ovh".into(),
            "matrix-pi-gemini=hawk".into(),
            "matrix-pi-gemini=falcon".into(),
        ];
        // Without [vendor.google.runtime.ultra], both names fail closed even when pinned.
        let without_ultra = RuntimeRestrictions::with_test_inventory(&bindings, &base).unwrap();
        for provider in ["matrix-pi-gemini", "matrix-pi.google"] {
            assert!(without_ultra.check(provider, "test-ultra-ovh").is_err());
            assert!(!without_ultra.allows_vendor_request(provider, "test-ultra-ovh"));
        }

        // With [vendor.google.runtime.ultra], both names are admitted on authorized pinned hosts.
        let ultra_rule = "\n[vendor.google.runtime.ultra]\nrequire_all = [\"antigravity-runtime\"]\nrequire_network = \"ipv4_only_v1\"\nexactly_one_machine = false\n";
        let with_ultra =
            RuntimeRestrictions::with_test_inventory(&bindings, &format!("{base}{ultra_rule}"))
                .unwrap();
        for provider in ["matrix-pi-gemini", "matrix-pi.google"] {
            assert!(with_ultra.check(provider, "test-ultra-ovh").is_ok());
            assert!(with_ultra.allows_vendor_request(provider, "test-ultra-ovh"));
            assert!(with_ultra.check(provider, "unpinned").is_err());
        }
        // Unregistered method suffixes remain forbidden.
        for bad in ["matrix-pi.google.extra", "matrix-pi-gemini.extra"] {
            assert!(with_ultra.check(bad, "test-ultra-ovh").is_err());
        }
        // Missing pins fail closed even when the host policy has [vendor.google.runtime.ultra].
        let unpinned =
            RuntimeRestrictions::with_test_inventory(&[], &format!("{base}{ultra_rule}")).unwrap();
        for provider in ["matrix-pi-gemini", "matrix-pi.google"] {
            assert!(unpinned.check(provider, "test-ultra-ovh").is_err());
        }
    }
}
