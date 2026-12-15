//! matrix-policy-floor. Kept inside the shared crate while retained workers pin
//! Cargo.toml and Cargo.lock. Sealed local-root Verifier bootstrap is installed
//! with dry-sink permits only (no process, file, or network effect adapters).
mod permit;
pub use permit::*;
pub use root::LocalRootError;
#[cfg(test)]
pub(crate) use root::LocalRootPaths;
#[cfg(all(test, feature = "full"))]
mod compile_fail;
#[cfg(test)]
pub(crate) mod tests;

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;

macro_rules! closed {
    ($name:ident { $($variant:ident),+ }) => {
        #[derive(Debug,Clone,Copy,PartialEq,Eq,PartialOrd,Ord,Serialize,Deserialize)]
        #[serde(rename_all="snake_case")]
        pub enum $name { $($variant),+ }
    }
}
closed!(Provider {
    ClaudeCode,
    MatrixPiAnthropic,
    Antigravity,
    PiGoogleAiUltra,
    ClaudeDeepseek,
    Ordinary
});
closed!(Runtime {
    Claude,
    Pi,
    Antigravity,
    Native
});
closed!(CredentialSchema {
    ClaudeCodeAuth,
    AnthropicApiKeyV1,
    AnthropicOAuth,
    AntigravityAuth,
    PiGoogleAiUltra,
    Deepseek,
    ShareableKey
});
closed!(Realm {
    Anthropic,
    Google,
    Deepseek,
    Ordinary
});
closed!(Operation {
    Launch,
    Apply,
    Project,
    Browse,
    Connect,
    Tool
});
closed!(Role {
    Runtime,
    Custody,
    Browser,
    Execution
});
closed!(NetworkGuarantee {
    NoInet6Sockets,
    NoPublicIpv6,
    StaticIpv4
});
closed!(PrincipalRequirement {
    AccountOwnerOnly,
    Shareable
});
closed!(HostKind {
    Ovh,
    Hawk,
    Falcon,
    Other
});
closed!(Condition {
    Verified,
    Failed,
    Unknown
});
closed!(Initiation {
    Interactive,
    Delegated,
    Automation,
    Fork,
    Managed,
    Workflow
});
closed!(Boundary {
    Controller,
    Machine
});

#[derive(Debug, PartialEq, Eq)]
pub enum HostRequirement {
    Exact(String),
    Enrolled,
    Forbidden,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Denial {
    InvalidSignature,
    Malformed { line: usize, column: usize },
    Registration,
    Custody,
    Destination,
    Principal,
    Forbidden,
    Host,
    Confinement,
    Expired,
    Replay,
    Scope,
}

/// Closed normalized registration. Aliases resolve at the signed registry,
/// never through display metadata. Schema family and version are independent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Supply {
    pub provider: Provider,
    pub runtime: Runtime,
    pub schema: CredentialSchema,
    pub version: u32,
    pub credential_realm: Realm,
    pub contacts: BTreeSet<Realm>,
    pub generation: String,
    pub executable: String,
    pub audience: String,
    pub destinations: BTreeMap<String, Realm>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub owner: String,
    pub account: String,
    pub credential: String,
    pub home: String,
    pub schema: CredentialSchema,
    pub generation: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EffectScope {
    pub operation: Operation,
    pub operation_id: String,
    pub effect_id: String,
    pub role: Role,
    pub destination: String,
    pub enrollment: String,
    pub generation: String,
    pub epoch: u64,
    pub boot: String,
    pub instance: String,
    pub identity: Identity,
    pub principal: String,
    pub initiation: Initiation,
    pub revision: u64,
}
#[derive(Debug)]
pub struct SafetyFloor {
    host: HostRequirement,
    guarantees: BTreeSet<NetworkGuarantee>,
    principal: PrincipalRequirement,
    local_root_residual: bool,
    provider: Provider,
}
impl SafetyFloor {
    fn preserves(&self, issued: &Self) -> bool {
        self.provider == issued.provider
            && self.host == issued.host
            && (self.principal == issued.principal
                || self.principal == PrincipalRequirement::AccountOwnerOnly)
            && issued.guarantees.is_subset(&self.guarantees)
            && (!self.local_root_residual || issued.local_root_residual)
    }

