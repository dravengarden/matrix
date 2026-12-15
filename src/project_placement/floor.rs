//! Host-owned placement. No Machine name, hint or hello can supply an enrollment proof.
use anyhow::{Result, ensure};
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
    if !allowed {
        tracing::info!(?operation, ?vendor, guard_a = ?outcome.guard_a, guard_b = ?outcome.guard_b, divergent = a != b.is_ok(), count, "placement refused");
    }
    allowed
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
enum Tag {
    EgressOvh,
    Ipv4Static,
}
const VENDOR_FLOOR_REQUIRED: [(Vendor, &[Tag]); 2] = [
    (Vendor::Anthropic, &[Tag::EgressOvh, Tag::Ipv4Static]),
    (Vendor::Antigravity, &[Tag::EgressOvh]),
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
    ipv4_egress: Ipv4Addr,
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
    runtime: Runtime,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Runtime {
    antigravity: Rule,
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
            let ip = m.ipv4_egress;
            ensure!(
                digest(key)
                    && digest(&m.floor_file_digest)
                    && unique(&m.trusted_tags)
                    && !(ip.is_unspecified()
                        || ip.is_multicast()
                        || ip.is_loopback()
                        || ip.is_broadcast()
                        || ip.is_link_local()),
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
        for (vendor, minimum) in VENDOR_FLOOR_REQUIRED {
            let rule = policy.rule(vendor);
            ensure!(
                rule.exactly_one_machine
                    && rule.require_network == "ipv4_only_v1"
                    && unique(&rule.require_all)
                    && minimum.iter().all(|tag| rule.require_all.contains(tag)),
                "weak placement rule"
            );
            ensure!(
                policy.machines.values().filter(|m| rule.matches(m)).count() == 1,
                "placement requires one enrollment"
            );
        }
        Ok(policy)
    }

    fn rule(&self, vendor: Vendor) -> &Rule {
        match vendor {
            Vendor::Anthropic => &self.vendor.anthropic,
            Vendor::Antigravity => &self.vendor.google.runtime.antigravity,
            Vendor::Other => unreachable!("ordinary vendors have no host rule"),
        }
    }

    fn verify(&self, vendor: Vendor, evidence: Option<&VerifiedEgress<'_>>) -> Result<(), Refusal> {
        if vendor == Vendor::Other {
            return Ok(());
        }
        let proof = evidence.ok_or(Refusal::InvalidEvidence)?;
        let m = self
            .machines
            .get(proof.enrollment)
            .ok_or(Refusal::InvalidEvidence)?;
        if !self.rule(vendor).matches(m)
            || m.ipv4_egress != proof.address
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
}

pub(super) struct PlacementFloor {
    path: PathBuf,
    target: PathBuf,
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
            path: path.into(),
            target,
            policy,
        })
    }

    pub(super) fn check(&self, vendor: Vendor) -> Result<(), Refusal> {
        // Replacement requires a new launch. Never keep authorizing against a stale file.
        if !immutable_target(&self.path).is_ok_and(|p| p == self.target)
            || std::fs::File::open(&self.target).is_err()
        {
            return Err(Refusal::MissingPolicy);
        }
        self.policy.verify(vendor, None)
    }
}

// Walk each link, including intermediate directories, before trusting the final store path.
#[cfg(unix)]
fn immutable_target(path: &Path) -> Result<PathBuf> {
    use std::{fs, os::unix::fs::MetadataExt, path::Component};
    ensure!(path.is_absolute(), "placement path must be absolute");
    let mut pending = path.to_path_buf();
    'resolve: for _ in 0..40 {
        let mut resolved = PathBuf::new();
        let mut parts = pending.components();
        while let Some(part) = parts.next() {
            if part == Component::ParentDir {
                resolved.pop();
                continue;
            }
            resolved.push(part);
            let meta = fs::symlink_metadata(&resolved)?;
            ensure!(meta.uid() == 0, "untrusted placement owner");
            if meta.is_symlink() {
                let link = fs::read_link(&resolved)?;
                resolved.pop();
                pending = resolved.join(link).join(parts.as_path());
                continue 'resolve;
            }
            // NixOS uses a sticky, group-writable store root. Only root can replace
            // its root-owned entries. All descendants must be immutable.
            let store = Path::new("/nix/store");
            let mode = meta.mode();
            ensure!(
                mode & 0o022 == 0 || (resolved == store && mode & 0o1002 == 0o1000),
                "writable placement path"
            );
            if resolved.starts_with(store) && resolved != store {
                ensure!(mode & 0o222 == 0, "mutable placement target");
            }
        }
        ensure!(
            resolved.starts_with("/nix/store") && resolved.is_file(),
            "expected immutable placement store file"
        );
        return Ok(resolved);
    }
    anyhow::bail!("too many placement links")
}

#[cfg(not(unix))]
fn immutable_target(_: &Path) -> Result<PathBuf> {
    anyhow::bail!("placement ownership unavailable")
}

// A typed prohibition, never a caller-provided pattern. Pi has exactly one
// approved Anthropic API-key contract. No OAuth version or subscription alias
// is eligible for admission, saving or projection.
const FORBIDDEN_SCHEMA_RUNTIME: (&str, &str) = ("matrix-pi", "anthropic");

pub(crate) fn validate_signed_floor(
    manifest: &cowboy_provider_sdk::ProviderManifest,
) -> Result<()> {
    use crate::provider_service::ProviderAuthService;
    use cowboy_provider_sdk::backend::{CredentialKind, Custody, backend_parts, legacy_backend};
    let provider = manifest.id.as_str();
    let legacy = legacy_backend(provider);
    let auth_ok = |auth| ProviderAuthService::supported_authentication(provider, auth);
    let refuse = |reason| {
        record(Operation::Catalog, Vendor::Anthropic, true, Err(reason));
        anyhow::anyhow!("signed placement contract refused: {reason:?}")
    };
    if crate::supply::signed_package(provider, &manifest.authentication.portable_schema).is_err()
        || !auth_ok(&manifest.authentication)
    {
        return Err(refuse(Refusal::ForbiddenSchema));
    }
    for backend in manifest.backends.iter().flatten() {
        let (runtime, vendor) =
            backend_parts(&backend.id).ok_or_else(|| refuse(Refusal::InvalidEvidence))?;
        if vendor != backend.vendor
            || ((vendor == "anthropic" || runtime == "antigravity") && legacy != Some(&backend.id))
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
    fn fixture() -> String {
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
