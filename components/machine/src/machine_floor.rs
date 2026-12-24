//! Independent resident policy. A bad launch argument leaves a denial in place
//! for the lifetime of the resident. A new store generation requires restart.
mod egress;
#[cfg(test)]
pub(crate) use egress::with_profile;
pub(crate) use egress::{egress_args, scoped};
mod immutable;
mod observation;
pub mod p10_runtime;
pub mod process;
mod witness;
use anyhow::{Context, Result, ensure};
use cowboy_provider_sdk::{
    self as sdk, ProviderManifest, RuntimeNetworkPolicy,
    backend::{CredentialKind, Custody, backend_parts, legacy_backend},
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    net::Ipv4Addr,
    path::{Path, PathBuf},
    sync::OnceLock,
};
pub(crate) use witness::Witness;

pub const PROPERTY: &str = "--property=RestrictAddressFamilies=AF_INET AF_UNIX AF_NETLINK";
pub const UNSET: &str = "--property=UnsetEnvironment=HTTP_PROXY HTTPS_PROXY ALL_PROXY NO_PROXY http_proxy https_proxy all_proxy no_proxy FTP_PROXY ftp_proxy CLAUDE_CODE_HTTP_PROXY CLAUDE_CODE_HTTPS_PROXY ANTHROPIC_BASE_URL ANTHROPIC_CUSTOM_HEADERS NODE_TLS_REJECT_UNAUTHORIZED";
#[derive(Deserialize, Copy, Clone, PartialEq, Eq, Ord, PartialOrd)]
#[serde(rename_all = "lowercase")]
enum Vendor {
    Anthropic,
    Google,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    ipv4_egress: Option<Ipv4Addr>,
    require_network: String,
    #[serde(default)]
    egress_profile: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    version: u32,
    enrollment_key_sha256: String,
    deny_vendors: Vec<Vendor>,
    #[serde(default)]
    vendor: BTreeMap<Vendor, Rule>,
    #[serde(default)]
    egress_profiles: BTreeMap<String, egress::Profile>,
    /// Optional root-owned P10 Machine enforcement switch (`DefaultOff` when omitted).
    #[serde(default)]
    p10_enforcement: bool,
}
impl Policy {
    fn parse(source: &str, key: &str) -> Result<Self> {
        let p: Self = toml::from_str(source)
            .map_err(|error| anyhow::anyhow!("invalid machine floor at {:?}", error.span()))?;
        ensure!(
            p.version == 1
                && key.len() == 64
                && key
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                && p.enrollment_key_sha256 == key,
            "invalid floor enrollment"
        );
        for (i, v) in p.deny_vendors.iter().enumerate() {
            ensure!(!p.deny_vendors[..i].contains(v), "duplicate denial");
        }
        for (vendor, rule) in &p.vendor {
            // Only a Google-only LAN floor may omit its local route pin.
            let optional = *vendor == Vendor::Google
                && p.deny_vendors.contains(&Vendor::Anthropic)
                && !p.vendor.contains_key(&Vendor::Anthropic);
            ensure!(
                rule.require_network == "ipv4_only_v1"
                    && rule
                        .ipv4_egress
                        .map_or(optional, observation::valid_address),
                "invalid vendor rule"
            );
        }
        p.validate_profiles()?;
        Ok(p)
    }
    fn authorization(&self, ip: Ipv4Addr) -> observation::Authorization {
        observation::Authorization {
            anthropic: self.allows(Vendor::Anthropic, ip),
            google: self.allows(Vendor::Google, ip),
        }
    }
    fn allows(&self, v: Vendor, ip: Ipv4Addr) -> bool {
        observation::valid_address(ip)
            && !self.deny_vendors.contains(&v)
            && self.profile(v).is_none_or(egress::Profile::healthy)
            && self
                .vendor
                .get(&v)
                .is_some_and(|rule| rule.ipv4_egress.is_none_or(|pin| pin == ip))
    }
}
struct Floor {
    path: PathBuf,
    target: PathBuf,
    policy: Policy,
    digest: String,
}
static FLOOR: OnceLock<Option<Floor>> = OnceLock::new();
// Simulate a configured but unreadable policy without mutating other tests' resident.
#[cfg(test)]
tokio::task_local!(pub(crate) static MISSING_POLICY: ());
#[cfg(test)]
tokio::task_local!(pub(crate) static TEST_ADMITTED_VENDOR: &'static str);
pub fn configured() -> bool {
    #[cfg(test)]
    if TEST_ADMITTED_VENDOR.try_with(|_| ()).is_ok() {
        return true;
    }
    #[cfg(test)]
    if MISSING_POLICY.try_with(|_| ()).is_ok() {
        return true;
    }
    !cfg!(test) || FLOOR.get().is_some()
}
pub fn install(path: Option<&Path>, key: &str) -> Result<()> {
    let value = path.and_then(|path| Floor::load(path, key).ok());
    let p10_enabled = value.as_ref().is_some_and(|f| f.policy.p10_enforcement);
    if value.is_none() {
        tracing::warn!("Machine floor unavailable, refusing vendor work");
    }
    ensure!(FLOOR.set(value).is_ok(), "duplicate machine floor");
    p10_runtime::set_enforcement_mode(if p10_enabled {
        crate::matrix_policy_floor::EnforcementMode::Active
    } else {
        crate::matrix_policy_floor::EnforcementMode::DefaultOff
    });
    if p10_enabled {
        p10_runtime::ensure_resident_watchdog_started();
    }
    Ok(())
}
impl Floor {
    fn load(path: &Path, key: &str) -> Result<Self> {
        let target = immutable::immutable_target(path)?;
        let source = std::fs::read_to_string(&target)?;
        Ok(Self {
            path: path.into(),
            target,
            policy: Policy::parse(&source, &observation::enrollment(key)?)?,
            digest: format!("{:x}", Sha256::digest(source)),
        })
    }
    fn current() -> Result<&'static Self> {
        let f = FLOOR
            .get()
            .and_then(Option::as_ref)
            .context("machine_floor_missing_policy")?;
        ensure!(
            immutable::immutable_target(&f.path).ok().as_ref() == Some(&f.target)
                && std::fs::File::open(&f.target).is_ok(),
            "machine_floor_stale"
        );
        Ok(f)
    }
}
// Only a verified host policy can request destructive reconciliation.
// Route, probe and read errors inhibit use but cannot erase custody.
pub(crate) fn custody_denied(id: &str) -> bool {
    #[cfg(test)]
    if DENIED_POLICY.try_with(|_| ()).is_ok() {
        return true;
    }
    let Some(vendor) = vendor(id) else {
        return false;
    };
    let Some(Some(floor)) = FLOOR.get() else {
        return false;
    };
    let denied = |p: &Policy| p.deny_vendors.contains(&vendor) || !p.vendor.contains_key(&vendor);
    if denied(&floor.policy) {
        return true;
    }
    let Ok(target) = immutable::immutable_target(&floor.path) else {
        return false;
    };
    target != floor.target
        && std::fs::read_to_string(target)
            .ok()
            .and_then(|s| Policy::parse(&s, &floor.policy.enrollment_key_sha256).ok())
            .is_some_and(|p| denied(&p))
}
#[cfg(test)]
tokio::task_local!(pub(crate) static DENIED_POLICY: ());
fn vendor(id: &str) -> Option<Vendor> {
    match id {
        "claude-code"
        | "claude-code.anthropic"
        | "claude-code.anthropic.subscription"
        | "matrix-pi-anthropic"
        | "matrix-pi.anthropic" => Some(Vendor::Anthropic),
        "antigravity" | "antigravity.google" | "matrix-pi-gemini" | "matrix-pi.google" => {
            Some(Vendor::Google)
        }
        _ => None,
    }
}
pub fn required(id: &str) -> bool {
    configured() && vendor(id).is_some()
}
pub fn allows_host_cgroup_confinement(id: &str) -> bool {
    matches!(vendor(id), Some(Vendor::Google)) && !scoped(id)
}
pub(crate) fn current_floor_digest() -> Option<String> {
    #[cfg(test)]
    if let Ok(v) = TEST_ADMITTED_VENDOR.try_with(|v| *v) {
        return Some(format!("test-floor-digest-{v}"));
    }
    Floor::current().ok().map(|f| f.digest.clone())
}
#[cfg(test)]
pub(crate) fn parse_p10_enforcement_for_test(source: &str, key: &str) -> Result<bool> {
    Ok(Policy::parse(source, key)?.p10_enforcement)
}
pub(crate) fn vendor_of(id: &str) -> Option<process::lease_watchdog::LeaseVendor> {
    match vendor(id) {
        Some(Vendor::Anthropic) => Some(process::lease_watchdog::LeaseVendor::Anthropic),
        Some(Vendor::Google) => Some(process::lease_watchdog::LeaseVendor::Google),
        None => None,
    }
}
pub fn check(id: &str) -> Result<()> {
    #[cfg(test)]
    if TEST_ADMITTED_VENDOR
        .try_with(|allowed| *allowed == id)
        .unwrap_or(false)
    {
        return Ok(());
    }
    if configured()
        && let Some(v) = vendor(id)
    {
        let f = Floor::current()?;
        ensure!(
            f.policy.allows(v, witness::address()?) && witness::capable(),
            "machine_floor_invalid_evidence"
        );
    }
    Ok(())
}
const FORBIDDEN_SCHEMA_RUNTIME: (&str, &str) = ("matrix-pi", "anthropic");
fn reserved(schema: &str) -> bool {
    schema
        .split(['-', '_', '.'])
        .any(|part| part == "anthropic")
        || schema.starts_with("claude-code-auth")
        || schema.starts_with("claude-config")
}
fn supported_auth(backend: Option<&str>, auth: &sdk::AuthenticationContract) -> bool {
    let pair = (
        auth.portable_schema.as_str(),
        auth.projection_schema.as_str(),
    );
    match backend {
        Some("matrix-pi.anthropic") => {
            pair == ("anthropic-api-key-v1", "matrix-pi-anthropic-env-v1")
                && auth.required
                && auth.refresh == sdk::RefreshOwnership::Service
                && matches!(auth.methods.as_slice(),[method] if method.id=="api-key" && method.flow==sdk::AuthFlow::SecretInput && matches!(&method.executor,sdk::AuthExecutor::SecretInputV1{bundle_key,..} if bundle_key=="api_key"))
        }
        Some("claude-code.anthropic") => pair == ("claude-code-auth-v1", "claude-config-v1"),
        Some("matrix-pi.google") => pair == ("pi-google-ai-ultra-v1", "matrix-pi-gemini-home-v1"),
        _ => !reserved(pair.0) && !reserved(pair.1),
    }
}
pub(crate) fn worker_contract(
    m: &ProviderManifest,
    launch: &crate::runtime_wire::StartSession,
) -> Result<()> {
    ensure!(
        m.id == launch.provider
            && m.version == launch.provider_version
            && Some(&m.runtime.behavior) == launch.provider_behavior.as_ref()
            && classify(m)?.is_some(),
        "machine_floor_invalid_generation"
    );
    Ok(())
}
fn classify(m: &ProviderManifest) -> Result<Option<Vendor>> {
    let id = m.id.as_str();
    let legacy = legacy_backend(id);
    ensure!(
        supported_auth(legacy, &m.authentication),
        "machine_floor_forbidden_schema"
    );
    for b in m.backends.iter().flatten() {
        let (runtime, v) = backend_parts(&b.id).context("machine_floor_invalid_backend")?;
        ensure!(
            supported_auth(legacy, &b.projection)
                && b.methods.iter().all(|method| if v == "anthropic" {
                    method.credential_schema == b.projection.portable_schema
                } else {
                    !reserved(&method.credential_schema)
                }),
            "machine_floor_forbidden_schema"
        );
        if (runtime, v) == FORBIDDEN_SCHEMA_RUNTIME {
            ensure!(
                b.projection.portable_schema == "anthropic-api-key-v1"
                    && b.projection.projection_schema == "matrix-pi-anthropic-env-v1"
                    && matches!(b.methods.as_slice(),[method] if method.kind==CredentialKind::ApiKey && method.custody==Custody::Portable && method.id=="api-key" && method.credential_schema=="anthropic-api-key-v1"),
                "machine_floor_forbidden_schema"
            );
        }
        ensure!(
            v == b.vendor
                && (!(v == "anthropic" || runtime == "antigravity" || vendor(id).is_some())
                    || legacy == Some(b.id.as_str())),
            "machine_floor_unmapped_backend"
        );
    }
    Ok(vendor(id))
}
pub(crate) fn is_ipv4_only(policy: Option<RuntimeNetworkPolicy>) -> bool {
    policy == Some(RuntimeNetworkPolicy::Ipv4OnlyV1)
}
pub fn network(m: &ProviderManifest) -> Result<Option<RuntimeNetworkPolicy>> {
    let floor = classify(m)?;
    check(&m.id)?;
    Ok(effective(
        m.runtime.network,
        configured() && floor.is_some(),
    ))
}
fn effective(
    declared: Option<RuntimeNetworkPolicy>,
    required: bool,
) -> Option<RuntimeNetworkPolicy> {
    declared.or(required.then_some(RuntimeNetworkPolicy::Ipv4OnlyV1))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> String {
        format!(
            r#"version = 1
enrollment_key_sha256 = "{}"
deny_vendors = []
[vendor.anthropic]
ipv4_egress = "192.0.2.42"
require_network = "ipv4_only_v1"
"#,
            "a".repeat(64)
        )
    }
    #[test]
    fn antigravity_lan_requires_local_google_policy_and_denies_anthropic() {
        let key = "a".repeat(64);
        let parse = |text: &str| Policy::parse(text, &key);
        let header = format!(
            "version = 1\nenrollment_key_sha256 = \"{key}\"\ndeny_vendors = [\"anthropic\"]\n"
        );
        let lan = format!("{header}[vendor.google]\nrequire_network = \"ipv4_only_v1\"\n");
        let policy = parse(&lan).unwrap();
        for address in ["192.168.1.10", "192.168.1.11"] {
            let ip = address.parse().unwrap();
            assert!(policy.allows(Vendor::Google, ip));
            assert!(!policy.allows(Vendor::Anthropic, ip));
            assert!(!parse(&header).unwrap().authorization(ip).google);
            assert!(policy.authorization(ip).google);
            assert!(!policy.authorization(ip).anthropic);
            assert!(
                !parse(&lan.replace("[\"anthropic\"]", "[\"anthropic\",\"google\"]"))
                    .unwrap()
                    .allows(Vendor::Google, ip)
            );
        }
        assert!(!policy.allows(Vendor::Google, Ipv4Addr::LOCALHOST));
        assert!(parse(&lan.replace("ipv4_only_v1", "default")).is_err());
        assert!(parse(&lan.replace("vendor.google", "vendor.anthropic")).is_err());
        assert!(parse(&fixture().replace("ipv4_egress = \"192.0.2.42\"\n", "")).is_err());
        let ovh = format!(
            "{}[vendor.google]\nrequire_network = \"ipv4_only_v1\"\n",
            fixture()
        );
        assert!(parse(&ovh).is_err());
        let pinned = parse(&(ovh + "ipv4_egress = \"192.0.2.42\"\n")).unwrap();
        for vendor in [Vendor::Anthropic, Vendor::Google] {
            assert!(pinned.allows(vendor, "192.0.2.42".parse().unwrap()));
            assert!(!pinned.allows(vendor, "192.168.1.10".parse().unwrap()));
        }
    }

    #[test]
    fn closed_host_policy_and_deny_wins() {
        let key = "a".repeat(64);
        let source = fixture();
        let parse = |text: &str| Policy::parse(text, &key);
        let p = parse(&source).unwrap();
        let ip = "192.0.2.42".parse().unwrap();
        assert!(p.allows(Vendor::Anthropic, ip));
        assert!(!p.allows(Vendor::Google, ip));
        assert!(!p.allows(Vendor::Anthropic, Ipv4Addr::LOCALHOST));
        assert!(
            !parse(&source.replace("[]", "[\"anthropic\"]"))
                .unwrap()
                .allows(Vendor::Anthropic, ip)
        );
        for (old, new) in [
            ("version = 1", "version = 2"),
            ("[]", "[\"*\"]"),
            ("[]", "[\"anthropic\",\"anthropic\"]"),
            ("vendor.anthropic", "vendor.unknown"),
            ("ipv4_only_v1", "default"),
            ("ipv4_egress", "other"),
            ("192.0.2.42", "127.0.0.1"),
            ("deny_vendors", "allow_vendors"),
        ] {
            assert!(parse(&source.replace(old, new)).is_err());
        }
        assert!(Policy::parse(&source, &"b".repeat(64)).is_err());
        assert!(parse(&(source + "unknown = 1")).is_err());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("policy");
        assert!(immutable::immutable_target(&path).is_err());
        std::fs::write(&path, fixture()).unwrap();
        assert!(immutable::immutable_target(&path).is_err());
    }
    #[test]
    fn machine_floor_mandatory_even_without_manifest_network() {
        assert_eq!(
            effective(None, true),
            Some(RuntimeNetworkPolicy::Ipv4OnlyV1)
        );
        assert_eq!(effective(None, false), None);
        assert_eq!(
            PROPERTY,
            "--property=RestrictAddressFamilies=AF_INET AF_UNIX AF_NETLINK"
        );
        assert!(vendor("claude-deepseek").is_none());
        assert!(vendor("claude-code.anthropic.subscription") == Some(Vendor::Anthropic));
        assert!(allows_host_cgroup_confinement("antigravity"));
        assert!(allows_host_cgroup_confinement("antigravity.google"));
        assert!(!allows_host_cgroup_confinement("claude-code"));
        assert!(!allows_host_cgroup_confinement("claude-code.anthropic"));
        assert!(!allows_host_cgroup_confinement(
            "claude-code.anthropic.subscription"
        ));
        assert!(!allows_host_cgroup_confinement("matrix-pi-anthropic"));
        assert!(!allows_host_cgroup_confinement("matrix-pi.anthropic"));
        assert!(!allows_host_cgroup_confinement("codex"));
        assert!(!allows_host_cgroup_confinement("claude-deepseek"));
    }

    #[test]
    fn matrix_pi_gemini_maps_to_google_floor_and_enforces_ultra_schema() {
        for id in ["matrix-pi-gemini", "matrix-pi.google"] {
            assert!(vendor(id) == Some(Vendor::Google));
            assert!(!scoped(id));
            assert!(egress_args(id).is_empty());
            assert!(allows_host_cgroup_confinement(id));
            with_profile(|| {
                assert!(scoped(id));
                assert!(!allows_host_cgroup_confinement(id));
                assert_eq!(
                    egress_args(id),
                    ["/matrix-warp-enter", "--proxy-socket", "/proxy.sock", "--"]
                );
            });
        }
        let source: sdk::StandardProviderSource = serde_json::from_str(include_str!(
            "../../../plugins/matrix-pi-gemini/provider.json"
        ))
        .unwrap();
        let mut manifest = sdk::build_package(source.compile().unwrap())
            .unwrap()
            .manifest;
        assert_eq!(
            manifest.runtime.network,
            Some(RuntimeNetworkPolicy::Ipv4OnlyV1)
        );
        assert!(classify(&manifest).unwrap() == Some(Vendor::Google));
        assert!(is_ipv4_only(network(&manifest).unwrap()));
        for bad_schema in [
            "antigravity-auth-v1",
            "gemini-api-key-v1",
            "anthropic-api-key-v1",
        ] {
            manifest.authentication.portable_schema = bad_schema.into();
            assert!(classify(&manifest).is_err(), "{bad_schema}");
        }
        manifest.authentication.portable_schema = "pi-google-ai-ultra-v1".into();
        manifest.authentication.projection_schema = "wrong-home-v1".into();
        assert!(classify(&manifest).is_err());
    }
    #[test]
    fn machine_floor_signed_pi_denies_subscription_and_unmapped_backend() {
        let source: cowboy_provider_sdk::StandardProviderSource = serde_json::from_str(
            include_str!("../../../plugins/matrix-pi-anthropic/provider.json"),
        )
        .unwrap();
        let mut manifest = cowboy_provider_sdk::build_package(source.compile().unwrap())
            .unwrap()
            .manifest;
        assert!(classify(&manifest).unwrap() == Some(Vendor::Anthropic));
        for schema in [
            "anthropic-oauth-v2",
            "anthropic.subscription",
            "anthropic-api-key-v2",
        ] {
            manifest.authentication.portable_schema = schema.into();
            assert!(classify(&manifest).is_err());
        }
        manifest.authentication.portable_schema = "anthropic-api-key-v1".into();
        use cowboy_provider_sdk::backend::{Backend, BackendMethod};
        manifest.backends = Some(vec![Backend {
            id: "matrix-pi.anthropic".into(),
            vendor: "anthropic".into(),
            available: true,
            runtime: manifest.runtime.clone(),
            projection: manifest.authentication.clone(),
            model_catalog: BTreeMap::new(),
            presets: Vec::new(),
            usage_collector: "usage".into(),
            methods: vec![BackendMethod {
                id: "api-key".into(),
                kind: CredentialKind::ApiKey,
                credential_schema: "anthropic-api-key-v1".into(),
                custody: Custody::Portable,
                requires_host_placement_pin: true,
                service_admission_required: true,
                network_constraints: Vec::new(),
                identity_extractor: "subject".into(),
            }],
        }]);
        assert!(classify(&manifest).is_ok());
        manifest.backends.as_mut().unwrap()[0].methods[0].kind = CredentialKind::Subscription;
        assert!(classify(&manifest).is_err());
        manifest.backends.as_mut().unwrap()[0].methods[0].kind = CredentialKind::ApiKey;
        manifest.backends.as_mut().unwrap()[0].id = "synthetic.anthropic".into();
        assert!(classify(&manifest).is_err());
        manifest.id = "synthetic".into();
        assert!(classify(&manifest).is_err());
    }
}