    pub fn host(&self) -> &HostRequirement {
        &self.host
    }
    pub fn guarantees(&self) -> &BTreeSet<NetworkGuarantee> {
        &self.guarantees
    }
    pub fn principal(&self) -> PrincipalRequirement {
        self.principal
    }
    pub fn local_root_residual(&self) -> bool {
        self.local_root_residual
    }
    pub fn provider(&self) -> Provider {
        self.provider
    }
}

#[derive(Debug)]
pub struct Verified {
    floor: SafetyFloor,
    scope: EffectScope,
    expires: u64,
    boundary: Boundary,
    sequence: u64,
    transit: BTreeSet<String>,
    observed: u64,
    supply: Supply,
    digest: String,
    challenge: String,
    route: String,
    policy: u64,
}
impl Verified {
    pub fn floor(&self) -> &SafetyFloor {
        &self.floor
    }
    pub fn transit(&self) -> &BTreeSet<String> {
        &self.transit
    }
    pub fn supply(&self) -> &Supply {
        &self.supply
    }
    pub fn digest(&self) -> &str {
        &self.digest
    }
    pub fn challenge(&self) -> &str {
        &self.challenge
    }
    pub fn route(&self) -> &str {
        &self.route
    }
    pub fn policy(&self) -> u64 {
        self.policy
    }
    pub fn scope(&self) -> &EffectScope {
        &self.scope
    }
    pub fn boundary(&self) -> Boundary {
        self.boundary
    }
    pub fn fresh(&self, now: u64) -> bool {
        self.observed <= now && now < self.expires
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub boundary: Boundary,
    pub route: String,
    pub policy: u64,
    pub scope: EffectScope,
    pub supply: Supply,
    pub custody: Identity,
    pub audience: String,
    pub transit: BTreeSet<String>,
    pub floor_digest: String,
    pub challenge: String,
    pub observed: u64,
    pub expires: u64,
    pub sequence: u64,
    pub machine_native: bool,
    pub overrides_cleared: bool,
    pub isolated: bool,
    pub mediation: bool,
    pub no_anthropic_material: bool,
    pub anthropic_blocked: bool,
    pub family_filter: Condition,
    pub firewall: Condition,
    pub membership: Condition,
    pub negative_probe: Condition,
    pub descendants: Condition,
    pub address: Option<Ipv4Addr>,
    pub single_user_opt_in: bool,
    pub direct_native: bool,
    pub colocated: bool,
    pub read_only: bool,
    pub authority: Condition,
    pub approved_revision: Option<u64>,
    pub grant: Option<String>,
}
/// Adapter supplies bytes, never an implementation of a verification trait.
pub struct SignedEvidence<'a> {
    pub bytes: &'a [u8],
    pub signature: &'a [u8],
}

// No public bootstrap from caller-supplied keys. Only `Verifier::from_local_root`
// constructs these from host-owned local root files at each enforcement boundary.
struct Roots {
    boundary: Boundary,
    key: [u8; 32],
    ovh: String,
    ipv4: Ipv4Addr,
    enrollment: String,
    kind: HostKind,
    digest: String,
    challenge: String,
    route: String,
    policy: u64,
    boot: String,
    // Includes offline entries. Never reconstruct the unique pin from hello.
    enrollments: Vec<(String, HostKind)>,
    antigravity_runtime: bool,
    other_homes: BTreeSet<String>,
    google: BTreeSet<Provider>,
    registered: Supply,
    account: Identity,
}

impl Boundary {
    // Authenticate the domain before parsing the untrusted payload, even
    // when the two enforcers happen to share a verification key.
    fn signed_message(self, bytes: &[u8]) -> Vec<u8> {
        let tag: &[u8] = match self {
            Self::Controller => b"matrix-policy-floor/v1/controller\0",
            Self::Machine => b"matrix-policy-floor/v1/machine\0",
        };
        [tag, bytes].concat()
    }
}

// Roots supply resolved POSIX paths. Reject ambiguous spellings without
// consulting a filesystem during shadow evaluation.
fn normalized_home(home: &str) -> bool {
    !home.contains('\0')
        && home
            .strip_prefix('/')
            .is_some_and(|tail| tail.split('/').all(|part| !matches!(part, "" | "." | "..")))
}
impl Roots {
    fn separate_home(&self) -> bool {
        let home = std::path::Path::new(&self.account.home);
        normalized_home(&self.account.home)
            && self.other_homes.iter().all(|other| {
                normalized_home(other)
                    && !home.starts_with(other)
                    && !std::path::Path::new(other).starts_with(home)
            })
    }

