use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{Netmap, OwnerKeyPins, verify::verify_entry};

const MAX_VALIDITY_MS: i64 = 24 * 60 * 60 * 1000;

/// Store together outside the backup rollback domain. Default is only
/// for initial provisioning, never recovery from a failed floor read.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetmapFloorState {
    pub highest_seq: u64,
    pub revoked_generations: BTreeMap<String, u64>,
    /// Distinguishes first use (including sequence zero) from a replay.
    accepted_digest: Option<[u8; 32]>,
}

/// Apply a Cardea-authenticated payload atomically in memory. Persist the
/// updated floor before admitting peers and close connections for every
/// returned node whose revocation floor advanced. Expired maps can still
/// convey removals but cannot authorize remote access.
pub fn apply_netmap(
    state: &mut NetmapFloorState,
    pins: &OwnerKeyPins,
    netmap: &Netmap,
    now_ms: i64,
) -> Result<Vec<String>> {
    ensure!(
        netmap.seq >= state.highest_seq,
        "netmap sequence regression"
    );
    ensure!(
        netmap.not_after_ms <= now_ms.saturating_add(MAX_VALIDITY_MS),
        "netmap exceeds 24 hour validity"
    );
    let digest: [u8; 32] = Sha256::digest(serde_json::to_vec(netmap)?).into();
    if netmap.seq == state.highest_seq {
        ensure!(
            state.accepted_digest == Some(digest)
                || (netmap.seq == 0 && state.accepted_digest.is_none()),
            "different netmap at the same sequence"
        );
    }

    let mut revoked = state.revoked_generations.clone();
    let mut newly_revoked = BTreeSet::new();
    for removal in &netmap.revocations {
        let id = &removal.node_id;
        ensure!(!id.trim().is_empty(), "missing revoked node id");
        let generation = removal.revoked_generation;
        if revoked
            .get(id)
            .is_none_or(|previous| generation > *previous)
        {
            revoked.insert(id.clone(), generation);
            newly_revoked.insert(id.clone());
        }
    }

    let mut seen = BTreeSet::new();
    for entry in &netmap.entries {
        let identity = &entry.identity;
        let id = &identity.node_id;
        ensure!(!id.trim().is_empty(), "missing node id");
        ensure!(seen.insert(id), "duplicate active node");
        ensure!(
            revoked
                .get(id)
                .is_none_or(|floor| identity.generation > *floor),
            "revoked node generation"
        );
        verify_entry(pins, entry)?;
    }

    *state = NetmapFloorState {
        highest_seq: netmap.seq,
        revoked_generations: revoked,
        accepted_digest: Some(digest),
    };
    Ok(newly_revoked.into_iter().collect())
}

#[derive(Debug, PartialEq, Eq)]
pub struct CacheFreshness {
    pub local_session_allowed: bool,
    pub remote_auth_allowed: bool,
}

/// Evaluate an already verified map. Re-reading never renews its deadline.
pub fn evaluate_cache_freshness(netmap: &Netmap, now_ms: i64) -> CacheFreshness {
    CacheFreshness {
        local_session_allowed: true,
        remote_auth_allowed: now_ms <= netmap.not_after_ms,
    }
}
