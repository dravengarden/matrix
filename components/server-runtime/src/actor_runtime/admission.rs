//! The transport supplies the verified peer identity, never a Pack field.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use anyhow::{Result, ensure};
use matrix_server_auth::netmap::{Netmap, NetmapFloorState, OwnerKeyPins};
use parking_lot::RwLock;

use super::ActorRuntimeHost;
use crate::actor_ledger::{Authority, Ledger, RecoveryEvidence, WriteClass};
use crate::home_admission::{AdmissionError, AdmissionOrigin, NetmapApplyError, NetmapVerifier};

/// The device floors, which every write checks again at its commit. They hold
/// even before the first map after a restore, and while either durable store
/// is unavailable. Never wait for anything with this lock held.
#[derive(Clone)]
pub(super) struct RevokedDevices(Arc<RwLock<BTreeMap<String, u64>>>);

impl RevokedDevices {
    pub(super) fn check(&self, auth: Authority<'_>) -> Result<()> {
        ensure!(
            self.0
                .read()
                .get(auth.device)
                .is_none_or(|&floor| auth.generation > i64::try_from(floor).unwrap_or(i64::MAX)),
            AdmissionError::PeerRevoked
        );
        Ok(())
    }
}

pub struct TurnAdmission {
    verifier: NetmapVerifier,
    revoked: RevokedDevices,
    projection_pending: bool,
    pending_disconnects: BTreeSet<String>,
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
        Ok(Self {
            revoked: RevokedDevices(Arc::new(RwLock::new(floors.revoked_generations.clone()))),
            verifier: NetmapVerifier::new(OwnerKeyPins::new(rp_id, origin, keys)?, floors, persist),
            projection_pending: false,
            pending_disconnects: BTreeSet::new(),
        })
    }

    fn apply(
        &mut self,
        ledger: &Ledger,
        map: Netmap,
        now: i64,
    ) -> Result<Vec<String>, NetmapApplyError> {
        let applied = self.verifier.apply_authenticated_typed(map, now);
        if let Err(NetmapApplyError::Conflict(_)) = applied {
            return applied;
        }
        // Even on a failed external write the verifier advanced its floors.
        // A local read at the same instant cannot advance the clock again.
        self.projection_pending = true;
        let (floors, _) = self
            .verifier
            .authenticated_status(AdmissionOrigin::LocalLoopback, now)
            .map_err(|error| NetmapApplyError::Persistence(error.into()))?;
        let floors = floors.revoked_generations.clone();
        self.revoked.0.write().clone_from(&floors);
        self.pending_disconnects.extend(applied?);
        let revoked: Vec<_> = floors
            .into_iter()
            .filter(|(id, generation)| !id.is_empty() && *generation > 0)
            .map(|(id, generation)| (id, i64::try_from(generation).unwrap_or(i64::MAX)))
            .collect();
        if !revoked.is_empty() {
            ledger
                .write(WriteClass::Control, move |home| {
                    let revoked: Vec<_> = revoked.iter().map(|(id, n)| (id.as_str(), *n)).collect();
                    home.replay_journal(RecoveryEvidence {
                        deleted: &[],
                        revoked: &revoked,
                    })
                })
                .map_err(NetmapApplyError::Persistence)?;
        }
        self.projection_pending = false;
        Ok(std::mem::take(&mut self.pending_disconnects)
            .into_iter()
            .collect())
    }

    pub(super) fn revoked(&self) -> RevokedDevices {
        self.revoked.clone()
    }

    fn status(
        &mut self,
        origin: AdmissionOrigin<'_>,
        now: i64,
    ) -> Result<(&NetmapFloorState, bool), AdmissionError> {
        let remote = matches!(origin, AdmissionOrigin::RemotePeer { .. });
        let (floors, fresh) = self.verifier.authenticated_status(origin, now)?;
        if remote && self.projection_pending {
            return Err(AdmissionError::RemoteAuthStale);
        }
        Ok((floors, fresh && !self.projection_pending))
    }

    pub(super) fn authorize<'a>(
        &mut self,
        scope: &'a str,
        origin: &AdmissionOrigin<'a>,
        now: i64,
    ) -> Result<Authority<'a>, AdmissionError> {
        if scope.trim().is_empty() {
            return Err(AdmissionError::InvalidRequest);
        }
        let (device, generation) = match *origin {
            AdmissionOrigin::LocalLoopback => {
                self.status(AdmissionOrigin::LocalLoopback, now)?;
                ("matrix.local-loopback", 1)
            }
            AdmissionOrigin::RemotePeer {
                peer_node_id,
                presentation_generation,
            } => {
                self.status(
                    AdmissionOrigin::RemotePeer {
                        peer_node_id,
                        presentation_generation,
                    },
                    now,
                )?;
                (
                    peer_node_id,
                    i64::try_from(presentation_generation)
                        .map_err(|error| AdmissionError::Ledger(error.into()))?,
                )
            }
        };
        Ok(Authority {
            owner_scope: scope,
            device,
            generation,
        })
    }
}

impl<B, E> ActorRuntimeHost<B, E> {
    pub(crate) fn authenticated_status(
        &self,
        origin: AdmissionOrigin<'_>,
        now: &(dyn Fn() -> i64 + Sync),
    ) -> Result<(NetmapFloorState, bool), AdmissionError> {
        let mut admission = self.admission.lock();
        let (floors, fresh) = admission.status(origin, now())?;
        Ok((floors.clone(), fresh))
    }

    pub(crate) fn apply_netmap_revocations(
        &self,
        map: Netmap,
        now: &(dyn Fn() -> i64 + Sync),
    ) -> Result<Vec<String>, NetmapApplyError> {
        let mut admission = self.admission.lock();
        admission.apply(&self.ledger, map, now())
    }
}