    fn valid_inventory(&self) -> bool {
        let mut seen = BTreeSet::new();
        self.enrollments.iter().all(|(id, kind)| {
            !id.is_empty() && seen.insert(id) && (*kind == HostKind::Ovh) == (id == &self.ovh)
        }) && seen.contains(&self.ovh)
            && self
                .enrollments
                .iter()
                .any(|(id, kind)| id == &self.enrollment && *kind == self.kind)
    }
}

fn compile(roots: &Roots, e: &Evidence) -> Result<SafetyFloor, Denial> {
    use CredentialSchema::*;
    use NetworkGuarantee::*;
    use Provider::*;
    let s = &e.supply;
    let mut floor = SafetyFloor {
        host: HostRequirement::Enrolled,
        principal: PrincipalRequirement::AccountOwnerOnly,
        guarantees: BTreeSet::new(),
        local_root_residual: false,
        provider: s.provider,
    };
    let tuple = (s.provider, s.runtime, s.schema, s.credential_realm);
    if matches!(
        tuple,
        (
            _,
            Runtime::Pi,
            AnthropicOAuth | ClaudeCodeAuth,
            Realm::Anthropic
        )
    ) {
        floor.host = HostRequirement::Forbidden;
        return Ok(floor);
    }
    if s.contacts != BTreeSet::from([s.credential_realm])
        || s.version == 0
        || s.audience.is_empty()
        || s.destinations
            .values()
            .any(|realm| !s.contacts.contains(realm))
    {
        return Err(Denial::Registration);
    }
    match tuple {
        (ClaudeCode, Runtime::Claude, ClaudeCodeAuth, Realm::Anthropic)
            if e.machine_native && e.overrides_cleared => {}
        (MatrixPiAnthropic, Runtime::Pi, AnthropicApiKeyV1, Realm::Anthropic)
            if s.version == 1 && s.audience == "api.anthropic.com" => {}
        (Antigravity, Runtime::Antigravity, AntigravityAuth, Realm::Google)
        | (
            Provider::PiGoogleAiUltra,
            Runtime::Pi,
            CredentialSchema::PiGoogleAiUltra,
            Realm::Google,
        ) => {
            if !roots.antigravity_runtime
                || !roots.google.contains(&s.provider)
                || roots.kind == HostKind::Other
            {
                return Err(Denial::Host);
            }
            floor.local_root_residual = matches!(roots.kind, HostKind::Hawk | HostKind::Falcon)
                && e.scope.role == Role::Runtime
                && e.scope.operation == Operation::Launch
                && e.scope.initiation == Initiation::Interactive
                && e.single_user_opt_in
                && e.direct_native
                && e.colocated
                && !e.read_only;
            floor.guarantees.insert(if floor.local_root_residual {
                NoPublicIpv6
            } else {
                NoInet6Sockets
            });
            return Ok(floor);
        }
        (ClaudeDeepseek, Runtime::Claude, Deepseek, Realm::Deepseek)
            if e.isolated && e.no_anthropic_material && e.anthropic_blocked && e.mediation =>
        {
            floor.guarantees.insert(NoInet6Sockets);
            return Ok(floor);
        }
        (Ordinary, Runtime::Native | Runtime::Pi, ShareableKey, Realm::Ordinary) => {
            floor.principal = PrincipalRequirement::Shareable;
            return Ok(floor);
        }
        _ => return Err(Denial::Forbidden),
    }
    floor.host = HostRequirement::Exact(roots.ovh.clone());
    floor.guarantees.extend([NoInet6Sockets, StaticIpv4]);
    Ok(floor)
}

/// One verifier per local authority. Shadow reads never advance the fence.
/// A live adapter must persist the fence before installation in wave B.
pub struct Verifier {
    roots: Roots,
    sequence: u64,
    issued: BTreeSet<String>,
    issuer: std::sync::Arc<()>,
}
impl Verifier {
    pub fn verify(&self, raw: SignedEvidence<'_>, now: u64) -> Result<Verified, Denial> {
        use ring::signature::{ED25519, UnparsedPublicKey};
        let r = &self.roots;
        if raw.bytes.len() > 65536 {
            return Err(Denial::Registration);
        }
        UnparsedPublicKey::new(&ED25519, r.key)
            .verify(&r.boundary.signed_message(raw.bytes), raw.signature)
            .map_err(|ring::error::Unspecified| Denial::InvalidSignature)?;
        let e: Evidence = serde_json::from_slice(raw.bytes).map_err(|error| Denial::Malformed {
            line: error.line(),
            column: error.column(),
        })?;
        if e.boundary != r.boundary {
            return Err(Denial::Scope);
        }
        let q = &e.scope;
        if e.sequence <= self.sequence {
            return Err(Denial::Replay);
        }
        if now.checked_sub(e.observed).is_none_or(|age| age >= 90) || now >= e.expires {
            return Err(Denial::Expired);
        }
        if !r.valid_inventory()
            || e.route.is_empty()
            || e.route != r.route
            || e.policy == 0
            || e.policy != r.policy
            || e.challenge != r.challenge
            || r.challenge.is_empty()
            || q.boot != r.boot
            || q.boot.is_empty()
            || q.enrollment != r.enrollment
            || r.enrollment.is_empty()
            || r.ovh.is_empty()
            || (r.kind == HostKind::Ovh) != (r.ovh == r.enrollment)
            || e.floor_digest != r.digest
            || r.digest.is_empty()
        {
            return Err(Denial::Host);
        }
        if e.supply != r.registered
            || q.generation != r.registered.generation
            || q.generation.is_empty()
            || r.registered.executable.is_empty()
        {
            return Err(Denial::Registration);
        }
        if q.operation_id.is_empty()
            || q.effect_id.is_empty()
            || q.instance.is_empty()
            || q.epoch == 0
            || q.revision == 0
            || q.role
                != match q.operation {
                    Operation::Launch | Operation::Connect => Role::Runtime,
                    Operation::Apply | Operation::Project => Role::Custody,
                    Operation::Browse => Role::Browser,
                    Operation::Tool => return Err(Denial::Forbidden),
                }
        {
            return Err(Denial::Scope);
        }
        let floor = compile(r, &e)?;
        if floor.host == HostRequirement::Forbidden {
            return Err(Denial::Forbidden);
        }
        if matches!(&floor.host,HostRequirement::Exact(id) if id!=&r.enrollment) {
            return Err(Denial::Host);
        }
        if !r.separate_home()
            || q.identity != r.account
            || e.custody != r.account
            || r.account.schema != e.supply.schema
            || [
                &r.account.owner,
                &r.account.account,
                &r.account.home,
                &r.account.credential,
                &r.account.generation,
            ]
            .iter()
            .any(|v| v.is_empty())
            || e.audience != e.supply.audience
        {
            return Err(Denial::Custody);
        }
        if e.authority != Condition::Verified {
            return Err(Denial::Principal);
        }
        if r.boundary == Boundary::Controller
            && (q.principal.is_empty()
                || (q.principal != r.account.owner
                    && (floor.principal == PrincipalRequirement::AccountOwnerOnly
                        || e.grant.as_ref() != Some(&q.principal)))
                || (q.initiation == Initiation::Automation
                    && e.approved_revision != Some(q.revision)))
        {
            return Err(Denial::Principal);
        }
        if std::iter::once(&q.destination)
            .chain(&e.transit)
            .any(|d| d.is_empty() || !e.supply.destinations.contains_key(d))
        {
            return Err(Denial::Destination);
        }
        if !floor.local_root_residual
            && floor.provider != Provider::Ordinary
            && !(e.isolated && e.mediation)
        {
            return Err(Denial::Confinement);
        }
        for g in &floor.guarantees {
            let ok = match g {
                NetworkGuarantee::NoInet6Sockets => e.family_filter == Condition::Verified,
                NetworkGuarantee::NoPublicIpv6 => [e.firewall, e.membership, e.negative_probe]
                    .iter()
                    .all(|v| *v == Condition::Verified),
                NetworkGuarantee::StaticIpv4 => e.address == Some(r.ipv4),
            };
            if !ok || e.descendants != Condition::Verified {
                return Err(Denial::Confinement);
            }
        }
        Ok(Verified {
            floor,
            scope: e.scope,
            expires: e.expires.min(e.observed.saturating_add(90)),
            boundary: r.boundary,
            sequence: e.sequence,
            transit: e.transit,
            observed: e.observed,
            supply: e.supply,
            digest: e.floor_digest,
            challenge: e.challenge,
            route: e.route,
            policy: e.policy,
        })
    }
}

mod root {
    use super::*;
    use ring::digest::{SHA256, digest};
    use std::fs::{self, File};
    use std::io::Read as _;
    use std::path::{Component, Path, PathBuf};

    const MAX_MANIFEST_BYTES: u64 = 65_536;
    const MAX_FLOOR_BYTES: u64 = 65_536;
    const MAX_KEY_BYTES: u64 = 128;
    const MAX_SYMLINK_HOPS: usize = 40;

    /// Host-owned local trust-root file paths (test-only override).
    #[cfg(test)]
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub(crate) struct LocalRootPaths {
        pub manifest: PathBuf,
        pub verifying_key: PathBuf,
        pub floor_file: PathBuf,
    }

    #[cfg(not(test))]
    struct LocalRootPaths {
        manifest: PathBuf,
        verifying_key: PathBuf,
        floor_file: PathBuf,
    }

    impl LocalRootPaths {
        fn host_fixed(boundary: Boundary) -> Self {
            match boundary {
                Boundary::Controller => Self {
                    manifest: PathBuf::from("/etc/matrix/controller-local-root.json"),
                    verifying_key: PathBuf::from("/etc/matrix/controller-verifying.key"),
                    floor_file: PathBuf::from("/etc/matrix/placement.toml"),
                },
                Boundary::Machine => Self {
                    manifest: PathBuf::from("/etc/matrix/machine-local-root.json"),
                    verifying_key: PathBuf::from("/etc/matrix/machine-verifying.key"),
                    floor_file: PathBuf::from("/etc/matrix/machine-floor.toml"),
                },
            }
        }
    }

