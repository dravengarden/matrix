//! Wire format from components/machine/src/machine_floor/observation.rs at 68e580ad7ad79c634f211474a3e522253b27a265.
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;
pub const PREFIX: &str = "matrix.egress_facts.v1:";
// Both sides validate the route observation even when a LAN address is not pinned.
pub fn valid_address(ip: Ipv4Addr) -> bool {
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_multicast()
        || ip.is_link_local()
        || ip.is_broadcast())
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
