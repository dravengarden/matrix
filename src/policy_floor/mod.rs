//! matrix-policy-floor. Kept inside the shared crate while retained workers pin
//! Cargo.toml and Cargo.lock. No trust root or effect adapter installed in A.
mod permit;
pub use permit::*;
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

// No public bootstrap from caller-supplied keys. The P10-B local file
// adapter must install these independently at each enforcement boundary.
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