    /// Errors returned when loading or validating host-owned local trust roots.
    #[derive(Debug, PartialEq, Eq)]
    pub enum LocalRootError {
        Io(std::io::ErrorKind),
        NonCanonicalPath,
        Symlink,
        UntrustedOwner,
        NotRegularFile,
        InsecurePermissions,
        SizeExceeded,
        Malformed { line: usize, column: usize },
        InvalidManifest,
        InvalidFloor,
        InvalidKey,
        DigestMismatch,
        InvalidInventory,
        InvalidCustody,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct LocalRootManifest {
        version: u32,
        boundary: Boundary,
        ovh: String,
        ipv4: Ipv4Addr,
        enrollment: String,
        enrollment_key_sha256: String,
        kind: HostKind,
        #[serde(default)]
        floor_digest: Option<String>,
        #[serde(default)]
        placement_file_digest: Option<String>,
        verifying_key_sha256: String,
        challenge: String,
        route: String,
        policy: u64,
        boot: String,
        enrollments: Vec<(String, HostKind)>,
        antigravity_runtime: bool,
        other_homes: BTreeSet<String>,
        google: BTreeSet<Provider>,
        registered: Supply,
        account: Identity,
    }

    #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    enum FloorVendor {
        Anthropic,
        Google,
    }

    struct FloorRule {
        ipv4_egress: Option<Ipv4Addr>,
    }

    struct FloorPolicy {
        enrollment_key_sha256: String,
        deny_vendors: BTreeSet<FloorVendor>,
        vendor: BTreeMap<FloorVendor, FloorRule>,
    }

    #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    enum PlacementTag {
        EgressOvh,
        Ipv4Static,
        AntigravityRuntime,
    }

    struct PlacementMachine {
        trusted_tags: BTreeSet<PlacementTag>,
        ipv4_egress: Option<Ipv4Addr>,
        floor_file_digest: String,
    }

    struct PlacementRule {
        require_all: BTreeSet<PlacementTag>,
        exactly_one_machine: bool,
    }

    impl PlacementRule {
        fn matches(&self, m: &PlacementMachine) -> bool {
            self.require_all.iter().all(|t| m.trusted_tags.contains(t))
        }
    }

    struct PlacementFloor {
        machines: BTreeMap<String, PlacementMachine>,
        anthropic: PlacementRule,
        antigravity: PlacementRule,
    }

