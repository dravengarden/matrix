//! Deployment preflight for the host activator. The activator derives the
//! manifest from the exact candidate, checks release trust and the reader /
//! writer floor, then commits only after a successful trial. The gate cannot
//! infer an accepted release after restart, so recovery starts fail-closed.

mod receipt;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

use crate::netmap::{Action, PackKind, PackOrigin, PermissionLevel, classify_action};
pub use receipt::{CardeaApprovalProof, Consumption, ConsumptionConfirmation, ReceiptProfile};

/// Keep unknown names intact. Only netmap decides which are unprivileged.
pub type PackCapability = String;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackManifest {
    Pack {
        origin: PackOrigin,
        kind: PackKind,
        /// Complete post-deploy set, including retained capabilities.
        capabilities: BTreeSet<PackCapability>,
    },
    CoreBinary,
    HostConfig,
}

impl PackManifest {
    fn level(&self, digest: &[u8; 32]) -> PermissionLevel {
        match self {
            Self::Pack {
                origin,
                kind,
                capabilities,
            } => classify_action(Action::PackDeployment {
                origin: *origin,
                kind: *kind,
                artifact_digest: digest,
                held_capabilities: &capabilities.iter().map(String::as_str).collect::<Vec<_>>(),
            }),
            Self::CoreBinary => classify_action(Action::ForwardKernelChange),
            Self::HostConfig => classify_action(Action::ForwardHostChange),
        }
    }

    fn within(&self, accepted: &Self) -> bool {
        match (self, accepted) {
            (
                Self::Pack {
                    origin,
                    kind,
                    capabilities,
                },
                Self::Pack {
                    origin: old_origin,
                    kind: old_kind,
                    capabilities: old,
                },
            ) => origin == old_origin && kind == old_kind && capabilities.is_subset(old),
            _ => self == accepted,
        }
    }
}

pub struct DeployAuthorizationRequest {
    pub target_host_id: String,
    /// Stable Pack or component identity within the host.
    pub component_id: String,
    pub pack_manifest: PackManifest,
    pub artifact_digest: String,
    pub release_id: String,
    pub approval_proof: Option<CardeaApprovalProof>,
}

impl DeployAuthorizationRequest {
    fn validate(&self) -> Result<[u8; 32], DeployApprovalError> {
        let invalid_id = |id: &str| {
            id.is_empty() || id.contains(char::is_whitespace) || id.contains(char::is_control)
        };
        if invalid_id(&self.target_host_id)
            || invalid_id(&self.component_id)
            || self.release_id.trim().is_empty()
            || self.release_id.contains(char::is_control)
            || matches!(&self.pack_manifest, PackManifest::Pack { capabilities, .. }
                if capabilities.iter().any(|name| invalid_id(name)))
            || self.artifact_digest.len() != 64
        {
            return Err(DeployApprovalError::InvalidRequest);
        }
        let nibble = |byte: u8| match byte {
            b'0'..=b'9' => Ok(byte - b'0'),
            b'a'..=b'f' => Ok(byte - b'a' + 10),
            _ => Err(DeployApprovalError::InvalidRequest),
        };
        let mut digest = [0; 32];
        for (byte, pair) in digest
            .iter_mut()
            .zip(self.artifact_digest.as_bytes().as_chunks::<2>().0)
        {
            *byte = nibble(pair[0])? << 4 | nibble(pair[1])?;
        }
        Ok(digest)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeployAuthorizationOutcome {
    Normal,
    RollbackToLastAccepted,
    CardeaApproved,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeployApprovalError {
    InvalidRequest,
    MissingApproval,
    ReceiptVerificationFailed,
    TargetMismatch,
    ReceiptExpired,
    ReceiptNotYetValid,
    ReceiptReplayed,
    PersistenceFailed,
}

impl std::fmt::Display for DeployApprovalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for DeployApprovalError {}

struct Accepted {
    digest: [u8; 32],
    manifest: PackManifest,
}

pub struct DeployApprovalGate {
    profile: ReceiptProfile,
    consumed: BTreeSet<String>,
    accepted: BTreeMap<(String, String), Accepted>,
}

impl DeployApprovalGate {
    pub fn new(profile: ReceiptProfile) -> Result<Self, DeployApprovalError> {
        profile.validate()?;
        Ok(Self {
            profile,
            consumed: BTreeSet::new(),
            accepted: BTreeMap::new(),
        })
    }

    /// A supplied proof always takes the approval path, even when replayed
    /// against a digest that has since become eligible for rollback.
    ///
    /// The trusted persist_consumed adapter must match the pending review,
    /// durably reserve a unique jti across restarts, consume online, persist
    /// confirmation and claim exactly one start (req-kymd04). Return Conflict
    /// for duplicates and fail closed on any uncertain result.
    pub fn authorize<'a>(
        &'a mut self,
        request: &'a DeployAuthorizationRequest,
        now_ms: i64,
        persist_consumed: impl FnOnce(
            &Consumption,
        ) -> cardea_authorization::Result<ConsumptionConfirmation>,
    ) -> Result<PendingDeployment<'a>, DeployApprovalError> {
        use DeployApprovalError as Error;
        use DeployAuthorizationOutcome as Outcome;

        let digest = request.validate()?;
        let key = (request.target_host_id.clone(), request.component_id.clone());
        let manifest = &request.pack_manifest;
        let level = manifest.level(&digest);
        let outcome = if let Some(proof) = &request.approval_proof {
            let consumption = self.profile.verify(request, proof, now_ms)?;
            // Fence before I/O. Neither an ambiguous write nor a failed trial
            // can turn a consumed approval back into fresh authority.
            if !self.consumed.insert(consumption.receipt_id.clone()) {
                return Err(Error::ReceiptReplayed);
            }
            let confirmation = persist_consumed(&consumption).map_err(|error| match error {
                cardea_authorization::Error::Conflict => Error::ReceiptReplayed,
                cardea_authorization::Error::Expired => Error::ReceiptExpired,
                _ => Error::PersistenceFailed,
            })?;
            consumption.check(confirmation, now_ms)?;
            Outcome::CardeaApproved
        } else if let Some(last) = self.accepted.get(&key).filter(|last| last.digest == digest) {
            if !manifest.within(&last.manifest) {
                return Err(Error::MissingApproval);
            }
            Outcome::RollbackToLastAccepted
        } else if level == PermissionLevel::Normal {
            Outcome::Normal
        } else {
            return Err(Error::MissingApproval);
        };
        Ok(PendingDeployment {
            gate: self,
            key,
            digest,
            request,
            outcome,
        })
    }
}

/// Exclusively borrows the gate through the trial. Drop on failure to leave
/// the prior release eligible for recovery.
#[must_use]
pub struct PendingDeployment<'a> {
    gate: &'a mut DeployApprovalGate,
    key: (String, String),
    digest: [u8; 32],
    request: &'a DeployAuthorizationRequest,
    outcome: DeployAuthorizationOutcome,
}

impl PendingDeployment<'_> {
    pub fn outcome(&self) -> DeployAuthorizationOutcome {
        self.outcome
    }

    pub fn commit(self) -> DeployAuthorizationOutcome {
        self.gate.accepted.insert(
            self.key,
            Accepted {
                digest: self.digest,
                manifest: self.request.pack_manifest.clone(),
            },
        );
        self.outcome
    }
}
