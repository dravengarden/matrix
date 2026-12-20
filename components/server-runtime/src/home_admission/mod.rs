//! HomeAdmission v1. One local writer serializes admissions, including retries.
//! The host supplies authenticated origins and current recovery evidence.

mod netmap;
#[cfg(test)]
mod tests;

use std::{fmt, path::Path};

use crate::actor_ledger::{
    Authority, EffectClass, EffectIntent, HomeWriter, RecoveryEvidence, Startup, Transition,
    TransitionPriority,
};
pub(crate) use netmap::NetmapApplyError;
pub use netmap::NetmapVerifier;
use serde::Serialize;
use sha2::{Digest, Sha256};

const MAX_FUTURE_SKEW_MS: i64 = 5 * 60 * 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeRole {
    SessionHome,
    RuntimeOnly,
    Client,
}

pub struct HomeAdmissionConfig {
    pub home_id: String,
    pub role: NodeRole,
    pub daily_budget_cap_minor: i64,
    pub wal_cap_frames: u64,
}

/// Trusted ingress metadata. Only direct local requests qualify for loopback.
/// Bind remote presentations to the verified key before calling admission.
#[derive(Debug)]
pub enum AdmissionOrigin<'a> {
    LocalLoopback,
    RemotePeer {
        peer_node_id: &'a str,
        presentation_generation: u64,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum TargetHomeDecision {
    Local,
    Remote { node_id: String },
}

/// Preserve all fields on retry, including the original envelope timestamp.
#[derive(Clone, Debug, Serialize)]
pub struct SessionCreateRequest<'a> {
    pub create_request_id: &'a str,
    pub actor_id: &'a str,
    pub workspace: &'a str,
    /// Accounting label only. K1 selects its UTC budget bucket from the writer clock.
    pub day_key: &'a str,
    pub budget_minor: i64,
    pub created_at_ms: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct SessionAdmissionReceipt {
    pub home_id: String,
    pub actor_id: String,
    /// Also identifies the session start intent for settlement.
    pub op_id: String,
    pub receipt_id: i64,
    pub revision: i64,
    pub replayed: bool,
}

#[derive(Debug)]
pub enum AdmissionError {
    NotSessionHome,
    InvalidRequest,
    ClockSkewExceeded,
    RemoteAuthStale,
    PeerRevoked,
    PeerUnknown,
    PeerRoleDenied,
    IdempotencyConflict,
    DailyBudgetExceeded,
    HomeUnavailable { home_id: String },
    Encoding(serde_json::Error),
    Ledger(anyhow::Error),
}

impl fmt::Display for AdmissionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotSessionHome => f.write_str("node cannot host sessions"),
            Self::InvalidRequest => f.write_str("invalid session admission parameters"),
            Self::ClockSkewExceeded => f.write_str("session timestamp exceeds allowed future skew"),
            Self::RemoteAuthStale => f.write_str("remote authentication unavailable"),
            Self::PeerRevoked => f.write_str("inactive peer generation"),
            Self::PeerUnknown => f.write_str("unknown peer"),
            Self::PeerRoleDenied => f.write_str("peer cannot create sessions"),
            Self::IdempotencyConflict => f.write_str("session creation request conflicts"),
            Self::DailyBudgetExceeded => f.write_str("daily Home budget exhausted"),
            Self::HomeUnavailable { home_id } => write!(f, "Home unavailable: {home_id}"),
            Self::Encoding(error) => write!(f, "session request encoding: {error}"),
            Self::Ledger(error) => write!(f, "Home ledger: {error}"),
        }
    }
}

impl std::error::Error for AdmissionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Encoding(error) => Some(error),
            Self::Ledger(error) => Some(error.as_ref()),
            _ => None,
        }
    }
}

// K1 currently exposes these refusals through anyhow. Keep the translation
// at the writer boundary and propagate every unrecognized failure.
fn commit_error(error: anyhow::Error) -> AdmissionError {
    match error.to_string().as_str() {
        "operation conflict" => AdmissionError::IdempotencyConflict,
        "daily budget exhausted" => AdmissionError::DailyBudgetExceeded,
        "revoked device" => AdmissionError::PeerRevoked,
        "expired or future envelope" => AdmissionError::InvalidRequest,
        _ => AdmissionError::Ledger(error),
    }
}

pub struct HomeAdmissionService {
    home_id: String,
    writer: HomeWriter,
    netmap: NetmapVerifier,
}

