use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    EndpointHints, Netmap, OwnerKeyPins, StableNodeIdentity,
    verify::{verify_hints, verify_identity},
};

const MAX_VALIDITY_MS: i64 = 24 * 60 * 60 * 1000;

/// Store together outside the backup rollback domain. Default is only
/// for initial provisioning, never recovery from a failed floor read.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetmapFloorState {
    pub highest_seq: u64,
    pub revoked_generations: BTreeMap<String, u64>,
    pub highest_observed_ms: i64,
    /// Distinguishes first use (including sequence zero) from a replay.
    accepted_digest: Option<[u8; 32]>,
}

#[derive(Debug)]
pub struct VerifiedEntry<'a> {
    pub identity: &'a StableNodeIdentity,
    pub hints: Option<&'a EndpointHints>,
}

#[derive(Debug)]
pub struct AppliedNetmap<'a> {
    pub newly_revoked: Vec<String>,
    pub verified_entries: Vec<VerifiedEntry<'a>>,
    pub freshness: CacheFreshness,
}

fn map_digest(netmap: &Netmap) -> Result<[u8; 32]> {
    Ok(Sha256::digest(serde_json::to_vec(netmap)?).into())
}

/// Apply only a Cardea-authenticated payload. Persist the updated floors
/// and close revoked connections before admitting peers. Use only verified
/// entries, and only while freshness permits remote authentication.
pub fn apply_netmap<'a>(
    state: &mut NetmapFloorState,
    pins: &OwnerKeyPins,
    netmap: &'a Netmap,
    now_ms: i64,
) -> Result<AppliedNetmap<'a>> {
    ensure!(
        netmap.seq >= state.highest_seq,
        "netmap sequence regression"
    );
    let digest = map_digest(netmap)?;
    if netmap.seq == state.highest_seq {
        ensure!(
            state.accepted_digest == Some(digest)
                || (netmap.seq == 0 && state.accepted_digest.is_none()),
            "different netmap at the same sequence"
        );
    }

    // Cardea alone can remove nodes. No entry or time check may veto a
    // removal or cause us to forget the accepted sequence.
    let mut newly_revoked = BTreeSet::new();
    for removal in &netmap.revocations {
        let id = &removal.node_id;
        let generation = removal.revoked_generation;
        if state
            .revoked_generations
            .get(id)
            .is_none_or(|previous| generation > *previous)
        {
            state.revoked_generations.insert(id.clone(), generation);
            newly_revoked.insert(id.clone());
        }
    }
    state.highest_seq = netmap.seq;
    state.accepted_digest = Some(digest);
    let freshness = observe_time(state, netmap, now_ms);

    Ok(AppliedNetmap {
        newly_revoked: newly_revoked.into_iter().collect(),
        verified_entries: verify_entries(state, pins, netmap),
        freshness,
    })
}

fn verify_entries<'a>(
    state: &NetmapFloorState,
    pins: &OwnerKeyPins,
    netmap: &'a Netmap,
) -> Vec<VerifiedEntry<'a>> {
    let mut verified = Vec::new();
    let mut seen = BTreeSet::new();
    let mut ambiguous = BTreeSet::new();
    for entry in &netmap.entries {
        let identity = &entry.identity;
        let id = &identity.node_id;
        if state
            .revoked_generations
            .get(id)
            .is_some_and(|floor| identity.generation <= *floor)
        {
            continue;
        }
        let Ok(node) = verify_identity(pins, entry) else {
            continue;
        };
        // Only a second valid identity makes this node ambiguous. A bad
        // assertion cannot suppress another entry with the same ID.
        if !seen.insert(id) {
            ambiguous.insert(id);
            continue;
        }
        verified.push(VerifiedEntry {
            identity,
            hints: verify_hints(&node, entry).is_ok().then_some(&entry.hints),
        });
    }
    verified.retain(|entry| !ambiguous.contains(&entry.identity.node_id));
    verified
}

#[derive(Debug, PartialEq, Eq)]
pub struct CacheFreshness {
    pub local_session_allowed: bool,
    pub remote_auth_allowed: bool,
}

fn observe_time(state: &mut NetmapFloorState, netmap: &Netmap, now_ms: i64) -> CacheFreshness {
    state.highest_observed_ms = state.highest_observed_ms.max(now_ms);
    CacheFreshness {
        local_session_allowed: true,
        remote_auth_allowed: now_ms >= state.highest_observed_ms
            && now_ms <= netmap.not_after_ms
            && netmap.not_after_ms <= now_ms.saturating_add(MAX_VALIDITY_MS),
    }
}

/// Recheck the accepted cache without renewing its deadline. Persist the
/// clock floor even on expiry so a subsequent rollback cannot restore access.
pub fn evaluate_cache_freshness(
    state: &mut NetmapFloorState,
    netmap: &Netmap,
    now_ms: i64,
) -> CacheFreshness {
    let mut freshness = observe_time(state, netmap, now_ms);
    freshness.remote_auth_allowed &= netmap.seq == state.highest_seq
        && map_digest(netmap).is_ok_and(|digest| state.accepted_digest == Some(digest));
    freshness
}
