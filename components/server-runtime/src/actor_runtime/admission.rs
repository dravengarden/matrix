//! The transport supplies the verified peer identity, never a Pack field.
use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, ensure};
use matrix_server_auth::netmap::{Netmap, NetmapFloorState, OwnerKeyPins};

use super::ActorRuntimeHost;
use crate::actor_ledger::{Authority, HomeWriter, RecoveryEvidence};
use crate::home_admission::{AdmissionError, AdmissionOrigin, NetmapApplyError, NetmapVerifier};

pub struct TurnAdmission {
    verifier: NetmapVerifier,
    // K2 checks device floors even before the first map after restore and
    // while either durable store is unavailable.
    revoked: BTreeMap<String, u64>,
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
            revoked: floors.revoked_generations.clone(),
            verifier: NetmapVerifier::new(OwnerKeyPins::new(rp_id, origin, keys)?, floors, persist),
            projection_pending: false,
            pending_disconnects: BTreeSet::new(),
        })
    }

    fn apply(
        &mut self,
        writer: &mut HomeWriter,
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
        self.revoked.clone_from(&floors.revoked_generations);
        self.pending_disconnects.extend(applied?);
        let revoked: Vec<_> = self
            .revoked
            .iter()
            .filter(|(id, generation)| !id.is_empty() && **generation > 0)
            .map(|(id, generation)| (id.as_str(), i64::try_from(*generation).unwrap_or(i64::MAX)))
            .collect();
        if !revoked.is_empty() {
            writer
                .replay_journal(RecoveryEvidence {
                    deleted: &[],
                    revoked: &revoked,
                })
                .map_err(NetmapApplyError::Persistence)?;
        }
        self.projection_pending = false;
        Ok(std::mem::take(&mut self.pending_disconnects)
            .into_iter()
            .collect())
    }

    pub(super) fn check_device(&self, auth: Authority<'_>) -> Result<()> {
        ensure!(
            self.revoked
                .get(auth.device)
                .is_none_or(|&floor| auth.generation > i64::try_from(floor).unwrap_or(i64::MAX)),
            AdmissionError::PeerRevoked
        );
        Ok(())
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
        let mut home = self.home.lock();
        let (floors, fresh) = home.admission.status(origin, now())?;
        Ok((floors.clone(), fresh))
    }

    pub(crate) fn apply_netmap_revocations(
        &self,
        map: Netmap,
        now: &(dyn Fn() -> i64 + Sync),
    ) -> Result<Vec<String>, NetmapApplyError> {
        let mut home = self.home.lock();
        let super::Home {
            writer, admission, ..
        } = &mut *home;
        admission.apply(writer, map, now())
    }
}
