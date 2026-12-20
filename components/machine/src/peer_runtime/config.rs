use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::net::IpAddr;
use std::os::fd::OwnedFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path};

use anyhow::{Context, Result, ensure};
use rustix::fs::{Mode, OFlags, fstat, open, openat};
use serde::Deserialize;

use crate::dialer::{NodeEndpoints, NodeId};
use crate::passthrough_policy::{
    HostPlacementPolicy, NodeRole, PeerRpcKind, PlacementDenial, PlacementRequest,
    evaluate_placement,
};

const LIMIT: u64 = 64 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Floor {
    local: HostPlacementPolicy,
    #[serde(default)]
    peers: Vec<HostPlacementPolicy>,
    #[serde(default)]
    revoked_generation: BTreeMap<String, u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Placement {
    local: HostPlacementPolicy,
    #[serde(default)]
    peers: Vec<PeerConfig>,
}

/// Static binding to match against verified membership before installation.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerConfig {
    pub policy: HostPlacementPolicy,
    pub generation: u64,
    #[serde(default)]
    pub lan_ips: Vec<IpAddr>,
    pub tailnet_ip: Option<IpAddr>,
    pub edge_hostname: Option<String>,
}

impl PeerConfig {
    pub fn endpoints(&self) -> NodeEndpoints {
        NodeEndpoints {
            lan_ips: self.lan_ips.clone(),
            tailnet_ip: self.tailnet_ip,
            edge_hostname: self.edge_hostname.clone(),
        }
    }
}

pub struct PeerRuntimeConfig {
    pub local: HostPlacementPolicy,
    pub peers: Vec<PeerConfig>,
    pub revocations: Vec<(NodeId, u64)>,
}

/// Both files have a required [local] policy. Floor [[peers]] are policy
/// ceilings, placement [[peers]] contain generation, endpoints and [peers.policy].
/// The floor's [revoked_generation] also covers absent peers.
pub struct PolicyLoader {
    expected_owner_uid: Option<u32>,
}

impl Default for PolicyLoader {
    fn default() -> Self {
        Self {
            expected_owner_uid: Some(0),
        }
    }
}

impl PolicyLoader {
    #[cfg(test)]
    pub(super) fn for_test(expected_owner_uid: Option<u32>) -> Self {
        Self { expected_owner_uid }
    }

    /// Pin both reads to the same verified directory, even across renames.
    pub fn load(&self, directory: &Path) -> Result<PeerRuntimeConfig> {
        let dir = self.open_directory(directory)?;
        let floor: Floor = toml::from_str(&read_policy(
            &dir,
            "machine-floor.toml",
            self.expected_owner_uid,
        )?)
        .map_err(|error| {
            anyhow::anyhow!(
                "invalid machine-floor.toml at byte range {:?}",
                error.span()
            )
        })?;
        let placement: Placement = toml::from_str(&read_policy(&dir, "placement.toml", None)?)
            .map_err(|error| {
                anyhow::anyhow!("invalid placement.toml at byte range {:?}", error.span())
            })?;
        resolve(floor, placement)
    }

