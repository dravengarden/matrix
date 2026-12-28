//! Protocol 81 uninstall receipts from machine_protocol/plugin_step.rs.
use super::InstallationRevision;
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UninstallStep {
    pub schema: u16,
    pub operation_id: String,
    pub service_id: String,
    pub machine_id: String,
    /// Digest of the complete Service intent, including actor and impact.
    pub plan_digest: String,
    pub plugin_id: String,
    pub plugin_version: String,
    pub generation_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installation_revision: Option<InstallationRevision>,
    pub contract_fingerprint: String,
    pub expires_at_ms: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepRejection {
    Expired,
    TargetChanged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepUncertainty {
    Interrupted,
    EffectFailure,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum StepOutcome {
    Applied {},
    Rejected { reason: StepRejection },
    Unknown { reason: StepUncertainty },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepReceipt {
    pub step: UninstallStep,
    pub request_digest: String,
    pub outcome: StepOutcome,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepUnavailable {
    ReaderOnly,
    WrongOwner,
    InvalidRequest,
    IdentityConflict,
    SlotFenced,
    Capacity,
    Storage,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum StepLookup {
    NotFound {},
    Found { receipt: Box<StepReceipt> },
    Unavailable { reason: StepUnavailable },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepObservation {
    pub admission_enabled: bool,
    pub result: StepLookup,
}
