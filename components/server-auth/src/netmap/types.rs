use std::net::IpAddr;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Netmap {
    pub seq: u64,
    pub not_after_ms: i64,
    pub entries: Vec<NetmapEntry>,
    pub revocations: Vec<NodeRevocation>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetmapEntry {
    pub identity: StableNodeIdentity,
    /// P-256/SHA-256 signature in fixed-width r || s form.
    pub owner_signature: Vec<u8>,
    pub hints: EndpointHints,
    /// Same signature format, made by the enrolled node.
    pub hints_signature: Vec<u8>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StableNodeIdentity {
    pub node_id: String,
    pub role: String,
    /// DER-encoded SubjectPublicKeyInfo.
    pub pubkey_p256_spki: Vec<u8>,
    pub generation: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EndpointHints {
    pub lan_ips: Vec<IpAddr>,
    pub tailnet_ip: Option<IpAddr>,
    pub edge_hostname: Option<String>,
    pub sealing_pubkey_hint: Option<[u8; 32]>,
    pub issued_at_ms: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeRevocation {
    pub node_id: String,
    pub revoked_generation: u64,
}