    fn hex_sha256(bytes: &[u8]) -> String {
        let sum = digest(&SHA256, bytes);
        let mut out = String::with_capacity(64);
        for byte in sum.as_ref() {
            const HEX: &[u8; 16] = b"0123456789abcdef";
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0f) as usize] as char);
        }
        out
    }

    fn is_lower_hex64(value: &str) -> bool {
        value.len() == 64
            && value
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }

    fn decode_hex_key(text: &str) -> Option<[u8; 32]> {
        let trimmed = text.trim_end_matches(['\r', '\n']);
        if !is_lower_hex64(trimmed) {
            return None;
        }
        let nib = |b: u8| match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            _ => None,
        };
        let bytes = trimmed.as_bytes();
        let mut key = [0u8; 32];
        for (i, slot) in key.iter_mut().enumerate() {
            *slot = (nib(bytes[i * 2])? << 4) | nib(bytes[i * 2 + 1])?;
        }
        Some(key)
    }

    fn parse_verifying_key(raw: &[u8]) -> Result<[u8; 32], LocalRootError> {
        let key = if raw.len() == 32 {
            let mut buf = [0u8; 32];
            buf.copy_from_slice(raw);
            buf
        } else if let Ok(text) = std::str::from_utf8(raw) {
            decode_hex_key(text).ok_or(LocalRootError::InvalidKey)?
        } else {
            return Err(LocalRootError::InvalidKey);
        };
        if key.iter().all(|&b| b == 0) {
            return Err(LocalRootError::InvalidKey);
        }
        Ok(key)
    }

    fn parse_u32_strict(raw: &str) -> Option<u32> {
        (!raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit()))
            .then(|| raw.parse().ok())
            .flatten()
    }

    fn parse_ipv4_strict(raw: &str) -> Option<Ipv4Addr> {
        let mut octets = [0u8; 4];
        let mut parts = raw.split('.');
        for slot in &mut octets {
            let seg = parts.next()?;
            if seg.len() > 1 && seg.starts_with('0') {
                return None;
            }
            *slot = u8::try_from(parse_u32_strict(seg)?).ok()?;
        }
        parts.next().is_none().then(|| Ipv4Addr::from(octets))
    }

    fn parse_toml_string(raw: &str) -> Result<String, LocalRootError> {
        let inner = raw
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .ok_or(LocalRootError::InvalidFloor)?;
        if inner.contains('"') || inner.contains('\\') || inner.chars().any(char::is_control) {
            return Err(LocalRootError::InvalidFloor);
        }
        Ok(inner.to_owned())
    }

    fn parse_toml_enum_set<T: Ord>(
        raw: &str,
        parse_item: fn(&str) -> Result<T, LocalRootError>,
    ) -> Result<BTreeSet<T>, LocalRootError> {
        let inner = raw
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .ok_or(LocalRootError::InvalidFloor)?
            .trim();
        let mut out = BTreeSet::new();
        if inner.is_empty() {
            return Ok(out);
        }
        for item in inner.split(',') {
            if !out.insert(parse_item(&parse_toml_string(item.trim())?)?) {
                return Err(LocalRootError::InvalidFloor);
            }
        }
        Ok(out)
    }

    fn parse_floor_vendor(name: &str) -> Result<FloorVendor, LocalRootError> {
        match name {
            "anthropic" => Ok(FloorVendor::Anthropic),
            "google" => Ok(FloorVendor::Google),
            _ => Err(LocalRootError::InvalidFloor),
        }
    }

    fn strip_comment(line: &str) -> &str {
        let mut in_quotes = false;
        for (idx, ch) in line.char_indices() {
            match ch {
                '"' => in_quotes = !in_quotes,
                '#' if !in_quotes => return &line[..idx],
                _ => {}
            }
        }
        line
    }

    fn parse_floor_policy(bytes: &[u8]) -> Result<FloorPolicy, LocalRootError> {
        let Ok(text) = std::str::from_utf8(bytes) else {
            return Err(LocalRootError::InvalidFloor);
        };
        let mut version: Option<u32> = None;
        let mut enrollment_key: Option<String> = None;
        let mut deny_vendors: Option<BTreeSet<FloorVendor>> = None;
        let mut vendors: BTreeMap<FloorVendor, (Option<Ipv4Addr>, Option<String>)> =
            BTreeMap::new();
        let mut section: Option<FloorVendor> = None;

        for raw_line in text.lines() {
            let line = strip_comment(raw_line).trim();
            if line.is_empty() {
                continue;
            }
            if let Some(header) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                let name = header
                    .trim()
                    .strip_prefix("vendor.")
                    .ok_or(LocalRootError::InvalidFloor)?;
                let vendor = parse_floor_vendor(name)?;
                if vendors.insert(vendor, (None, None)).is_some() {
                    return Err(LocalRootError::InvalidFloor);
                }
                section = Some(vendor);
                continue;
            }
            let (k, v) = line.split_once('=').ok_or(LocalRootError::InvalidFloor)?;
            let (key, val) = (k.trim(), v.trim());
            match (section, key) {
                (None, "version") if version.is_none() => {
                    version = Some(parse_u32_strict(val).ok_or(LocalRootError::InvalidFloor)?);
                }
                (None, "enrollment_key_sha256") if enrollment_key.is_none() => {
                    enrollment_key = Some(parse_toml_string(val)?);
                }
                (None, "deny_vendors") if deny_vendors.is_none() => {
                    deny_vendors = Some(parse_toml_enum_set(val, parse_floor_vendor)?);
                }
                (Some(vendor), "ipv4_egress") => {
                    let e = vendors
                        .get_mut(&vendor)
                        .ok_or(LocalRootError::InvalidFloor)?;
                    if e.0.is_some() {
                        return Err(LocalRootError::InvalidFloor);
                    }
                    let ip = parse_toml_string(val)?;
                    e.0 = Some(parse_ipv4_strict(&ip).ok_or(LocalRootError::InvalidFloor)?);
                }
                (Some(vendor), "require_network") => {
                    let e = vendors
                        .get_mut(&vendor)
                        .ok_or(LocalRootError::InvalidFloor)?;
                    if e.1.is_some() {
                        return Err(LocalRootError::InvalidFloor);
                    }
                    e.1 = Some(parse_toml_string(val)?);
                }
                _ => return Err(LocalRootError::InvalidFloor),
            }
        }
        let enrollment_key_sha256 = enrollment_key.ok_or(LocalRootError::InvalidFloor)?;
        let deny_vendors = deny_vendors.ok_or(LocalRootError::InvalidFloor)?;
        if version != Some(1) || !is_lower_hex64(&enrollment_key_sha256) {
            return Err(LocalRootError::InvalidFloor);
        }
        let has_anthropic = vendors.contains_key(&FloorVendor::Anthropic);
        let mut parsed_vendor = BTreeMap::new();
        for (vendor, (ipv4_egress, net)) in vendors {
            let opt_ip = vendor == FloorVendor::Google
                && deny_vendors.contains(&FloorVendor::Anthropic)
                && !has_anthropic;
            if net.as_deref() != Some("ipv4_only_v1")
                || !ipv4_egress.map_or(opt_ip, valid_static_ipv4)
            {
                return Err(LocalRootError::InvalidFloor);
            }
            parsed_vendor.insert(vendor, FloorRule { ipv4_egress });
        }
        Ok(FloorPolicy {
            enrollment_key_sha256,
            deny_vendors,
            vendor: parsed_vendor,
        })
    }

    fn verify_floor_matches_manifest(
        floor: &FloorPolicy,
        manifest: &LocalRootManifest,
    ) -> Result<(), LocalRootError> {
        if floor.enrollment_key_sha256 != manifest.enrollment_key_sha256 {
            return Err(LocalRootError::InvalidFloor);
        }
        let a_denied = floor.deny_vendors.contains(&FloorVendor::Anthropic);
        let a_ok = !a_denied
            && floor
                .vendor
                .get(&FloorVendor::Anthropic)
                .is_some_and(|r| r.ipv4_egress == Some(manifest.ipv4));
        if (manifest.kind == HostKind::Ovh && !a_ok)
            || (manifest.kind != HostKind::Ovh
                && (!a_denied || floor.vendor.contains_key(&FloorVendor::Anthropic)))
            || (manifest.registered.credential_realm == Realm::Anthropic && !a_ok)
        {
            return Err(LocalRootError::InvalidFloor);
        }
        let g_denied = floor.deny_vendors.contains(&FloorVendor::Google);
        let g_rule = floor.vendor.get(&FloorVendor::Google);
        let needs_google =
            !manifest.google.is_empty() || manifest.registered.credential_realm == Realm::Google;
        if needs_google
            && (g_denied
                || g_rule.is_none_or(|r| r.ipv4_egress.is_some_and(|p| p != manifest.ipv4)))
            || !needs_google && g_denied && g_rule.is_some()
        {
            return Err(LocalRootError::InvalidFloor);
        }
        Ok(())
    }

    fn parse_placement_tag(name: &str) -> Result<PlacementTag, LocalRootError> {
        match name {
            "egress-ovh" => Ok(PlacementTag::EgressOvh),
            "ipv4-static" => Ok(PlacementTag::Ipv4Static),
            "antigravity-runtime" => Ok(PlacementTag::AntigravityRuntime),
            _ => Err(LocalRootError::InvalidFloor),
        }
    }

    #[derive(Default)]
    struct RawPlacementMachine {
        trusted_tags: Option<BTreeSet<PlacementTag>>,
        ipv4_egress: Option<Ipv4Addr>,
        floor_file_digest: Option<String>,
    }

    #[derive(Default)]
    struct RawPlacementRule {
        require_all: Option<BTreeSet<PlacementTag>>,
        require_network: Option<String>,
        exactly_one_machine: Option<bool>,
    }

    enum PlacementSection {
        Machine(String),
        Anthropic,
        Antigravity,
    }

    fn parse_placement_rule_field(
        rule: &mut RawPlacementRule,
        key: &str,
        val: &str,
    ) -> Result<(), LocalRootError> {
        match key {
            "require_all" if rule.require_all.is_none() => {
                rule.require_all = Some(parse_toml_enum_set(val, parse_placement_tag)?);
            }
            "require_network" if rule.require_network.is_none() => {
                rule.require_network = Some(parse_toml_string(val)?);
            }
            "exactly_one_machine" if rule.exactly_one_machine.is_none() => {
                rule.exactly_one_machine = Some(match val {
                    "true" => true,
                    "false" => false,
                    _ => return Err(LocalRootError::InvalidFloor),
                });
            }
            _ => return Err(LocalRootError::InvalidFloor),
        }
        Ok(())
    }

    fn finalize_placement_rule(raw: RawPlacementRule) -> Result<PlacementRule, LocalRootError> {
        if raw.require_network.as_deref() != Some("ipv4_only_v1") {
            return Err(LocalRootError::InvalidFloor);
        }
        Ok(PlacementRule {
            require_all: raw.require_all.ok_or(LocalRootError::InvalidFloor)?,
            exactly_one_machine: raw
                .exactly_one_machine
                .ok_or(LocalRootError::InvalidFloor)?,
        })
    }

    fn parse_controller_placement_floor(bytes: &[u8]) -> Result<PlacementFloor, LocalRootError> {
        let Ok(text) = std::str::from_utf8(bytes) else {
            return Err(LocalRootError::InvalidFloor);
        };
        let mut version: Option<u32> = None;
        let mut raw_machines: BTreeMap<String, RawPlacementMachine> = BTreeMap::new();
        let mut raw_anthropic: Option<RawPlacementRule> = None;
        let mut raw_antigravity: Option<RawPlacementRule> = None;
        let mut section: Option<PlacementSection> = None;

        for raw_line in text.lines() {
            let line = strip_comment(raw_line).trim();
            if line.is_empty() {
                continue;
            }
            if let Some(header) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                let header = header.trim();
                if let Some(rest) = header.strip_prefix("machines.") {
                    let key = parse_toml_string(rest.trim())?;
                    if !is_lower_hex64(&key) || raw_machines.contains_key(&key) {
                        return Err(LocalRootError::InvalidFloor);
                    }
                    raw_machines.insert(key.clone(), RawPlacementMachine::default());
                    section = Some(PlacementSection::Machine(key));
                } else if header == "vendor.anthropic" && raw_anthropic.is_none() {
                    raw_anthropic = Some(RawPlacementRule::default());
                    section = Some(PlacementSection::Anthropic);
                } else if header == "vendor.google.runtime.antigravity" && raw_antigravity.is_none()
                {
                    raw_antigravity = Some(RawPlacementRule::default());
                    section = Some(PlacementSection::Antigravity);
                } else {
                    return Err(LocalRootError::InvalidFloor);
                }
                continue;
            }
            let (k, v) = line.split_once('=').ok_or(LocalRootError::InvalidFloor)?;
            let (key, val) = (k.trim(), v.trim());
            match &section {
                None if key == "version" && version.is_none() => {
                    version = Some(parse_u32_strict(val).ok_or(LocalRootError::InvalidFloor)?);
                }
                Some(PlacementSection::Machine(id)) => {
                    let entry = raw_machines
                        .get_mut(id)
                        .ok_or(LocalRootError::InvalidFloor)?;
                    match key {
                        "trusted_tags" if entry.trusted_tags.is_none() => {
                            entry.trusted_tags =
                                Some(parse_toml_enum_set(val, parse_placement_tag)?);
                        }
                        "ipv4_egress" if entry.ipv4_egress.is_none() => {
                            let ip = parse_toml_string(val)?;
                            entry.ipv4_egress =
                                Some(parse_ipv4_strict(&ip).ok_or(LocalRootError::InvalidFloor)?);
                        }
                        "floor_file_digest" if entry.floor_file_digest.is_none() => {
                            entry.floor_file_digest = Some(parse_toml_string(val)?);
                        }
                        _ => return Err(LocalRootError::InvalidFloor),
                    }
                }
                Some(PlacementSection::Anthropic) => {
                    let rule = raw_anthropic.as_mut().ok_or(LocalRootError::InvalidFloor)?;
                    parse_placement_rule_field(rule, key, val)?;
                }
                Some(PlacementSection::Antigravity) => {
                    let rule = raw_antigravity
                        .as_mut()
                        .ok_or(LocalRootError::InvalidFloor)?;
                    parse_placement_rule_field(rule, key, val)?;
                }
                _ => return Err(LocalRootError::InvalidFloor),
            }
        }
        validate_placement_floor(version, raw_machines, raw_anthropic, raw_antigravity)
    }

    fn validate_placement_floor(
        version: Option<u32>,
        raw_machines: BTreeMap<String, RawPlacementMachine>,
        raw_anthropic: Option<RawPlacementRule>,
        raw_antigravity: Option<RawPlacementRule>,
    ) -> Result<PlacementFloor, LocalRootError> {
        if version != Some(1) {
            return Err(LocalRootError::InvalidFloor);
        }
        let mut machines = BTreeMap::new();
        for (key, m) in raw_machines {
            let trusted_tags = m.trusted_tags.ok_or(LocalRootError::InvalidFloor)?;
            let floor_file_digest = m.floor_file_digest.ok_or(LocalRootError::InvalidFloor)?;
            let optional_ip = !trusted_tags.contains(&PlacementTag::Ipv4Static);
            if !is_lower_hex64(&floor_file_digest)
                || !m.ipv4_egress.map_or(optional_ip, valid_static_ipv4)
            {
                return Err(LocalRootError::InvalidFloor);
            }
            machines.insert(
                key,
                PlacementMachine {
                    trusted_tags,
                    ipv4_egress: m.ipv4_egress,
                    floor_file_digest,
                },
            );
        }
        let ovh_count = machines
            .values()
            .filter(|m| m.trusted_tags.contains(&PlacementTag::EgressOvh))
            .count();
        if ovh_count != 1 {
            return Err(LocalRootError::InvalidFloor);
        }
        let anthropic =
            finalize_placement_rule(raw_anthropic.ok_or(LocalRootError::InvalidFloor)?)?;
        let antigravity =
            finalize_placement_rule(raw_antigravity.ok_or(LocalRootError::InvalidFloor)?)?;
        let anthropic_ok = anthropic.exactly_one_machine
            && anthropic.require_all.contains(&PlacementTag::EgressOvh)
            && anthropic.require_all.contains(&PlacementTag::Ipv4Static)
            && machines.values().filter(|m| anthropic.matches(m)).count() == 1;
        let ag_ok = (antigravity.exactly_one_machine
            && antigravity.require_all.contains(&PlacementTag::EgressOvh))
            || antigravity
                .require_all
                .contains(&PlacementTag::AntigravityRuntime);
        let ag_n = machines.values().filter(|m| antigravity.matches(m)).count();
        if !anthropic_ok || !ag_ok || ag_n == 0 || (antigravity.exactly_one_machine && ag_n != 1) {
            return Err(LocalRootError::InvalidFloor);
        }
        Ok(PlacementFloor {
            machines,
            anthropic,
            antigravity,
        })
    }

    fn verify_controller_placement_matches_manifest(
        placement: &PlacementFloor,
        manifest: &LocalRootManifest,
    ) -> Result<String, LocalRootError> {
        let entry = placement
            .machines
            .get(&manifest.enrollment_key_sha256)
            .ok_or(LocalRootError::InvalidFloor)?;
        if let Some(expected_digest) = &manifest.floor_digest {
            if !is_lower_hex64(expected_digest) {
                return Err(LocalRootError::InvalidManifest);
            }
            if expected_digest != &entry.floor_file_digest {
                return Err(LocalRootError::DigestMismatch);
            }
        }
        if entry.ipv4_egress.is_some_and(|pin| pin != manifest.ipv4) {
            return Err(LocalRootError::InvalidFloor);
        }
        if manifest.kind != HostKind::Ovh && entry.trusted_tags.contains(&PlacementTag::EgressOvh) {
            return Err(LocalRootError::InvalidFloor);
        }
        if (manifest.kind == HostKind::Ovh
            || manifest.registered.credential_realm == Realm::Anthropic)
            && (!placement.anthropic.matches(entry) || entry.ipv4_egress != Some(manifest.ipv4))
        {
            return Err(LocalRootError::InvalidFloor);
        }
        let needs_google = !manifest.google.is_empty()
            || manifest.registered.credential_realm == Realm::Google
            || manifest.antigravity_runtime;
        if needs_google && !placement.antigravity.matches(entry) {
            return Err(LocalRootError::InvalidFloor);
        }
        Ok(entry.floor_file_digest.clone())
    }

    #[cfg(unix)]
    fn check_component_security(
        resolved: &Path,
        meta: &fs::Metadata,
        expected_uid: u32,
        is_leaf_or_parent: bool,
    ) -> Result<(), LocalRootError> {
        use std::os::unix::fs::MetadataExt as _;
        let uid = meta.uid();
        let owner_ok = if expected_uid == 0 || is_leaf_or_parent {
            uid == expected_uid
        } else {
            uid == 0 || uid == expected_uid
        };
        if !owner_ok {
            return Err(LocalRootError::UntrustedOwner);
        }
        let store = Path::new("/nix/store");
        let mode = meta.mode();
        if mode & 0o022 != 0 && !(resolved == store && mode & 0o1002 == 0o1000) {
            return Err(LocalRootError::InsecurePermissions);
        }
        if resolved.starts_with(store) && resolved != store && mode & 0o222 != 0 {
            return Err(LocalRootError::InsecurePermissions);
        }
        Ok(())
    }

    #[cfg(unix)]
    fn resolve_sealed_path(
        path: &Path,
        expected_uid: u32,
        allow_root_nix_store_links: bool,
    ) -> Result<(PathBuf, fs::Metadata), LocalRootError> {
        if !path.is_absolute()
            || path
                .components()
                .any(|c| matches!(c, Component::CurDir | Component::ParentDir))
        {
            return Err(LocalRootError::NonCanonicalPath);
        }
        let mut pending = path.to_path_buf();
        let mut followed_symlink = false;
        'resolve: for _ in 0..MAX_SYMLINK_HOPS {
            let mut resolved = PathBuf::new();
            let comps: Vec<_> = pending.components().collect();
            let total = comps.len();
            for (idx, part) in comps.iter().enumerate() {
                if *part == Component::ParentDir {
                    resolved.pop();
                    continue;
                }
                resolved.push(part);
                let meta = fs::symlink_metadata(&resolved)
                    .map_err(|error| LocalRootError::Io(error.kind()))?;
                let is_leaf_or_parent = idx + 2 >= total;
                if meta.file_type().is_symlink() {
                    if !(allow_root_nix_store_links && expected_uid == 0) {
                        return Err(LocalRootError::Symlink);
                    }
                    use std::os::unix::fs::MetadataExt as _;
                    if meta.uid() != 0 {
                        return Err(LocalRootError::UntrustedOwner);
                    }
                    let link = fs::read_link(&resolved)
                        .map_err(|error| LocalRootError::Io(error.kind()))?;
                    resolved.pop();
                    let mut next = resolved.join(link);
                    for rest in &comps[idx + 1..] {
                        next.push(rest);
                    }
                    pending = next;
                    followed_symlink = true;
                    continue 'resolve;
                }
                check_component_security(&resolved, &meta, expected_uid, is_leaf_or_parent)?;
                if idx + 1 == total {
                    if !meta.file_type().is_file() {
                        return Err(LocalRootError::NotRegularFile);
                    }
                    if followed_symlink && !resolved.starts_with("/nix/store") {
                        return Err(LocalRootError::Symlink);
                    }
                    return Ok((resolved, meta));
                }
            }
            return Err(LocalRootError::NotRegularFile);
        }
        Err(LocalRootError::Symlink)
    }

    #[cfg(not(unix))]
    fn resolve_sealed_path(
        _path: &Path,
        _expected_uid: u32,
        _allow_root_nix_store_links: bool,
    ) -> Result<(PathBuf, fs::Metadata), LocalRootError> {
        Err(LocalRootError::UntrustedOwner)
    }

    fn read_sealed_regular_file(
        path: &Path,
        max_bytes: u64,
        expected_uid: u32,
        allow_root_nix_store_links: bool,
    ) -> Result<Vec<u8>, LocalRootError> {
        let (resolved, meta) = resolve_sealed_path(path, expected_uid, allow_root_nix_store_links)?;
        if meta.len() > max_bytes {
            return Err(LocalRootError::SizeExceeded);
        }
        let file = File::open(&resolved).map_err(|error| LocalRootError::Io(error.kind()))?;
        let opened_meta = file
            .metadata()
            .map_err(|error| LocalRootError::Io(error.kind()))?;
        if !opened_meta.file_type().is_file() || !same_file_identity(&meta, &opened_meta) {
            return Err(LocalRootError::NotRegularFile);
        }
        #[cfg(unix)]
        check_component_security(&resolved, &opened_meta, expected_uid, true)?;
        let mut bytes = Vec::with_capacity(usize::try_from(opened_meta.len()).unwrap_or(0));
        file.take(max_bytes.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|error| LocalRootError::Io(error.kind()))?;
        if (bytes.len() as u64) > max_bytes {
            return Err(LocalRootError::SizeExceeded);
        }
        Ok(bytes)
    }

    #[cfg(unix)]
    fn same_file_identity(before: &fs::Metadata, after: &fs::Metadata) -> bool {
        use std::os::unix::fs::MetadataExt as _;
        before.dev() == after.dev() && before.ino() == after.ino()
    }

    #[cfg(not(unix))]
    fn same_file_identity(_before: &fs::Metadata, _after: &fs::Metadata) -> bool {
        false
    }

    fn valid_static_ipv4(addr: Ipv4Addr) -> bool {
        !(addr.is_unspecified()
            || addr.is_loopback()
            || addr.is_link_local()
            || addr.is_broadcast()
            || addr.is_multicast())
    }

    fn valid_supply(s: &Supply) -> bool {
        s.version > 0
            && !s.generation.is_empty()
            && !s.executable.is_empty()
            && !s.audience.is_empty()
            && s.contacts == BTreeSet::from([s.credential_realm])
            && !s.destinations.is_empty()
            && s.destinations
                .iter()
                .all(|(dest, realm)| !dest.is_empty() && s.contacts.contains(realm))
    }

    fn valid_account(account: &Identity, registered: &Supply) -> bool {
        account.schema == registered.schema
            && ![
                &account.owner,
                &account.account,
                &account.credential,
                &account.home,
                &account.generation,
            ]
            .iter()
            .any(|v| v.is_empty())
    }

    impl Verifier {
        /// Construct a [`Verifier`] from fixed root-owned local trust files for `boundary`.
        ///
        /// Production callers cannot supply arbitrary paths or raw keys: every
        /// file and ancestor directory must be owned by `root` (UID 0), non-writable
        /// by group/other, within bounded size limits, with matching SHA-256 digests,
        /// strictly parsed floor policy agreeing with the manifest, valid enrollment
        /// inventory (`valid_inventory()`), and disjoint normalized custody homes.
        pub fn from_local_root(boundary: Boundary) -> Result<Self, LocalRootError> {
            let paths = LocalRootPaths::host_fixed(boundary);
            Self::load_sealed_local_root(&paths, Some(boundary), 0, true)
        }

        #[cfg(test)]
        pub(crate) fn from_local_root_for_test(
            paths: &LocalRootPaths,
            expected_uid: u32,
        ) -> Result<Self, LocalRootError> {
            Self::load_sealed_local_root(paths, None, expected_uid, false)
        }

        fn load_sealed_local_root(
            paths: &LocalRootPaths,
            expected_boundary: Option<Boundary>,
            expected_uid: u32,
            allow_root_nix_store_links: bool,
        ) -> Result<Self, LocalRootError> {
            let read = |p: &Path, max: u64| {
                read_sealed_regular_file(p, max, expected_uid, allow_root_nix_store_links)
            };
            let manifest_bytes = read(&paths.manifest, MAX_MANIFEST_BYTES)?;
            let key_bytes = read(&paths.verifying_key, MAX_KEY_BYTES)?;
            let floor_bytes = read(&paths.floor_file, MAX_FLOOR_BYTES)?;
            if floor_bytes.is_empty() {
                return Err(LocalRootError::InvalidFloor);
            }

            let manifest: LocalRootManifest =
                serde_json::from_slice(&manifest_bytes).map_err(|e| LocalRootError::Malformed {
                    line: e.line(),
                    column: e.column(),
                })?;
            if expected_boundary.is_some_and(|b| manifest.boundary != b)
                || manifest.version != 1
                || manifest.policy == 0
                || manifest.challenge.is_empty()
                || manifest.route.is_empty()
                || manifest.boot.is_empty()
                || !valid_static_ipv4(manifest.ipv4)
                || !is_lower_hex64(&manifest.enrollment_key_sha256)
                || !is_lower_hex64(&manifest.verifying_key_sha256)
                || !valid_supply(&manifest.registered)
            {
                return Err(LocalRootError::InvalidManifest);
            }

            let key = parse_verifying_key(&key_bytes)?;
            if hex_sha256(&key) != manifest.verifying_key_sha256 {
                return Err(LocalRootError::DigestMismatch);
            }

            let resolved_floor_digest = match manifest.boundary {
                Boundary::Machine => {
                    let floor_digest = manifest
                        .floor_digest
                        .as_deref()
                        .filter(|d| manifest.placement_file_digest.is_none() && is_lower_hex64(d))
                        .ok_or(LocalRootError::InvalidManifest)?;
                    if hex_sha256(&floor_bytes) != floor_digest {
                        return Err(LocalRootError::DigestMismatch);
                    }
                    let floor_policy = parse_floor_policy(&floor_bytes)?;
                    verify_floor_matches_manifest(&floor_policy, &manifest)?;
                    floor_digest.to_owned()
                }
                Boundary::Controller => {
                    let placement_digest = manifest
                        .placement_file_digest
                        .as_deref()
                        .filter(|d| is_lower_hex64(d))
                        .ok_or(LocalRootError::InvalidManifest)?;
                    if hex_sha256(&floor_bytes) != placement_digest {
                        return Err(LocalRootError::DigestMismatch);
                    }
                    let placement = parse_controller_placement_floor(&floor_bytes)?;
                    verify_controller_placement_matches_manifest(&placement, &manifest)?
                }
            };

            let roots = Roots {
                boundary: manifest.boundary,
                key,
                ovh: manifest.ovh,
                ipv4: manifest.ipv4,
                enrollment: manifest.enrollment,
                kind: manifest.kind,
                digest: resolved_floor_digest,
                challenge: manifest.challenge,
                route: manifest.route,
                policy: manifest.policy,
                boot: manifest.boot,
                enrollments: manifest.enrollments,
                antigravity_runtime: manifest.antigravity_runtime,
                other_homes: manifest.other_homes,
                google: manifest.google,
                registered: manifest.registered,
                account: manifest.account,
            };
            if !roots.valid_inventory() {
                return Err(LocalRootError::InvalidInventory);
            }
            if !valid_account(&roots.account, &roots.registered) || !roots.separate_home() {
                return Err(LocalRootError::InvalidCustody);
            }

            Ok(Self {
                roots,
                sequence: 0,
                issued: BTreeSet::new(),
                issuer: std::sync::Arc::new(()),
            })
        }
    }
}
