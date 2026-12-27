//! Rules from components/machine/src/machine_floor.rs and machine_floor/egress.rs
//! at 68e580ad7ad79c634f211474a3e522253b27a265. Health is observed on the Machine.
use crate::{
    Refusal,
    observation::{Facts, valid_address},
    signature::Key,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, net::Ipv4Addr, path::Path};

#[derive(Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
enum Vendor {
    Google,
    Anthropic,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    ipv4_egress: Option<Ipv4Addr>,
    require_network: String,
    egress_profile: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    kind: String,
    launcher: String,
    proxy_socket: String,
    health_file: String,
    max_health_age_secs: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    enrollment_key_sha256: String,
    deny_vendors: Vec<Vendor>,
    vendor: BTreeMap<Vendor, Rule>,
    #[serde(default)]
    egress_profiles: BTreeMap<String, Profile>,
    #[serde(rename = "p10_enforcement", default)]
    _p10: bool,
}

pub(super) struct Policy {
    pub key: Key,
    digest: String,
    google: Option<Ipv4Addr>,
    anthropic: Option<Ipv4Addr>,
}

impl Policy {
    pub fn parse(text: &str, key: &str, expected: &str) -> Result<Self, Refusal> {
        let digest = format!("{:x}", Sha256::digest(text));
        if digest != expected {
            return Err(Refusal::Digest);
        }
        let d: Document = toml::from_str(text).map_err(|_| Refusal::Policy)?;
        let key = Key::pinned(key, &d.enrollment_key_sha256)?;
        if d.version != 1 || d.deny_vendors.len() > 1 || d.deny_vendors.contains(&Vendor::Google) {
            return Err(Refusal::Policy);
        }
        for (name, p) in &d.egress_profiles {
            if name.trim().is_empty()
                || p.kind != "unix_http_netns_v1"
                || p.max_health_age_secs == 0
                || [&p.launcher, &p.proxy_socket, &p.health_file]
                    .iter()
                    .any(|v| !Path::new(v).is_absolute() || v.contains('\0'))
            {
                return Err(Refusal::Policy);
            }
        }
        let lan = d.deny_vendors.contains(&Vendor::Anthropic)
            && !d.vendor.contains_key(&Vendor::Anthropic);
        for (vendor, r) in &d.vendor {
            if r.require_network != "ipv4_only_v1"
                || !r.ipv4_egress.map_or(lan, valid_address)
                || r.egress_profile.as_ref().is_some_and(|n| {
                    *vendor != Vendor::Google || !d.egress_profiles.contains_key(n)
                })
            {
                return Err(Refusal::Policy);
            }
        }
        let google = d
            .vendor
            .get(&Vendor::Google)
            .ok_or(Refusal::Policy)?
            .ipv4_egress;
        let anthropic = d
            .vendor
            .get(&Vendor::Anthropic)
            .filter(|_| !d.deny_vendors.contains(&Vendor::Anthropic))
            .and_then(|r| r.ipv4_egress);
        Ok(Self {
            key,
            digest,
            google,
            anthropic,
        })
    }

    pub fn check(&self, f: &Facts) -> Result<(), Refusal> {
        if f.floor_file_digest != self.digest {
            return Err(Refusal::Digest);
        }
        if f.global_ipv6_route {
            return Err(Refusal::Ipv6);
        }
        if !valid_address(f.ipv4_egress) || self.google.is_some_and(|ip| ip != f.ipv4_egress) {
            return Err(Refusal::Route);
        }
        if !f.authorized.google || f.authorized.anthropic != (self.anthropic == Some(f.ipv4_egress))
        {
            return Err(Refusal::Authorization);
        }
        if !f.confinement_capable {
            return Err(Refusal::Confinement);
        }
        Ok(())
    }
}
