//! Resident-only extension. Never serialized in inventory, worker or Card data.
use anyhow::Result;
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::net::Ipv4Addr;

pub const GOOGLE_REFRESH: &str = "matrix.egress_facts.v1:refresh-google";
/// Capability Ping sent by Controllers that accept [`GOOGLE_REFRESH`] without
/// revoking Anthropic egress evidence. Older Machines ignore non-nonce Pings.
pub const GOOGLE_REFRESH_CAP: &str = "matrix.egress_facts.v1:cap-google-refresh";
pub const PREFIX: &str = "matrix.egress_facts.v1:";
// Both sides validate the route observation even when a LAN address is not pinned.
pub fn valid_address(ip: Ipv4Addr) -> bool {
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_multicast()
        || ip.is_link_local()
        || ip.is_broadcast())
}

pub fn enrollment(key: &str) -> Result<String> {
    let normalized = crate::machine_auth::validate_public_key(key)?;
    let blob = base64::engine::general_purpose::STANDARD.decode(
        normalized
            .split_once(' ')
            .ok_or_else(|| anyhow::anyhow!("missing key"))?
            .1,
    )?;
    Ok(format!("{:x}", Sha256::digest(blob)))
}
#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Facts {
    pub authorized: Authorization,
    pub ipv4_egress: Ipv4Addr,
    pub global_ipv6_route: bool,
    pub floor_file_digest: String,
    pub confinement_capable: bool,
    pub boot_id: String,
    pub observed_at_ms: i64,
}
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Authorization {
    pub anthropic: bool,
    pub google: bool,
}
impl Facts {
    pub fn proof(&self, epoch: &str, challenge: &str) -> Result<Vec<u8>> {
        Ok(serde_json::to_vec(&(PREFIX, epoch, challenge, self))?)
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub challenge: String,
    pub facts: Facts,
    pub signature: String,
}
