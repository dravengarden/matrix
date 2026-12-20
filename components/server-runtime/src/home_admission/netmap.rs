use std::collections::{BTreeMap, BTreeSet};

use matrix_server_auth::netmap::{
    CacheFreshness, Netmap, NetmapFloorState, OwnerKeyPins, apply_netmap, evaluate_cache_freshness,
};

use super::{AdmissionError, AdmissionOrigin};

const LOOPBACK: &str = "matrix.local-loopback";

struct Peer {
    generation: u64,
    role: String,
    reachable: bool,
}

type PersistFloors = Box<dyn FnMut(&NetmapFloorState) -> anyhow::Result<()> + Send>;

/// Local verified membership and rollback floors. The host loads and durably
/// stores the floors outside the Home backup, including on clock advances.
pub struct NetmapVerifier {
    pins: OwnerKeyPins,
    floors: NetmapFloorState,
    persist: PersistFloors,
    pending_revoked: BTreeSet<String>,
    map: Option<Netmap>,
    peers: BTreeMap<String, Peer>,
}

#[derive(Debug)]
pub(crate) enum NetmapApplyError {
    Conflict(anyhow::Error),
    Persistence(anyhow::Error),
}

impl NetmapVerifier {
    pub fn new(
        pins: OwnerKeyPins,
        floors: NetmapFloorState,
        persist: impl FnMut(&NetmapFloorState) -> anyhow::Result<()> + Send + 'static,
    ) -> Self {
        Self {
            pins,
            floors,
            persist: Box::new(persist),
            pending_revoked: BTreeSet::new(),
            map: None,
            peers: BTreeMap::new(),
        }
    }

    /// Only accept an authenticated envelope. Close newly revoked connections
    /// before serving traffic again. A floor write failure fences the cache.
    pub fn apply_authenticated(&mut self, map: Netmap, now_ms: i64) -> anyhow::Result<Vec<String>> {
        self.apply_authenticated_typed(map, now_ms)
            .map_err(|error| match error {
                NetmapApplyError::Conflict(source) | NetmapApplyError::Persistence(source) => {
                    source
                }
            })
    }

    /// Keep rejection before floor advancement distinct from a failed durable write.
    pub(crate) fn apply_authenticated_typed(
        &mut self,
        map: Netmap,
        now_ms: i64,
    ) -> Result<Vec<String>, NetmapApplyError> {
        let applied = apply_netmap(&mut self.floors, &self.pins, &map, now_ms)
            .map_err(NetmapApplyError::Conflict)?;
        self.map = None;
        self.peers.clear();
        // The floors have already advanced. Reapplying the same map after a
        // failed write won't report these disconnects a second time.
        self.pending_revoked.extend(applied.newly_revoked);
        (self.persist)(&self.floors).map_err(NetmapApplyError::Persistence)?;
        for entry in applied.verified_entries {
            let id = entry.identity;
            if id.node_id == LOOPBACK || id.generation == 0 || i64::try_from(id.generation).is_err()
            {
                continue;
            }
            self.peers.insert(
                id.node_id.clone(),
                Peer {
                    generation: id.generation,
                    role: id.role.clone(),
                    reachable: entry.hints.is_some_and(|hints| {
                        !hints.lan_ips.is_empty()
                            || hints.tailnet_ip.is_some()
                            || hints
                                .edge_hostname
                                .as_ref()
                                .is_some_and(|s| !s.trim().is_empty())
                    }),
                },
            );
        }
        self.map = Some(map);
        Ok(std::mem::take(&mut self.pending_revoked)
            .into_iter()
            .collect())
    }

    /// Observe time exactly once, including for local reads and failed remote
    /// authentication. A successful remote check implies a fresh, durable map.
    pub(crate) fn authenticated_status(
        &mut self,
        origin: AdmissionOrigin<'_>,
        now_ms: i64,
    ) -> Result<(&NetmapFloorState, bool), AdmissionError> {
        let fresh = match origin {
            AdmissionOrigin::LocalLoopback => self.observe(now_ms).remote_auth_allowed,
            AdmissionOrigin::RemotePeer { .. } => {
                self.authenticate(origin, now_ms)?;
                true
            }
        };
        Ok((&self.floors, fresh))
    }

    pub(super) fn observe(&mut self, now_ms: i64) -> CacheFreshness {
        let previous = self.floors.highest_observed_ms;
        let mut fresh = if let Some(map) = &self.map {
            evaluate_cache_freshness(&mut self.floors, map, now_ms)
        } else {
            self.floors.highest_observed_ms = previous.max(now_ms);
            CacheFreshness {
                local_session_allowed: true,
                remote_auth_allowed: false,
            }
        };
        if now_ms > previous
            && let Err(error) = (self.persist)(&self.floors)
        {
            tracing::error!(%error, "failed to persist netmap clock floor");
            self.map = None;
            self.peers.clear();
            fresh.remote_auth_allowed = false;
        }
        fresh
    }

    pub(super) fn reachable_home(&self, node_id: &str) -> bool {
        self.peers
            .get(node_id)
            .is_some_and(|peer| peer.role == "home" && peer.reachable)
    }

    pub(super) fn authenticate<'a>(
        &mut self,
        origin: AdmissionOrigin<'a>,
        now_ms: i64,
    ) -> Result<(&'a str, i64), AdmissionError> {
        let fresh = self.observe(now_ms);
        let AdmissionOrigin::RemotePeer {
            peer_node_id,
            presentation_generation,
        } = origin
        else {
            return fresh
                .local_session_allowed
                .then_some((LOOPBACK, 1))
                .ok_or(AdmissionError::RemoteAuthStale);
        };
        if !fresh.remote_auth_allowed {
            return Err(AdmissionError::RemoteAuthStale);
        }
        if self
            .floors
            .revoked_generations
            .get(peer_node_id)
            .is_some_and(|&floor| presentation_generation <= floor)
        {
            return Err(AdmissionError::PeerRevoked);
        }
        let peer = self
            .peers
            .get(peer_node_id)
            .ok_or(AdmissionError::PeerUnknown)?;
        if presentation_generation != peer.generation {
            return Err(AdmissionError::PeerRevoked);
        }
        if !matches!(peer.role.as_str(), "home" | "client" | "browser") {
            return Err(AdmissionError::PeerRoleDenied);
        }
        Ok((peer_node_id, presentation_generation as i64))
    }
}