    fn open_directory(&self, directory: &Path) -> Result<OwnedFd> {
        if self.expected_owner_uid == Some(0) {
            ensure!(
                directory.is_absolute()
                    && !directory.components().any(|c| c == Component::ParentDir),
                "policy directory must be absolute without parent traversal"
            );
            // Check from the root down so each lookup starts in a trusted parent.
            let mut path = std::path::PathBuf::new();
            for component in directory.components() {
                path.push(component);
                let meta = std::fs::symlink_metadata(&path)?;
                ensure!(
                    meta.is_dir() && meta.uid() == 0 && meta.mode() & 0o022 == 0,
                    "untrusted policy directory ancestor"
                );
            }
        }
        let dir = open(
            directory,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        let stat = fstat(&dir)?;
        ensure!(
            self.expected_owner_uid.is_none_or(|uid| uid == stat.st_uid)
                && stat.st_mode & 0o022 == 0,
            "untrusted policy directory"
        );
        Ok(dir)
    }
}

fn read_policy(dir: &OwnedFd, name: &str, expected_owner_uid: Option<u32>) -> Result<String> {
    let file = File::from(openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && meta.len() <= LIMIT
            && expected_owner_uid.is_none_or(|uid| uid == meta.uid())
            && meta.mode() & 0o022 == 0,
        "untrusted {name}"
    );
    let mut data = String::new();
    file.take(LIMIT + 1).read_to_string(&mut data)?;
    ensure!(data.len() as u64 <= LIMIT, "{name} exceeds size limit");
    Ok(data)
}

fn resolve(floor: Floor, mut placement: Placement) -> Result<PeerRuntimeConfig> {
    narrow(&floor.local, &mut placement.local)?;
    let mut ceilings = BTreeMap::new();
    for policy in &floor.peers {
        validate(policy)?;
        ensure!(
            policy.host_id != floor.local.host_id
                && ceilings.insert(&policy.host_id, policy).is_none(),
            "duplicate floor peer"
        );
    }
    for id in floor.revoked_generation.keys() {
        ensure!(
            valid_host(id) && id != &floor.local.host_id,
            "invalid revocation identity"
        );
    }
    for peer in &mut placement.peers {
        let id = &peer.policy.host_id;
        let ceiling = ceilings
            .remove(id)
            .context("unknown or duplicate placement peer")?;
        ensure!(
            peer.generation
                > floor
                    .revoked_generation
                    .get(id)
                    .copied()
                    .unwrap_or_default(),
            "invalid or revoked peer generation"
        );
        narrow(ceiling, &mut peer.policy)?;
    }
    Ok(PeerRuntimeConfig {
        local: placement.local,
        peers: placement.peers,
        revocations: floor
            .revoked_generation
            .into_iter()
            .map(|(id, g)| (NodeId(id), g))
            .collect(),
    })
}

pub(super) fn valid_host(id: &str) -> bool {
    !id.is_empty()
        && id != "matrix.local-loopback"
        && id.parse::<IpAddr>().is_err()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        && id.split('.').all(|part| !part.is_empty())
}

fn validate(policy: &HostPlacementPolicy) -> Result<()> {
    ensure!(
        valid_host(&policy.host_id)
            && policy
                .pin_runtime_host
                .iter()
                .chain(&policy.allow_fallback_hosts)
                .all(|id| valid_host(id))
            && policy
                .deny_vendors
                .iter()
                .all(|id| !id.is_empty() && !id.contains(char::is_whitespace)),
        "invalid placement identity"
    );
    let mut directions = HashSet::new();
    for rule in &policy.allowed_peer_rpcs {
        ensure!(
            rule.to == policy.role && directions.insert(rule.from as u8),
            "duplicate or misdirected peer rule"
        );
        for &kind in &rule.kinds {
            // A forwarding grant is intentionally absent during static validation.
            let result = evaluate_placement(
                policy,
                PlacementRequest::PeerRpc {
                    peer_id: &policy.host_id,
                    peer_role: rule.from,
                    kind,
                    forward: None,
                },
            );
            ensure!(
                result.is_ok()
                    || (kind == PeerRpcKind::HostedSessionMcpForward
                        && policy.role == NodeRole::Home
                        && result == Err(PlacementDenial::MissingOrMismatchedGrant)),
                "peer rule exceeds role ceiling"
            );
        }
    }
    Ok(())
}

// Require the proposed policy itself to be the intersection. Silently trimming
// an overbroad proposal would mask configuration mistakes during deployment.
fn narrow(floor: &HostPlacementPolicy, proposed: &mut HostPlacementPolicy) -> Result<()> {
    validate(floor)?;
    validate(proposed)?;
    ensure!(
        floor.host_id == proposed.host_id && floor.role == proposed.role,
        "floor identity mismatch"
    );
    ensure!(
        floor.deny_vendors.is_subset(&proposed.deny_vendors),
        "vendor denial removed"
    );
    ensure!(
        !proposed.allow_duplicate_login || floor.allow_duplicate_login,
        "duplicate login widened"
    );
    if let Some(pin) = &floor.pin_runtime_host {
        ensure!(
            proposed
                .pin_runtime_host
                .as_ref()
                .is_none_or(|id| id == pin),
            "runtime pin changed"
        );
        proposed.pin_runtime_host = Some(pin.clone());
    }
    if floor.pin_runtime_host.is_some() || !floor.allow_fallback_hosts.is_empty() {
        ensure!(
            proposed
                .allow_fallback_hosts
                .is_subset(&floor.allow_fallback_hosts),
            "fallback hosts widened"
        );
    }
    for rule in &proposed.allowed_peer_rpcs {
        ensure!(
            floor
                .allowed_peer_rpcs
                .iter()
                .any(|limit| limit.from == rule.from
                    && limit.to == rule.to
                    && rule.kinds.is_subset(&limit.kinds)),
            "peer RPCs widened"
        );
    }
    Ok(())
}
