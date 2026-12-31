//! Read-only Card vocabulary, after src/portolan/cards.rs. A kind keeps its
//! facts and links; a facet is only named when the new service has its source.
use hmac::{Hmac, Mac as _};
use sha2::Sha256;

pub const REV: &str = "matrix.card.v1";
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
    kind!("agent",[runtime:string,backend:string,usable:boolean,revision:number],&[("account",1),("runtime",1)],&[]),
    kind!("route",[candidates:number],&[("agent",8)],&[]),
    kind!("account",[provider:string,provider_key:string,eligible:boolean,ready:boolean],&[("identity",8),("entitlement",8)],&[]),
    kind!("identity",[verified:boolean],&[("account",8)],&[]),
    kind!("entitlement",[eligible:boolean],&[("account",1)],&[]),
    kind!("machine",[connected:boolean,schedulable:boolean,sessions:number],&[],&[]),
    kind!("service",[active:boolean],&[],&[]),
    kind!("session",[runtime:string,status:string,queued:number],&[("machine",1),("runtime",1)],&["stream"]),
    kind!("call",[runtime:string,status:string],&[("session",1)],&[]),
    kind!("runtime",[available:boolean],&[("machine",8)],&[]),
    kind!("model",[family:string,vendor:string,maker:string,revision:number],&[("offering",8)],&[]),
    kind!("skill",[revision:number,bindings:number],&[("agent",8)],&[]),
    kind!("mcp_server",[revision:number,bindings:number],&[("agent",8)],&[]),
    kind!("policy_profile",[revision:number,bindings:number,shared:boolean],&[("agent",8)],&[]),
    kind!("automation",[active_revision:string,pending_revision:string,approval_pending:boolean,status:string],&[],&[]),
    kind!("workspace",[available:boolean],&[("machine",1)],&[]),
    kind!("provider",[provider_key:string,revision:number],&[("account",8),("runtime",1),("offering",8)],&[]),
    kind!("offering",[revision:number,task:string,context_window:number],&[("provider",1),("model",1),("runtime",1),("agent",8)],&[]),
];
/// Process-local keys deliberately invalidate continuations across restarts.
pub struct CursorKey(Vec<u8>);
impl CursorKey {
    pub fn generate() -> Self {
        let mut key = vec![0; 32];
        getrandom::fill(&mut key).expect("system random");
        Self(key)
    }
    fn mac(&self, bytes: &[u8]) -> Hmac<Sha256> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.0).expect("any key length");
        mac.update(bytes);
        mac
    }
    pub fn sign(&self, bytes: &[u8]) -> Vec<u8> {
        self.mac(bytes).finalize().into_bytes().to_vec()
    }
    pub fn verify(&self, bytes: &[u8], tag: &[u8]) -> bool {
        self.mac(bytes).verify_slice(tag).is_ok()
    }
}

/// The kinds that a caller may read. The same profile decides discovery and
/// every read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Profile(u32);
impl Profile {
    pub const OFF: Self = Self(0);
    #[cfg(test)]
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
/// The kinds with a source in the new service. The others of the old Matrix
/// (agent, route, runtime, provider and so on) are not visible, as in an old
/// release that had not verified them.
pub const VERIFIED: &[&str] = &[
    "account",
    "machine",
    "session",
    "call",
    "model",
    "automation",
    "workspace",
];
