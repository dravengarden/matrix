//! Read-only Card vocabulary. Configuration leaves retain their original writer.
pub const REV: &str = "matrix.card.v1";
pub const RESERVED: &[&str] = &[
    "channel",
    "board",
    "watch",
    "artifact",
    "task",
    "operation",
    "approval",
];
pub const INDEX: &[&str] = &["ref", "kind", "name", "summary", "state", "rev"];
pub struct Kind {
    pub name: &'static str,
    pub facts: &'static [(&'static str, &'static str)],
    pub links: &'static [(&'static str, usize)],
    pub facets: &'static [&'static str],
}
macro_rules! kind {
    ($name:literal, [$($key:ident:$ty:ident),*], $links:expr,$facets:expr) => {
        Kind{name:$name,facts:&[$((stringify!($key),stringify!($ty))),*],links:$links,facets:$facets}
    };
}
pub static KINDS: &[Kind] = &[
    kind!("agent",[runtime:string,backend:string,usable:boolean,revision:number],&[("account",1),("runtime",1)],&["usage","placement","eligibility","budget"]),
    kind!("route",[candidates:number],&[("agent",8)],&["placement","eligibility"]),
    kind!("account",[provider:string,provider_key:string,eligible:boolean,ready:boolean],&[("identity",8),("entitlement",8)],&["usage","quota_pools","eligibility","budget"]),
    kind!("identity",[verified:boolean],&[("account",8)],&[]),
    kind!("entitlement",[eligible:boolean],&[("account",1)],&[]),
    kind!("machine",[connected:boolean,schedulable:boolean,sessions:number],&[],&["declared_budgets","placement"]),
    kind!("service",[active:boolean],&[],&["budget"]),
    kind!("session",[runtime:string,status:string,queued:number],&[("machine",1),("runtime",1)],&["stream","placement","budget","environment"]),
    kind!("call",[runtime:string,status:string],&[("session",1)],&[]),
    kind!("runtime",[available:boolean],&[("machine",8)],&[]),
    kind!("model",[family:string,vendor:string,maker:string,revision:number],&[("offering",8)],&["supply"]),
    kind!("skill",[revision:number,bindings:number],&[("agent",8)],&["bindings"]),
    kind!("mcp_server",[revision:number,bindings:number],&[("agent",8)],&["bindings"]),
    kind!("policy_profile",[revision:number,bindings:number,shared:boolean],&[("agent",8)],&["bindings"]),
    kind!("automation",[active_revision:string,pending_revision:string,approval_pending:boolean,status:string],&[],&[]),
    kind!("workspace",[available:boolean],&[("machine",1)],&["placement","projects","environment"]),
    kind!("provider",[provider_key:string,revision:number],&[("account",8),("runtime",1),("offering",8)],&["supply","eligibility"]),
    kind!("offering",[revision:number,task:string,context_window:number],&[("provider",1),("model",1),("runtime",1),("agent",8)],&["supply","placement","eligibility","budget"]),
];
pub fn sections(kind: &str) -> impl Iterator<Item = &'static super::registry::ConfigSurface> {
    let writer = match kind {
        "machine" => "device",
        "service" => "service",
        _ => "",
    };
    super::registry::REGISTRY.values().filter(move |s| {
        s.writer == writer && matches!(s.card, super::registry::Card::Field { .. })
    })
}

/// Process-local keys deliberately invalidate continuations across restarts.
pub struct CursorKey(ring::hmac::Key);
impl CursorKey {
    pub fn generate() -> Self {
        Self(
            ring::hmac::Key::generate(ring::hmac::HMAC_SHA256, &ring::rand::SystemRandom::new())
                .expect("system random"),
        )
    }
    pub fn sign(&self, bytes: &[u8]) -> Vec<u8> {
        ring::hmac::sign(&self.0, bytes).as_ref().into()
    }
    pub fn verify(&self, bytes: &[u8], tag: &[u8]) -> bool {
        ring::hmac::verify(&self.0, bytes, tag).is_ok()
    }
}

/// Release-time policy. Only a benchmarked release should replace OFF.
/// A rollback uses the same empty profile for every discovery and read path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Profile(u32);
impl Profile {
    pub const OFF: Self = Self(0);
    pub const ALL: Self = Self((1 << KINDS.len()) - 1);
    pub fn verified(names: &[&str]) -> Self {
        Self(
            KINDS
                .iter()
                .enumerate()
                .filter(|(_, k)| names.contains(&k.name))
                .fold(0, |bits, (i, _)| bits | (1 << i)),
        )
    }
    pub fn product(self, operator: bool, owner: bool) -> Self {
        let base = self.scoped(operator);
        if owner {
            base
        } else {
            Self(
                base.0
                    & !Self::verified(&[
                        "skill",
                        "mcp_server",
                        "policy_profile",
                        "provider",
                        "offering",
                    ])
                    .0,
            )
        }
    }
    /// Expose the `offering` kind for a non-owner grantee holding active
    /// non-revoked, non-expired Account Grants (`req-v2a106`).
    pub fn with_granted_offerings(self) -> Self {
        Self(self.0 | Self::verified(&["offering"]).0)
    }
    pub fn independent(self) -> Self {
        Self(self.0 & !Self::verified(&["session", "call"]).0)
    }
    pub fn scoped(self, operator: bool) -> Self {
        if operator {
            self
        } else {
            Self(self.0 & Self::verified(&["session", "call", "model"]).0)
        }
    }
    pub fn names(self) -> impl Iterator<Item = &'static str> {
        KINDS
            .iter()
            .enumerate()
            .filter(move |(i, _)| self.0 & (1 << i) != 0)
            .map(|(_, k)| k.name)
    }
    pub fn allows(self, k: &str) -> bool {
        self.names().any(|n| n == k)
    }
}
/// Release manifest is compiled into the Controller. Selecting a winner
/// teaches one surface while both compatible spellings share the broker.
pub struct Release {
    pub winner: Option<Winner>,
    pub verified: &'static [&'static str],
}
#[derive(Clone, Copy)]
pub struct Winner {
    pub curried: bool,
    pub checker: bool,
    pub strict_null_checks: bool,
    pub deadline_ms: u64,
}
impl Release {
    pub fn profile(&self) -> Profile {
        if self.winner.is_some() {
            Profile::verified(self.verified)
        } else {
            Profile::OFF
        }
    }
}
pub const RELEASE: Release = Release {
    winner: Some(Winner {
        curried: true,
        checker: true,
        strict_null_checks: false,
        deadline_ms: 150,
    }),
    verified: &[
        "agent",
        "route",
        "account",
        "identity",
        "entitlement",
        "machine",
        "service",
        "session",
        "call",
        "runtime",
        "model",
        "skill",
        "mcp_server",
        "policy_profile",
        "automation",
        "workspace",
        "provider",
        "offering",
    ],
};
