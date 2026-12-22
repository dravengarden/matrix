//! Host-owned placement. No Machine name, hint or hello can supply an enrollment proof.
mod egress;
use super::{immutable::immutable_target, observation::valid_address};
use anyhow::{Result, ensure};
use cowboy_provider_sdk as sdk;
pub use egress::EgressConnection;
#[cfg(test)]
pub(crate) use egress::test_host;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    net::Ipv4Addr,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Vendor {
    Anthropic,
    Antigravity,
    GoogleUltra,
    Other,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Operation {
    Request,
    Runtime,
    Delivery,
    Apply,
    Catalog,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Refusal {
    MissingPolicy,
    PinMismatch,
    InvalidEvidence,
    ForbiddenSchema,
    FailedConfinement,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Outcome {
    operation: Operation,
    vendor: Vendor,
    guard_a: Option<Refusal>,
    guard_b: Option<Refusal>,
}

pub(super) fn record(
    operation: Operation,
    vendor: Vendor,
    a: bool,
    b: Result<(), Refusal>,
) -> bool {
    static COUNTS: LazyLock<Mutex<BTreeMap<Outcome, u64>>> = LazyLock::new(Mutex::default);
    let outcome = Outcome {
        operation,
        vendor,
        guard_a: (!a).then_some(Refusal::PinMismatch),
        guard_b: b.err(),
    };
    let allowed = a && b.is_ok();
    let count = {
        let mut counters = COUNTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let n = counters.entry(outcome).or_default();
        *n = n.saturating_add(1);
        *n
    };
    // Placement is asked again all the time. The count tells about those in between.
    if !allowed && count.is_power_of_two() {
        tracing::info!(?operation, ?vendor, guard_a = ?outcome.guard_a, guard_b = ?outcome.guard_b, divergent = a != b.is_ok(), count, "placement refused");
    }
    allowed
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
enum Tag {
    EgressOvh,
    Ipv4Static,
    AntigravityRuntime,
}
const VENDOR_FLOOR_REQUIRED: [(Vendor, &[Tag]); 2] = [
    (Vendor::Anthropic, &[Tag::EgressOvh, Tag::Ipv4Static]),
    (Vendor::Antigravity, &[Tag::AntigravityRuntime]),
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    version: u32,
    machines: BTreeMap<String, Machine>,
    vendor: Rules,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Machine {
    trusted_tags: Vec<Tag>,
    ipv4_egress: Option<Ipv4Addr>,
    floor_file_digest: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rules {
    anthropic: Rule,
    google: Google,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Google {
    runtime: Box<Runtime>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Runtime {
    antigravity: Rule,
    #[serde(default)]
    ultra: Option<Rule>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    require_all: Vec<Tag>,
    require_network: String,
    exactly_one_machine: bool,
}

fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
fn unique(tags: &[Tag]) -> bool {
    tags.iter().enumerate().all(|(i, t)| !tags[..i].contains(t))
}

impl Policy {
    fn parse(source: &str) -> Result<Self> {
        let policy: Self = toml::from_str(source).map_err(|error| {
            anyhow::anyhow!("invalid placement policy at byte range {:?}", error.span())
        })?;
        ensure!(policy.version == 1, "unsupported placement version");
        for (key, m) in &policy.machines {
            let optional = !m.trusted_tags.contains(&Tag::Ipv4Static);
            ensure!(
                digest(key)
                    && digest(&m.floor_file_digest)
                    && unique(&m.trusted_tags)
                    && m.ipv4_egress.map_or(optional, valid_address),
                "invalid placement enrollment"
            );
        }
        ensure!(
            policy
                .machines
                .values()
                .filter(|m| m.trusted_tags.contains(&Tag::EgressOvh))
                .count()
                == 1,
            "ambiguous or missing egress enrollment"
        );
        let required = VENDOR_FLOOR_REQUIRED.map(|(vendor, minimum)| {
            (
                vendor,
                minimum,
                policy.rule(vendor).expect("required vendor floor rule"),
            )
        });
        let ultra = policy
            .vendor
            .google
            .runtime
            .ultra
            .as_ref()
            .map(|rule| (Vendor::GoogleUltra, &[Tag::AntigravityRuntime][..], rule));
        for (vendor, minimum, rule) in required.into_iter().chain(ultra) {
            // Preserve the original single-OVH Antigravity selector. Multi-host
            // rules always need an explicit runtime tag, independent of egress.
            let legacy = vendor == Vendor::Antigravity
                && rule.exactly_one_machine
                && rule.require_all.contains(&Tag::EgressOvh);
            ensure!(
                (matches!(vendor, Vendor::Antigravity | Vendor::GoogleUltra)
                    || rule.exactly_one_machine)
                    && rule.require_network == "ipv4_only_v1"
                    && unique(&rule.require_all)
                    && (legacy || minimum.iter().all(|tag| rule.require_all.contains(tag))),
                "weak placement rule"
            );
            let matches = policy.machines.values().filter(|m| rule.matches(m)).count();
            ensure!(
                matches > 0 && (!rule.exactly_one_machine || matches == 1),
                "invalid placement enrollment count"
            );
        }
        Ok(policy)
    }

    fn rule(&self, vendor: Vendor) -> Option<&Rule> {
        match vendor {
            Vendor::Anthropic => Some(&self.vendor.anthropic),
            Vendor::Antigravity => Some(&self.vendor.google.runtime.antigravity),
            Vendor::GoogleUltra => self.vendor.google.runtime.ultra.as_ref(),
            Vendor::Other => unreachable!("ordinary vendors have no host rule"),
        }
    }

    fn verify(&self, vendor: Vendor, evidence: Option<&VerifiedEgress<'_>>) -> Result<(), Refusal> {
        if vendor == Vendor::Other {
            return Ok(());
        }
        let rule = self.rule(vendor).ok_or(Refusal::MissingPolicy)?;
        let proof = evidence.ok_or(Refusal::InvalidEvidence)?;
        let m = self
            .machines
            .get(proof.enrollment)
            .ok_or(Refusal::InvalidEvidence)?;
        let authorized = match vendor {
            Vendor::Anthropic => proof.authorized.anthropic,
            Vendor::Antigravity | Vendor::GoogleUltra => proof.authorized.google,
            Vendor::Other => unreachable!(),
        };
        if !authorized
            || !rule.matches(m)
            || !valid_address(proof.address)
            || m.ipv4_egress.is_some_and(|pin| pin != proof.address)
            || m.floor_file_digest != proof.digest
        {
            return Err(Refusal::InvalidEvidence);
        }
        if !proof.ipv4_only {
            return Err(Refusal::FailedConfinement);
        }
        Ok(())
    }
}
impl Rule {
    fn matches(&self, m: &Machine) -> bool {
        self.require_all
            .iter()
            .all(|tag| m.trusted_tags.contains(tag))
    }
}

// P3 alone can produce a current challenge-bound observation for the pinned connection.
struct VerifiedEgress<'a> {
    enrollment: &'a str,
    address: Ipv4Addr,
    digest: &'a str,
    ipv4_only: bool,
    authorized: super::observation::Authorization,
}

enum PolicySource {
    Host {
        path: PathBuf,
        target: PathBuf,
    },
    #[cfg(any(test, feature = "test-support"))]
    Fixture,
}
pub(super) struct PlacementFloor {
    source: PolicySource,
    policy: Policy,
}
impl std::fmt::Debug for PlacementFloor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PlacementFloor")
    }
}

impl PlacementFloor {
    pub(super) fn load(path: &Path) -> Result<Self> {
        let target = immutable_target(path)?;
        let policy = Policy::parse(&std::fs::read_to_string(&target)?)?;
        Ok(Self {
            source: PolicySource::Host {
                path: path.into(),
                target,
            },
            policy,
        })
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn fixture(text: &str) -> Result<Self> {
        Ok(Self {
            source: PolicySource::Fixture,
            policy: Policy::parse(text)?,
        })
    }

    pub(super) fn current(&self) -> bool {
        match &self.source {
            PolicySource::Host { path, target } => {
                immutable_target(path).is_ok_and(|p| p == *target)
                    && std::fs::File::open(target).is_ok()
            }
            #[cfg(any(test, feature = "test-support"))]
            PolicySource::Fixture => true,
        }
    }

    // For refusal classification only. This never establishes live evidence.
    pub(super) fn enrolled(&self, vendor: Vendor, key: &str) -> bool {
        self.current()
            && self.policy.rule(vendor).is_some_and(|rule| {
                super::observation::enrollment(key)
                    .ok()
                    .and_then(|digest| self.policy.machines.get(&digest))
                    .is_some_and(|machine| rule.matches(machine))
            })
    }

    pub(super) fn check(&self, vendor: Vendor, machine: &str) -> Result<(), Refusal> {
        if !self.current() {
            return Err(Refusal::MissingPolicy);
        }
        egress::verify(&self.policy, vendor, machine)
    }
}

// A typed prohibition, never a caller-provided pattern. Pi has exactly one
// approved Anthropic API-key contract. No OAuth version or subscription alias
// is eligible for admission, saving or projection.
const FORBIDDEN_SCHEMA_RUNTIME: (&str, &str) = ("matrix-pi", "anthropic");

/// A catalog entry proves only a declaration. Launch still requires an
/// independently verified supply, account, descriptor and placement.
fn unified_declaration(manifest: &sdk::ProviderManifest) -> bool {
    use crate::provider_service::ProviderAuthService;
    use sdk::backend::{CredentialKind, Custody, backend_parts};
    let Some(backends) = manifest.backends.as_deref() else {
        return false;
    };
    if !ProviderAuthService::supported_authentication("matrix-pi", &manifest.authentication)
        || !backends.iter().any(|b| b.available)
    {
        return false;
    }
    let mut seen = std::collections::BTreeSet::new();
    for backend in backends {
        let Some(("matrix-pi", key)) = backend_parts(&backend.id) else {
            return false;
        };
        let [method] = backend.methods.as_slice() else {
            return false;
        };
        let auth = &backend.projection;
        let schema = auth.portable_schema.as_str();
        if key != backend.vendor || !seen.insert(key) || method.credential_schema != schema {
            return false;
        }
        let provider = if key == "anthropic" {
            "matrix-pi-anthropic"
        } else {
            "matrix-pi"
        };
        if !ProviderAuthService::supported_authentication(provider, auth) {
            return false;
        }
        if key == "google" {
            if schema != "pi-google-ai-ultra-v1" || method.kind != CredentialKind::Subscription {
                return false;
            }
            continue;
        }
        let expected = match key {
            "anthropic" if method.id == "api-key" => "anthropic-api-key-v1",
            "openai" => "openai-api-key-v1",
            "deepseek" => "deepseek-api-key-v1",
            "cloudflare-workers-ai" => "ordinary-api-key-v1",
            _ if crate::supply::descriptor::ordinary_namespace(key) => "ordinary-api-key-v1",
            _ => return false,
        };
        if schema != expected
            || method.kind != CredentialKind::ApiKey
            || method.custody != Custody::Portable
            || !auth.required
            || auth.refresh != sdk::RefreshOwnership::Service
            || !matches!(auth.methods.as_slice(), [executor] if executor.id == method.id && executor.flow == sdk::AuthFlow::SecretInput)
        {
            return false;
        }
    }
    true
}

pub(crate) fn validate_signed_floor(manifest: &sdk::ProviderManifest) -> Result<()> {
    use crate::provider_service::ProviderAuthService;
    use sdk::backend::{CredentialKind, Custody, backend_parts, legacy_backend};
    let provider = manifest.id.as_str();
    let legacy = legacy_backend(provider);
    let auth_ok = |auth| ProviderAuthService::supported_authentication(provider, auth);
    let refuse = |reason| {
        record(Operation::Catalog, Vendor::Anthropic, true, Err(reason));
        anyhow::anyhow!("signed placement contract refused: {reason:?}")
    };
    if provider == "matrix-pi" {
        return unified_declaration(manifest)
            .then_some(())
            .ok_or_else(|| refuse(Refusal::ForbiddenSchema));
    }
    if crate::supply::signed_package(provider, &manifest.authentication.portable_schema).is_err()
        || !auth_ok(&manifest.authentication)
    {
        return Err(refuse(Refusal::ForbiddenSchema));
    }
    for backend in manifest.backends.iter().flatten() {
        let (runtime, vendor) =
            backend_parts(&backend.id).ok_or_else(|| refuse(Refusal::InvalidEvidence))?;
        if vendor != backend.vendor
            || ((vendor == "anthropic" || vendor == "google" || runtime == "antigravity")
                && legacy != Some(&backend.id))
        {
            return Err(refuse(Refusal::InvalidEvidence));
        }
        let schema_ok =
            |schema: &str| ProviderAuthService::supported_backend_schema(&backend.id, schema);
        if !auth_ok(&backend.projection)
            || !schema_ok(&backend.projection.portable_schema)
            || backend
                .methods
                .iter()
                .any(|method| !schema_ok(&method.credential_schema))
        {
            return Err(refuse(Refusal::ForbiddenSchema));
        }
        if (runtime, vendor) == FORBIDDEN_SCHEMA_RUNTIME
            && !matches!(backend.methods.as_slice(),[method] if method.kind==CredentialKind::ApiKey
                && method.custody==Custody::Portable && method.id=="api-key"
                && method.credential_schema==backend.projection.portable_schema)
        {
            return Err(refuse(Refusal::ForbiddenSchema));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn fixture() -> String {
        format!(
            r#"version = 1
[machines."{}"]
trusted_tags = ["egress-ovh","ipv4-static"]
ipv4_egress = "192.0.2.42"
floor_file_digest = "{}"
[vendor.anthropic]
require_all = ["egress-ovh","ipv4-static"]
require_network = "ipv4_only_v1"
exactly_one_machine = true
[vendor.google.runtime.antigravity]
require_all = ["egress-ovh"]
require_network = "ipv4_only_v1"
exactly_one_machine = true
"#,
            "a".repeat(64),
            "b".repeat(64)
        )
    }

    pub(super) fn multi_host() -> String {
        format!(
            r#"version = 1
[machines."{}"]
trusted_tags = ["egress-ovh","ipv4-static","antigravity-runtime"]
ipv4_egress = "40.160.141.233"
floor_file_digest = "{}"
[machines."{}"]
trusted_tags = ["antigravity-runtime"]
floor_file_digest = "{}"
[machines."{}"]
trusted_tags = ["antigravity-runtime"]
floor_file_digest = "{}"
[vendor.anthropic]
require_all = ["egress-ovh","ipv4-static"]
require_network = "ipv4_only_v1"
exactly_one_machine = true
[vendor.google.runtime.antigravity]
require_all = ["antigravity-runtime"]
require_network = "ipv4_only_v1"
exactly_one_machine = false
"#,
            "a".repeat(64),
            "b".repeat(64),
            "c".repeat(64),
            "d".repeat(64),
            "e".repeat(64),
            "f".repeat(64)
        )
    }

    #[test]
    fn antigravity_host_set_cannot_relax_anthropic_or_static_pins() {
        let s = multi_host();
        Policy::parse(&s).unwrap();
        for invalid in [
            s.replace("true", "false"),
            s.replace("false", "true"),
            s.replace("ipv4_egress = \"40.160.141.233\"\n", ""),
            s.replace("40.160.141.233", "127.0.0.1"),
            s.replace(
                r#"require_all = ["egress-ovh","ipv4-static"]"#,
                r#"require_all = ["ipv4-static"]"#,
            ),
            s.replace(
                r#"require_all = ["egress-ovh","ipv4-static"]"#,
                r#"require_all = ["egress-ovh"]"#,
            ),
            s.replace(
                r#"require_all = ["antigravity-runtime"]"#,
                r#"require_all = ["egress-ovh"]"#,
            ),
            s.replace(
                r#"trusted_tags = ["antigravity-runtime"]"#,
                r#"trusted_tags = ["antigravity-runtime","egress-ovh"]"#,
            ),
            s.replace(
                r#"trusted_tags = ["antigravity-runtime"]"#,
                r#"trusted_tags = ["antigravity-runtime","ipv4-static"]"#,
            ),
            s.replace(r#","antigravity-runtime""#, "").replace(
                r#"trusted_tags = ["antigravity-runtime"]"#,
                "trusted_tags = []",
            ),
            s.replace(
                "ipv4_only_v1\"\nexactly_one_machine = false",
                "default\"\nexactly_one_machine = false",
            ),
        ] {
            assert!(Policy::parse(&invalid).is_err(), "{invalid}");
        }
        let pinned = s.replacen(
            r#"trusted_tags = ["antigravity-runtime"]"#,
            "trusted_tags = [\"antigravity-runtime\"]\nipv4_egress = \"192.168.0.96\"",
            1,
        );
        let policy = Policy::parse(&pinned).unwrap();
        let mut proof = VerifiedEgress {
            enrollment: &"c".repeat(64),
            digest: &"d".repeat(64),
            address: "192.168.0.96".parse().unwrap(),
            ipv4_only: true,
            authorized: super::super::observation::Authorization {
                anthropic: true,
                google: true,
            },
        };
        assert!(policy.verify(Vendor::Antigravity, Some(&proof)).is_ok());
        proof.address = "192.168.0.57".parse().unwrap();
        assert!(policy.verify(Vendor::Antigravity, Some(&proof)).is_err());
    }

    #[test]
    fn scoped_egress_optional_ultra_reader() {
        let text = multi_host();
        let without_ultra = Policy::parse(&text).unwrap();
        assert!(without_ultra.vendor.google.runtime.ultra.is_none());
        let ovh_proof = VerifiedEgress {
            enrollment: &"a".repeat(64),
            digest: &"b".repeat(64),
            address: "40.160.141.233".parse().unwrap(),
            ipv4_only: true,
            authorized: super::super::observation::Authorization {
                anthropic: true,
                google: true,
            },
        };
        // Absent [vendor.google.runtime.ultra] preserves backward-compatible parsing
        // while failing closed for Vendor::GoogleUltra.
        assert_eq!(
            without_ultra.verify(Vendor::GoogleUltra, Some(&ovh_proof)),
            Err(Refusal::MissingPolicy)
        );
        assert!(
            without_ultra
                .verify(Vendor::Antigravity, Some(&ovh_proof))
                .is_ok()
        );

        let rule = &text[text.find("[vendor.google.runtime.antigravity]").unwrap()..];
        let ultra = rule.replace(".antigravity]", ".ultra]");
        let with_ultra = Policy::parse(&format!("{text}{ultra}")).unwrap();
        assert!(with_ultra.vendor.google.runtime.ultra.is_some());
        for (slot, digest, address) in [
            ("a", "b", "40.160.141.233"),
            ("c", "d", "192.168.0.96"),
            ("e", "f", "192.168.0.57"),
        ] {
            let proof = VerifiedEgress {
                enrollment: &slot.repeat(64),
                digest: &digest.repeat(64),
                address: address.parse().unwrap(),
                ipv4_only: true,
                authorized: super::super::observation::Authorization {
                    anthropic: true,
                    google: true,
                },
            };
            assert!(with_ultra.verify(Vendor::GoogleUltra, Some(&proof)).is_ok());
            // WARP outage (authorized.google == false) blocks GoogleUltra without affecting Anthropic.
            let warp_down = VerifiedEgress {
                authorized: super::super::observation::Authorization {
                    anthropic: true,
                    google: false,
                },
                ..proof
            };
            assert_eq!(
                with_ultra.verify(Vendor::GoogleUltra, Some(&warp_down)),
                Err(Refusal::InvalidEvidence)
            );
            assert_eq!(
                with_ultra
                    .verify(Vendor::Anthropic, Some(&warp_down))
                    .is_ok(),
                slot == "a"
            );
            let unconfined = VerifiedEgress {
                ipv4_only: false,
                ..proof
            };
            assert_eq!(
                with_ultra.verify(Vendor::GoogleUltra, Some(&unconfined)),
                Err(Refusal::FailedConfinement)
            );
        }
        assert!(
            Policy::parse(&format!(
                "{text}{}",
                ultra.replace("ipv4_only_v1", "default")
            ))
            .is_err()
        );
        assert!(
            Policy::parse(&format!(
                "{text}{}",
                ultra.replace("antigravity-runtime", "egress-ovh")
            ))
            .is_err()
        );
    }

    #[test]
    fn closed_policy_and_unique_inventory() {
        let s = fixture();
        Policy::parse(&s).unwrap();
        for (from, to) in [
            ("version = 1", "version = 2"),
            ("version = 1", "version = 1\nextra = true"),
            ("version = 1", "version = 1\nversion = 1"),
            ("egress-ovh", "*"),
            ("egress-ovh", "egress-.*"),
            ("ipv4-static", "egress-ovh"),
            ("192.0.2.42", "::1"),
            ("ipv4_only_v1", "default"),
            ("true", "false"),
            (
                "require_all = [\"egress-ovh\",\"ipv4-static\"]",
                "require_all = [\"egress-ovh\"]",
            ),
            ("require_all = [\"egress-ovh\"]", "require_all = []"),
            ("vendor.anthropic", "vendor.unknown"),
            ("vendor.google.runtime.antigravity", "vendor.google"),
            (&"a".repeat(64), "ovh"),
            (&"b".repeat(64), "digest"),
        ] {
            assert!(
                Policy::parse(&s.replace(from, to)).is_err(),
                "{from} -> {to}"
            )
        }
        let second = s
            .split_once("[machines")
            .unwrap()
            .1
            .split_once("[vendor")
            .unwrap()
            .0;
        assert!(
            Policy::parse(&format!(
                "{s}[machines{}",
                second.replace(&"a".repeat(64), &"c".repeat(64))
            ))
            .is_err()
        );
        assert!(
            Policy::parse(&s.replace(
                &s[s.find("[vendor.anthropic]").unwrap()..s.find("[vendor.google").unwrap()],
                ""
            ))
            .is_err()
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("placement.toml");
        assert!(PlacementFloor::load(&path).is_err());
        std::fs::write(&path, s).unwrap();
        assert!(PlacementFloor::load(&path).is_err());
    }

    #[test]
    fn same_machine_name_cannot_replace_enrollment_or_evidence() {
        use super::super::RuntimeRestrictions;
        let pins = RuntimeRestrictions::parse(&["claude-code=ovh".into()]).unwrap();
        let policy = Policy::parse(&fixture()).unwrap();
        let mut proof = VerifiedEgress {
            enrollment: &"a".repeat(64),
            digest: &"b".repeat(64),
            address: "192.0.2.42".parse().unwrap(),
            ipv4_only: true,
            authorized: super::super::observation::Authorization {
                anthropic: true,
                google: true,
            },
        };
        for machine in ["ovh", "hawk"] {
            for key in ["a", "c"] {
                let enrollment = key.repeat(64);
                let current = VerifiedEgress {
                    enrollment: &enrollment,
                    ..proof
                };
                let a = pins.pinned("claude-code", machine);
                let b = policy.verify(Vendor::Anthropic, Some(&current));
                assert_eq!(
                    record(Operation::Runtime, Vendor::Anthropic, a, b),
                    machine == "ovh" && key == "a"
                );
            }
        }
        for vendor in [Vendor::Anthropic, Vendor::Antigravity] {
            assert_eq!(policy.verify(vendor, None), Err(Refusal::InvalidEvidence));
            assert!(policy.verify(vendor, Some(&proof)).is_ok());
        }
        proof.ipv4_only = false;
        assert_eq!(
            policy.verify(Vendor::Anthropic, Some(&proof)),
            Err(Refusal::FailedConfinement)
        );
        proof.ipv4_only = true;
        proof.digest = "wrong";
        assert_eq!(
            policy.verify(Vendor::Anthropic, Some(&proof)),
            Err(Refusal::InvalidEvidence)
        );
    }
}
