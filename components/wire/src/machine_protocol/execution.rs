//! Enrolled Machine execution control. Local keeper capabilities stay on the
//! target; a Controller routes only session-bound commands and exact identities.

use crate::execution_environment::{BindingV1, PreparationV1, RuntimeLocation};
use crate::execution_protocol::{Command, Response as KeeperResponse};
use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub service_id: String,
    pub machine_id: String,
    pub action: Action,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    WorktreeCleanup {
        operation: CleanupOperation,
    },
    Inventory,
    Recover {
        session_id: String,
        intent: Box<crate::execution_environment::RecoveryV1>,
    },
    PrepareRuntime {
        session_id: String,
    },
    Prepare {
        session_id: String,
        workspace_id: String,
        runtime: RuntimeLocation,
        /// A fork starts its worktree from this session's worktree state.
        /// Machines before `NATIVE_FORK_PROTOCOL_VERSION` refuse the field.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base_session_id: Option<String>,
        /// When `Some(false)`, branch from `base_session_id`'s committed HEAD
        /// without copying staged/unstaged/untracked files (`FORK_WORKSPACE_MODE_PROTOCOL_VERSION`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        include_uncommitted: Option<bool>,
    },
    /// Select the project environment of the session's next keeper. Sent before
    /// `Prepare` or `Recover`; a running keeper keeps its own (Machine 80+).
    SelectEnvironment {
        session_id: String,
        workspace_id: String,
        selection: Box<crate::project_environment::Selection>,
    },
    Call {
        session_id: String,
        binding: Box<BindingV1>,
        command: Command,
    },
    Close {
        session_id: String,
        binding: Box<BindingV1>,
    },
    AbandonPreparation {
        session_id: String,
        preparation: Box<PreparationV1>,
    },
    /// Install the private call ingress for one parent on its execution
    /// Machine. Re-sending the same grant is idempotent; a different grant
    /// for the same parent replaces and revokes the previous one.
    InstallCallGateway {
        grant: crate::managed_calls::protocol::Grant,
    },
    RevokeCallGateway {
        grant: crate::managed_calls::protocol::Grant,
    },
    /// Capture one immutable round snapshot into the child's owned workspace.
    PrepareManagedRound {
        round: Box<crate::managed_calls::protocol::ChildRound>,
    },
    /// Check the prospective worktree input without preparing a child (Machine 64+).
    PreflightManagedRound {
        preflight: Box<ManagedRoundPreflight>,
    },
    InspectRiskProfile {
        cwd: String,
        root: Option<String>,
        base: Option<String>,
    },
    DeliverManagedArtifact {
        delivery: Box<crate::managed_calls::media::Delivery>,
    },
    /// Remove a terminal managed child's owned snapshot directory.
    CloseManagedChild {
        child_session_id: String,
    },
    /// Start the read-only environment of a managed child whose Agent runtime
    /// is on `runtime`'s Machine. Its workspace is the child's existing round
    /// snapshot; repeating the request observes the same environment.
    PrepareManagedEnvironment {
        child_session_id: String,
        runtime: RuntimeLocation,
    },
    /// Materialize an approved Automation context bundle on the target Machine,
    /// initialize `CoW` state staging, optionally execute bounded preflight, and
    /// persist the Machine-owned `automation-run.json` launch marker (Machine 60+).
    PrepareAutomationRun {
        spec: Box<AutomationRunPrepareV1>,
    },
    /// Fence and confirm worker quiescence for a stopping Automation run (Machine 60+).
    StopAutomationRun {
        automation_id: String,
        run_id: String,
        session_id: Option<String>,
    },
    /// Commit or discard a quiesced Automation run's `CoW` state checkpoint (Machine 60+).
    CommitAutomationCheckpoint {
        automation_id: String,
        run_id: String,
        base_state_version: i64,
        commit_state: bool,
    },
    /// Reconcile durable checkpoint authorship and worker liveness for crash recovery (Machine 60+).
    ReconcileAutomationRun {
        automation_id: String,
        run_id: String,
        session_id: Option<String>,
    },
    /// Capture an Automation context bundle beneath a validated enrolled workspace
    /// or worktree root on the execution Machine (Machine 60+).
    CaptureAutomationBundle {
        base_cwd: String,
        relative_dir: String,
    },
}