impl HomeAdmissionService {
    /// Refuse non-Homes before opening or creating any writer state.
    pub fn open(
        config: HomeAdmissionConfig,
        directory: &Path,
        startup: Startup,
        evidence: RecoveryEvidence<'_>,
        netmap: NetmapVerifier,
    ) -> Result<Self, AdmissionError> {
        if config.role != NodeRole::SessionHome {
            return Err(AdmissionError::NotSessionHome);
        }
        if config.home_id.trim().is_empty()
            || config.daily_budget_cap_minor < 0
            || config.wal_cap_frames == 0
        {
            return Err(AdmissionError::InvalidRequest);
        }
        let writer = HomeWriter::open(
            directory,
            config.daily_budget_cap_minor,
            config.wal_cap_frames,
            startup,
            evidence,
        )
        .map_err(AdmissionError::Ledger)?;
        Ok(Self {
            home_id: config.home_id,
            writer,
            netmap,
        })
    }

    /// Share the same writer with the host for execution, settlement and journal replay.
    pub fn writer(&mut self) -> &mut HomeWriter {
        &mut self.writer
    }

    pub fn netmap(&mut self) -> &mut NetmapVerifier {
        &mut self.netmap
    }

    pub fn resolve_target_home(
        &mut self,
        requested_home_id: &str,
        now_ms: i64,
    ) -> Result<TargetHomeDecision, AdmissionError> {
        let fresh = self.netmap.observe(now_ms);
        if requested_home_id == self.home_id && fresh.local_session_allowed {
            return Ok(TargetHomeDecision::Local);
        }
        if fresh.remote_auth_allowed && self.netmap.reachable_home(requested_home_id) {
            return Ok(TargetHomeDecision::Remote {
                node_id: requested_home_id.to_owned(),
            });
        }
        Err(AdmissionError::HomeUnavailable {
            home_id: requested_home_id.to_owned(),
        })
    }

    /// Supply the Home's current UTC time in milliseconds for `now_ms`.
    pub fn admit_session(
        &mut self,
        request: &SessionCreateRequest<'_>,
        origin: AdmissionOrigin<'_>,
        now_ms: i64,
    ) -> Result<SessionAdmissionReceipt, AdmissionError> {
        let (device, generation) = self.netmap.authenticate(origin, now_ms)?;
        if [
            request.create_request_id,
            request.actor_id,
            request.workspace,
            request.day_key,
        ]
        .iter()
        .any(|value| value.trim().is_empty())
            || request.budget_minor < 0
        {
            return Err(AdmissionError::InvalidRequest);
        }
        if request.created_at_ms > now_ms.saturating_add(MAX_FUTURE_SKEW_MS) {
            return Err(AdmissionError::ClockSkewExceeded);
        }

        // Fixed-order JSON, with no maps or floating point. A route change
        // rechecks authority but preserves the original operation identity.
        let canonical = serde_json::to_vec(&("matrix.session-create.v1", &self.home_id, request))
            .map_err(AdmissionError::Encoding)?;
        let request_digest: [u8; 32] = Sha256::digest(&canonical).into();
        let state =
            serde_json::to_vec(&(request_digest, request)).map_err(AdmissionError::Encoding)?;
        let op_id = format!("session-create:{}", request.create_request_id);
        // The session start intent holds the reservation until K2 settlement.
        // The single owner's scope is Home-wide so changing actors cannot
        // create a second operation with the same request ID.
        let receipt = self
            .writer
            .commit(&Transition {
                priority: TransitionPriority::Foreground,
                authority: Authority {
                    owner_scope: &self.home_id,
                    device,
                    generation,
                },
                actor: request.actor_id,
                home_epoch: self.writer.epoch().map_err(AdmissionError::Ledger)?,
                expected_revision: 0,
                op_id: &op_id,
                request_digest,
                // Clamp only K1's age check. The digest and state retain the
                // original timestamp even as the Home clock advances on retry.
                created_at_ms: request.created_at_ms.min(now_ms),
                state: &state,
                messages: &[],
                wakes: &[],
                objects: &[],
                effects: &[EffectIntent {
                    effect_id: &op_id,
                    // A replayable K1 receipt does not prove a downstream
                    // launch can be repeated after an uncertain send.
                    class: EffectClass::Unverifiable,
                    payload: &canonical,
                    reservation: request.budget_minor,
                }],
            })
            .map_err(commit_error)?;
        Ok(SessionAdmissionReceipt {
            home_id: self.home_id.clone(),
            actor_id: request.actor_id.to_owned(),
            op_id,
            receipt_id: receipt.id,
            revision: receipt.revision,
            replayed: receipt.replay,
        })
    }
}
