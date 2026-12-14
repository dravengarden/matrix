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
    kind!("agent",[runtime:string,backend:string,usable:boolean,revision:number],&[("account",1),("runtime",1)],&[]),
    kind!("route",[candidates:number],&[("agent",8)],&[]),
    kind!("account",[provider:string,eligible:boolean,ready:boolean],&[("identity",8),("entitlement",8)],&[]),
    kind!("identity",[verified:boolean],&[("account",8)],&[]),
    kind!("entitlement",[eligible:boolean],&[("account",1)],&[]),
    kind!("machine",[connected:boolean,schedulable:boolean,sessions:number],&[],&["declared_budgets"]),
    kind!("service",[active:boolean],&[],&[]),
    kind!("session",[runtime:string,status:string,queued:number],&[("machine",1),("runtime",1)],&["stream"]),
    kind!("call",[runtime:string,status:string],&[("session",1)],&[]),
    kind!("runtime",[available:boolean],&[("machine",8)],&[]),
    kind!("model",[family:string,vendor:string],&[],&[]),
    kind!("workspace",[available:boolean],&[("machine",1)],&["placement","projects"]),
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
