//! The transport supplies the verified peer identity, never a Pack field.
use std::{collections::BTreeMap, sync::Arc};

use anyhow::{Result, ensure};
use matrix_server_auth::netmap::{
    Netmap, NetmapFloorState, OwnerKeyPins, apply_netmap, evaluate_cache_freshness,
};

use crate::actor_ledger::Authority;
use crate::home_admission::{AdmissionError, AdmissionOrigin, NetmapVerifier};

type Persist = Arc<dyn Fn(&NetmapFloorState) -> Result<()> + Send + Sync>;

pub struct TurnAdmission {
    verifier: NetmapVerifier,
    pins: OwnerKeyPins,
    floors: NetmapFloorState,
    persist: Persist,
    map: Option<Netmap>,
    peers: BTreeMap<String, u64>,
}

impl TurnAdmission {
    /// Load floors from outside the rollback domain. Persistence must be durable
    /// before returning success, including advances of the observed clock.
    pub fn new(
        rp_id: &str,
        origin: &str,
        keys: Vec<Vec<u8>>,
        floors: NetmapFloorState,
        persist: impl Fn(&NetmapFloorState) -> Result<()> + Send + Sync + 'static,
    ) -> Result<Self> {
        let persist: Persist = Arc::new(persist);
        let save = persist.clone();
        let verifier = NetmapVerifier::new(
            OwnerKeyPins::new(rp_id, origin, keys.clone())?,
            floors.clone(),
            move |state| save(state),
        );
        Ok(Self {
            verifier,
            pins: OwnerKeyPins::new(rp_id, origin, keys)?,
            floors,
            persist,
            map: None,
            peers: BTreeMap::new(),
        })
    }

    pub(super) fn apply(&mut self, map: Netmap, now: i64) -> Result<Vec<String>> {
        // NetmapVerifier owns durable acceptance and pending disconnects. Its
        // session-only authenticate method is private. Project the same signed
        // entries through server-auth for turns, never trust raw map entries.
        let clock = now.max(self.floors.highest_observed_ms);
        let applied = apply_netmap(&mut self.floors, &self.pins, &map, clock)?;
        self.map = None;
        let revoked = self.verifier.apply_authenticated(map.clone(), clock)?;
        self.peers = applied
            .verified_entries
            .into_iter()
            .filter_map(|entry| {
                let peer = entry.identity;
                (matches!(peer.role.as_str(), "home" | "client" | "browser")
                    && peer.node_id != "matrix.local-loopback")
                    .then(|| (peer.node_id.clone(), peer.generation))
            })
            .collect();
        self.map = Some(map);
        Ok(revoked)
    }

    pub(super) fn authorize<'a>(
        &mut self,
        scope: &'a str,
        origin: &AdmissionOrigin<'a>,
        now: i64,
    ) -> Result<Authority<'a>> {
        ensure!(!scope.trim().is_empty(), "missing owner scope");
        let previous = self.floors.highest_observed_ms;
        let fresh = self.map.as_ref().is_some_and(|map| {
            evaluate_cache_freshness(&mut self.floors, map, now).remote_auth_allowed
        });
        self.floors.highest_observed_ms = previous.max(now);
        if now > previous
            && let Err(error) = (self.persist)(&self.floors)
        {
            self.map = None;
            tracing::error!(%error, "failed to persist turn clock floor");
        }
        let (device, generation) = match *origin {
            AdmissionOrigin::LocalLoopback => ("matrix.local-loopback", 1),
            AdmissionOrigin::RemotePeer {
                peer_node_id,
                presentation_generation,
            } => {
                ensure!(fresh && self.map.is_some(), AdmissionError::RemoteAuthStale);
                ensure!(
                    presentation_generation > 0
                        && self.peers.get(peer_node_id) == Some(&presentation_generation),
                    AdmissionError::PeerRevoked
                );
                (peer_node_id, i64::try_from(presentation_generation)?)
            }
        };
        Ok(Authority {
            owner_scope: scope,
            device,
            generation,
        })
    }
}
