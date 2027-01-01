//! Deployment preflight for the host activator. The activator derives the
//! manifest from the exact candidate, checks release trust and the reader /
//! writer floor, then commits only after a successful trial. Restore the trusted
//! accepted releases before admitting work after a restart or at adoption.

mod receipt;
mod store;
pub use store::{DeployApprovalStore, FileDeployApprovalStore};
#[cfg(any(test, feature = "test-support"))]
pub mod fixtures;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

use crate::netmap::{Action, PackKind, PackOrigin, PermissionLevel, classify_action};
pub use receipt::{CardeaApprovalProof, Consumption, ConsumptionConfirmation, ReceiptProfile};

/// Keep unknown names intact. Only netmap decides which are unprivileged.
pub type PackCapability = String;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub enum PackManifest {
    Pack {
        #[serde(with = "store::Origin")]
        origin: PackOrigin,
        #[serde(with = "store::Kind")]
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
    /// Digest observed at review, or None only for a new target.
    pub expected_current_digest: Option<String>,
    pub release_id: String,
    pub approval_proof: Option<CardeaApprovalProof>,
}

impl DeployAuthorizationRequest {
    fn validate(&self) -> Result<[u8; 32], DeployApprovalError> {
        if self.release_id.trim().is_empty() || self.release_id.contains(char::is_control) {
            return Err(DeployApprovalError::InvalidRequest);
        }
        if let Some(current) = &self.expected_current_digest {
            parse_digest(current)?;
        }
        validate_release(
            &self.target_host_id,
            &self.component_id,
            &self.artifact_digest,
            &self.pack_manifest,
        )
    }
}

fn validate_release(
    host: &str,
    component: &str,
    digest: &str,
    manifest: &PackManifest,
) -> Result<[u8; 32], DeployApprovalError> {
    let invalid_id = |id: &str| {
        id.is_empty() || id.contains(char::is_whitespace) || id.contains(char::is_control)
    };
    if invalid_id(host)
        || invalid_id(component)
        || matches!(manifest, PackManifest::Pack { capabilities, .. }
            if capabilities.iter().any(|name| invalid_id(name)))
    {
        return Err(DeployApprovalError::InvalidRequest);
    }
    parse_digest(digest)
}

fn parse_digest(hex: &str) -> Result<[u8; 32], DeployApprovalError> {
    if hex.len() != 64 {
        return Err(DeployApprovalError::InvalidRequest);
    }
    let nibble = |byte: u8| match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        _ => Err(DeployApprovalError::InvalidRequest),
    };
    let mut digest = [0; 32];
    for (byte, pair) in digest.iter_mut().zip(hex.as_bytes().as_chunks::<2>().0) {
        *byte = nibble(pair[0])? << 4 | nibble(pair[1])?;
    }
    Ok(digest)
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

/// Last successful trial for a single host/component, from the activator's
/// trusted store. Never seed this from deployment requests.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcceptedReleaseRecord {
    pub target_host_id: String,
    pub component_id: String,
    pub artifact_digest: String,
    pub manifest: PackManifest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsumeStep {
    Consume,
    Reconcile,
}

pub struct DeployApprovalGate {
    profile: ReceiptProfile,
    consumed: BTreeSet<String>,
    accepted: BTreeMap<(String, String), AcceptedReleaseRecord>,
}

impl DeployApprovalGate {
    /// Only for initial provisioning without any previously installed releases.
    pub fn new(profile: ReceiptProfile) -> Result<Self, DeployApprovalError> {
        Self::with_accepted(profile, [])
    }

    /// Restore the complete trusted snapshot. Reject the entire snapshot on a
    /// malformed or duplicate target. A failed store read must abort startup.
    pub fn with_accepted(
        profile: ReceiptProfile,
        records: impl IntoIterator<Item = AcceptedReleaseRecord>,
    ) -> Result<Self, DeployApprovalError> {
        Self::with_state(profile, records, [])
    }

    pub fn with_state(
        profile: ReceiptProfile,
        records: impl IntoIterator<Item = AcceptedReleaseRecord>,
        consumed_receipt_ids: impl IntoIterator<Item = String>,
    ) -> Result<Self, DeployApprovalError> {
        profile.validate()?;
        let mut consumed = BTreeSet::new();
        for id in consumed_receipt_ids {
            if !receipt::encoded_id(&id, 16) || !consumed.insert(id) {
                return Err(DeployApprovalError::InvalidRequest);
            }
        }
        let mut accepted = BTreeMap::new();
        for record in records {
            validate_release(
                &record.target_host_id,
                &record.component_id,
                &record.artifact_digest,
                &record.manifest,
            )?;
            let key = (record.target_host_id.clone(), record.component_id.clone());
            if accepted.insert(key, record).is_some() {
                return Err(DeployApprovalError::InvalidRequest);
            }
        }
        Ok(Self {
            profile,
            consumed,
            accepted,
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
        self.authorize_inner(
            request,
            || now_ms,
            None,
            |_, _| Ok(()),
            |c, _| persist_consumed(c),
        )
    }

    /// The gate and journal must come from the same locked snapshot.
    pub fn authorize_durable<'a>(
        &'a mut self,
        request: &'a DeployAuthorizationRequest,
        now: impl Fn() -> i64,
        store: &mut FileDeployApprovalStore,
        preflight: impl FnOnce(
            DeployAuthorizationOutcome,
            Option<ConsumeStep>,
        ) -> Result<(), DeployApprovalError>,
        consume: impl FnOnce(
            &Consumption,
            ConsumeStep,
        ) -> cardea_authorization::Result<ConsumptionConfirmation>,
    ) -> Result<PendingDeployment<'a>, DeployApprovalError> {
        self.authorize_inner(request, now, Some(store), preflight, consume)
    }

    fn authorize_inner<'a>(
        &'a mut self,
        request: &'a DeployAuthorizationRequest,
        now: impl Fn() -> i64,
        mut journal: Option<&mut FileDeployApprovalStore>,
        preflight: impl FnOnce(
            DeployAuthorizationOutcome,
            Option<ConsumeStep>,
        ) -> Result<(), DeployApprovalError>,
        consume: impl FnOnce(
            &Consumption,
            ConsumeStep,
        ) -> cardea_authorization::Result<ConsumptionConfirmation>,
    ) -> Result<PendingDeployment<'a>, DeployApprovalError> {
        let now_ms = now();
        use DeployApprovalError as Error;
        use DeployAuthorizationOutcome as Outcome;

        if now_ms < 0 {
            return Err(Error::InvalidRequest);
        }
        let digest = request.validate()?;
        let key = (request.target_host_id.clone(), request.component_id.clone());
        let manifest = &request.pack_manifest;
        let last = self.accepted.get(&key);
        let approval = request
            .approval_proof
            .as_ref()
            .map(|proof| self.profile.verify(request, proof, now_ms))
            .transpose()?;
        // A replay stays a replay even if its first use advanced the target.
        let mut step = ConsumeStep::Consume;
        if let Some(c) = &approval
            && self.consumed.contains(&c.receipt_id)
        {
            if !journal.as_ref().is_some_and(|store| store.resumable(c)) {
                return Err(Error::ReceiptReplayed);
            }
            step = ConsumeStep::Reconcile;
        }
        // Hold the exclusive gate borrow through trial and durable commit.
        if request.expected_current_digest.as_ref() != last.map(|a| &a.artifact_digest) {
            return Err(Error::TargetMismatch);
        }
        let level = manifest.level(&digest);
        let outcome = if approval.is_some() {
            Outcome::CardeaApproved
        } else if let Some(last) = last.filter(|a| a.artifact_digest == request.artifact_digest) {
            if !manifest.within(&last.manifest) {
                return Err(Error::MissingApproval);
            }
            Outcome::RollbackToLastAccepted
        } else if level == PermissionLevel::Normal {
            Outcome::Normal
        } else {
            return Err(Error::MissingApproval);
        };
        preflight(outcome, approval.as_ref().map(|_| step))?;
        if let Some(consumption) = approval {
            // A remote preflight can outlive the signed approval.
            if step == ConsumeStep::Consume
                && self.profile.public_key.alg() == cardea_core::kernel_v4::machine::SUITE
                && now() / 1000 >= consumption.expires_at
            {
                return Err(Error::ReceiptExpired);
            }
            // Fence before consume I/O. Neither an ambiguous write nor a failed trial
            // can turn a consumed approval back into fresh authority.
            self.consumed.insert(consumption.receipt_id.clone());
            if let Some(store) = journal.as_mut()
                && step == ConsumeStep::Consume
            {
                store
                    .fence(&consumption, now_ms)
                    .map_err(store::persistence_failure)?;
            }
            let confirmation = consume(&consumption, step).map_err(|error| match error {
                cardea_authorization::Error::Conflict => Error::ReceiptReplayed,
                cardea_authorization::Error::Expired => Error::ReceiptExpired,
                _ => Error::PersistenceFailed,
            })?;
            consumption.check(confirmation, now_ms)?;
            if let Some(store) = journal {
                store.claim_start(&consumption, now)?;
            }
        }
        Ok(PendingDeployment {
            gate: self,
            key,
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
    request: &'a DeployAuthorizationRequest,
    outcome: DeployAuthorizationOutcome,
}

impl PendingDeployment<'_> {
    pub fn outcome(&self) -> DeployAuthorizationOutcome {
        self.outcome
    }

    /// Atomically replace the host/component record in the trusted store.
    /// The adapter must return success only after durable acceptance. If the
    /// write outcome is uncertain, reload the store before the next trial.
    pub fn commit<E>(
        self,
        persist_accepted: impl FnOnce(&AcceptedReleaseRecord) -> Result<(), E>,
    ) -> Result<DeployAuthorizationOutcome, DeployApprovalError> {
        let record = AcceptedReleaseRecord {
            target_host_id: self.request.target_host_id.clone(),
            component_id: self.request.component_id.clone(),
            artifact_digest: self.request.artifact_digest.clone(),
            manifest: self.request.pack_manifest.clone(),
        };
        if persist_accepted(&record).is_err() {
            return Err(DeployApprovalError::PersistenceFailed);
        }
        self.gate.accepted.insert(self.key, record);
        Ok(self.outcome)
    }
}