/// The worktree input of a prospective managed round, before admission has
/// assigned any call or child identity. An explicit root replaces the cwd.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedRoundPreflight {
    pub cwd: String,
    pub root: Option<String>,
    pub base: Option<String>,
    pub files: Vec<String>,
    pub review: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutomationRunPrepareV1 {
    pub binding: crate::execution_environment::AutomationRunV1,
    pub context_tree_digest: String,
    pub context_files: std::collections::BTreeMap<String, String>,
    pub base_state_version: i64,
    pub preflight_enabled: bool,
    pub preflight_runtime: Option<String>,
    pub preflight_script: Option<String>,
    pub preflight_args: Vec<String>,
    pub preflight_timeout_ms: u64,
    pub preflight_quiet_exit_code: i32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AutomationPreflightOutcomeV1 {
    Skipped,
    Quiet {
        summary: Option<String>,
    },
    Proceed {
        summary: Option<String>,
        context_payload: Option<serde_json::Value>,
    },
    Failed {
        code: String,
        detail: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutomationPreparedV1 {
    pub cwd: String,
    pub staged_context_dir: String,
    pub workspace_incarnation_id: String,
    pub target_executor_digest: String,
    pub base_state_version: i64,
    pub preflight: AutomationPreflightOutcomeV1,
}

pub const WORKTREE_CLEANUP_PROTOCOL: u16 = 76;
pub const CLEANUP_PAGE: usize = 128;

/// No caller-supplied paths. The Machine re-observes the exact checkout
/// reported by Inspect before accepting a permanent deletion.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CleanupOperation {
    Inspect { session_id: Option<String> },
    Terminal { session_id: String },
    Reclaim { candidate: WorktreeCandidate },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorktreeCandidate {
    pub session_id: String,
    pub runtime: String,
    pub incarnation: String,
    pub root_identity: String,
    pub journaled: bool,
}

impl Action {
    /// Managed-call actions require a Machine that understands them.
    #[must_use]
    pub fn managed_call(&self) -> bool {
        matches!(
            self,
            Self::InstallCallGateway { .. }
                | Self::RevokeCallGateway { .. }
                | Self::PrepareManagedRound { .. }
                | Self::PreflightManagedRound { .. }
                | Self::InspectRiskProfile { .. }
                | Self::DeliverManagedArtifact { .. }
                | Self::CloseManagedChild { .. }
                | Self::PrepareManagedEnvironment { .. }
        )
    }

    /// Automation execution actions require Machine 60+.
    #[must_use]
    pub fn automation_execution(&self) -> bool {
        matches!(
            self,
            Self::PrepareAutomationRun { .. }
                | Self::StopAutomationRun { .. }
                | Self::CommitAutomationCheckpoint { .. }
                | Self::ReconcileAutomationRun { .. }
                | Self::CaptureAutomationBundle { .. }
        )
    }
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self.action {
            Action::WorktreeCleanup { .. } => "WorktreeCleanup",
            Action::Inventory => "ExecutionInventory",
            Action::Recover { .. } => "ExecutionRecovery",
            Action::PrepareRuntime { .. } => "ExecutionRuntimePrepare",
            Action::Prepare { .. } => "ExecutionPrepare",
            Action::SelectEnvironment { .. } => "ExecutionEnvironmentSelect",
            Action::Call { .. } => "ExecutionCall",
            Action::Close { .. } => "ExecutionClose",
            Action::AbandonPreparation { .. } => "ExecutionAbandonPreparation",
            Action::InstallCallGateway { .. } => "ManagedCallGatewayInstall",
            Action::RevokeCallGateway { .. } => "ManagedCallGatewayRevoke",
            Action::PrepareManagedRound { .. } => "ManagedRoundPrepare",
            Action::PreflightManagedRound { .. } => "ManagedRoundPreflight",
            Action::InspectRiskProfile { .. } => "InspectRiskProfile",
            Action::DeliverManagedArtifact { .. } => "ManagedArtifactDeliver",
            Action::CloseManagedChild { .. } => "ManagedChildClose",
            Action::PrepareManagedEnvironment { .. } => "ManagedEnvironmentPrepare",
            Action::PrepareAutomationRun { .. } => "AutomationRunPrepare",
            Action::StopAutomationRun { .. } => "AutomationRunStop",
            Action::CommitAutomationCheckpoint { .. } => "AutomationCheckpointCommit",
            Action::ReconcileAutomationRun { .. } => "AutomationRunReconcile",
            Action::CaptureAutomationBundle { .. } => "AutomationBundleCapture",
        })
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Response {
    Worktrees {
        candidates: Vec<WorktreeCandidate>,
    },
    Terminal {
        deleted: bool,
    },
    CleanupAccepted,
    Inventory {
        executor: Option<ExecutorInventory>,
    },
    Prepared {
        binding: BindingV1,
    },
    RuntimePrepared {
        runtime: RuntimeLocation,
    },
    EnvironmentSelected,
    /// The selection was not stored; preparation must not continue.
    EnvironmentRefused {
        refused: crate::project_environment::Refused,
    },
    Closed,
    Call {
        response: KeeperResponse,
    },
    CallGateway,
    ManagedRound {
        prepared: crate::managed_calls::protocol::ChildPrepared,
    },
    ManagedArtifact {
        path: String,
    },
    /// A typed, content-free refusal for managed round preparation.
    ManagedRoundRefused {
        code: String,
    },
    /// Only a confirmed input refusal; failure to run the check is not a refusal.
    ManagedRoundPreflight {
        refused: Option<String>,
    },
    InspectRiskProfile {
        status: ProfileStatus,
        base: Option<Profile>,
        head: Option<Profile>,
        changed_paths: Vec<String>,
        truncated: bool,
        error: Option<String>,
    },
    AutomationPrepared {
        prepared: AutomationPreparedV1,
    },
    AutomationRefused {
        code: String,
    },
    AutomationStopped {
        quiesced: bool,
        worker_exited: bool,
    },
    AutomationCheckpoint {
        disposition: String,
        state_version: i64,
        digest: String,
    },
    AutomationReconciled {
        worker_alive: bool,
        checkpoint_disposition: Option<String>,
        state_version: i64,
        state_digest: String,
    },
    AutomationBundle {
        files: std::collections::BTreeMap<String, String>,
    },
    Refused {
        reason: Refusal,
    },
}

impl std::fmt::Debug for Response {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Worktrees { .. } => "Worktrees",
            Self::Terminal { .. } => "Terminal",
            Self::CleanupAccepted => "CleanupAccepted",
            Self::Inventory { .. } => "ExecutionInventory",
            Self::Prepared { .. } => "ExecutionPrepared",
            Self::RuntimePrepared { .. } => "ExecutionRuntimePrepared",
            Self::EnvironmentSelected => "ExecutionEnvironmentSelected",
            Self::EnvironmentRefused { .. } => "ExecutionEnvironmentRefused",
            Self::Closed => "ExecutionClosed",
            Self::Call { .. } => "ExecutionResult",
            Self::CallGateway => "ManagedCallGateway",
            Self::ManagedRound { .. } => "ManagedRoundPrepared",
            Self::ManagedArtifact { .. } => "ManagedArtifactDelivered",
            Self::ManagedRoundRefused { .. } => "ManagedRoundRefused",
            Self::ManagedRoundPreflight { .. } => "ManagedRoundPreflight",
            Self::InspectRiskProfile { .. } => "InspectRiskProfile",
            Self::AutomationPrepared { .. } => "AutomationRunPrepared",
            Self::AutomationRefused { .. } => "AutomationRunRefused",
            Self::AutomationStopped { .. } => "AutomationRunStopped",
            Self::AutomationCheckpoint { .. } => "AutomationCheckpoint",
            Self::AutomationReconciled { .. } => "AutomationRunReconciled",
            Self::AutomationBundle { .. } => "AutomationBundleCaptured",
            Self::Refused { .. } => "ExecutionRefused",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutorInventory {
    pub protocol: u16,
    pub digest: String,
    pub version: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    Unavailable,
    InvalidRequest,
    IdentityMismatch,
    WorkspaceUnavailable,
    EnvironmentLost,
    PreparationFailed,
    Capacity,
}

#[cfg(test)]
mod tests {
    use crate::machine_protocol::{
        MACHINE_PROTOCOL_VERSION, MANAGED_CALL_PROTOCOL_VERSION,
        MANAGED_PREFLIGHT_PROTOCOL_VERSION, MachineCommand, MachineEvent, negotiate,
    };
    use serde_json::json;

    #[test]
    fn managed_round_preflight_has_its_own_protocol_floor() {
        let wire = json!({
            "command":"execution",
            "request_id":"preflight-1",
            "request":{
                "service_id":"service-test","machine_id":"hawk",
                "action":{"kind":"preflight_managed_round","preflight":{
                    "cwd":"/tasks/project","root":"/tasks/another","base":"a".repeat(40),
                    "files":["design.md"],"review":true
                }}
            }
        });
        let command: MachineCommand = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(&command).unwrap(), wire);
        assert_eq!(
            command.minimum_protocol(),
            MANAGED_PREFLIGHT_PROTOCOL_VERSION
        );
        assert_eq!(
            command.minimum_receive_protocol(),
            MANAGED_PREFLIGHT_PROTOCOL_VERSION
        );
        assert_eq!(MANAGED_PREFLIGHT_PROTOCOL_VERSION, 64);
        assert_eq!(negotiate(1, MACHINE_PROTOCOL_VERSION, 1, 63), Some(63));
        assert_eq!(negotiate(1, MACHINE_PROTOCOL_VERSION, 1, 64), Some(64));

        // Ordinary snapshot preparation retains its original floor.
        let prepare: MachineCommand = serde_json::from_value(json!({
            "command":"execution","request_id":"prepare-1",
            "request":{"service_id":"service-test","machine_id":"hawk","action":{
                "kind":"prepare_managed_round",
                "round":{"child_session_id":"child-1","parent_session_id":"parent-1",
                    "call_id":"call-1","workspace_id":"project","source_cwd":"/tasks/project",
                    "profile":"read_only_v1"}
            }}
        }))
        .unwrap();
        assert_eq!(prepare.minimum_protocol(), MANAGED_CALL_PROTOCOL_VERSION);
    }

    #[test]
    fn managed_round_preflight_response_is_typed_and_content_free() {
        for refused in [None, Some("base_not_found")] {
            let wire = json!({
                "event":"execution_response","request_id":"preflight-1",
                "response":{"kind":"managed_round_preflight","refused":refused}
            });
            let event: MachineEvent = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(serde_json::to_value(event).unwrap(), wire);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileStatus {
    Present,
    Absent,
    Invalid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    Routine,
    Elevated,
    Critical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    SecurityCompromise,
    IrreversibleDestruction,
    BlastRadius,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub schema: u16,
    #[serde(default, rename = "rule")]
    pub rules: Vec<Rule>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub paths: Vec<String>,
    pub class: Class,
    pub category: Option<Category>,
    #[serde(default)]
    pub traits: Vec<String>,
}
