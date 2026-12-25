//! Domain types, constants, and transaction request/outcome enums for Stage 4
//! Target-hosted `run_workflow`.

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::agent_model::WORKFLOW_NOTICE_PREFIX;
use crate::store::NoticeDeliveryState;

pub const MAX_CONCURRENT_WORKFLOWS_PER_SESSION: i64 = 2;
pub const MAX_CONCURRENT_WORKFLOWS_PER_MACHINE: i64 = 4;
pub const MAX_ACTIVE_TURNS_PER_WORKFLOW: i64 = 6;
pub const MAX_RETAINED_HANDLES_PER_WORKFLOW: i64 = 12;
pub const MAX_TOTAL_AGENTS_PER_WORKFLOW: i64 = 48;
pub const MAX_TURNS_PER_WORKFLOW_AGENT: i32 = 30;
pub const MAX_WORKFLOW_EVENTS: i64 = 2_000;
pub const MAX_WORKFLOW_EVENT_BYTES: i64 = 512 * 1024;
pub const MAX_WORKFLOW_RECEIPTS: i64 = 2_500;
pub const SYNC_WAIT_LEASE_MS: i64 = 15_000;
pub const WORKFLOW_NOTICE_TEXT_MAX_BYTES: usize = 32 * 1024;
pub const WORKFLOW_FINISH_JSON_MAX_BYTES: usize = 240 * 1024;
pub const WORKFLOW_RPC_RESPONSE_MAX_BYTES: usize = 264 * 1024;
pub const WORKFLOW_EVENT_BODY_MAX_BYTES: usize = 16 * 1024;
pub const WORKFLOW_OUTPUT_TAIL_MAX_BYTES: usize = 64 * 1024;
pub const WORKFLOW_ERROR_MAX_BYTES: usize = 4 * 1024;

#[must_use]
pub fn completion_id_for_workflow(workflow_id: &str) -> String {
    format!("{WORKFLOW_NOTICE_PREFIX}{workflow_id}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowState {
    Starting,
    Running,
    Cancelling,
    Completed,
    Failed,
    Expired,
    Stopped,
    Interrupted,
}

impl WorkflowState {
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Cancelling => "cancelling",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Expired => "expired",
            Self::Stopped => "stopped",
            Self::Interrupted => "interrupted",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "starting" => Ok(Self::Starting),
            "running" => Ok(Self::Running),
            "cancelling" => Ok(Self::Cancelling),
            "completed" => Ok(Self::Completed),
            "failed" => Ok(Self::Failed),
            "expired" => Ok(Self::Expired),
            "stopped" => Ok(Self::Stopped),
            "interrupted" => Ok(Self::Interrupted),
            other => anyhow::bail!("unknown workflows state {other:?}"),
        }
    }

    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed | Self::Expired | Self::Stopped | Self::Interrupted
        )
    }

    #[must_use]
    pub const fn is_active(self) -> bool {
        matches!(self, Self::Starting | Self::Running | Self::Cancelling)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowCleanupState {
    Unconfirmed,
    Confirmed,
}

impl WorkflowCleanupState {
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Unconfirmed => "unconfirmed",
            Self::Confirmed => "confirmed",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "unconfirmed" => Ok(Self::Unconfirmed),
            "confirmed" => Ok(Self::Confirmed),
            other => anyhow::bail!("unknown workflow cleanup_state {other:?}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowEventKind {
    Phase,
    Log,
}

impl WorkflowEventKind {
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Phase => "phase",
            Self::Log => "log",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "phase" => Ok(Self::Phase),
            "log" => Ok(Self::Log),
            other => anyhow::bail!("unknown workflow_events kind {other:?}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowAgentWorkspaceMode {
    Inherit,
    Share,
    Branch,
}

impl WorkflowAgentWorkspaceMode {
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Inherit => "inherit",
            Self::Share => "share",
            Self::Branch => "branch",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "inherit" => Ok(Self::Inherit),
            "share" => Ok(Self::Share),
            "branch" => Ok(Self::Branch),
            other => anyhow::bail!("unknown workflow_agents workspace_mode {other:?}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowAgentState {
    Starting,
    Running,
    Waiting,
    Stopping,
    Killed,
    Failed,
}

impl WorkflowAgentState {
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::Stopping => "stopping",
            Self::Killed => "killed",
            Self::Failed => "failed",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "starting" => Ok(Self::Starting),
            "running" => Ok(Self::Running),
            "waiting" => Ok(Self::Waiting),
            "stopping" => Ok(Self::Stopping),
            "killed" => Ok(Self::Killed),
            "failed" => Ok(Self::Failed),
            other => anyhow::bail!("unknown workflow_agents state {other:?}"),
        }
    }

    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Killed | Self::Failed)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowRpcKind {
    Log,
    Phase,
    AgentRun,
    AgentTurn,
    AgentClose,
    CancelTombstone,
}

impl WorkflowRpcKind {
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Log => "log",
            Self::Phase => "phase",
            Self::AgentRun => "agent_run",
            Self::AgentTurn => "agent_turn",
            Self::AgentClose => "agent_close",
            Self::CancelTombstone => "cancel_tombstone",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "log" => Ok(Self::Log),
            "phase" => Ok(Self::Phase),
            "agent_run" => Ok(Self::AgentRun),
            "agent_turn" => Ok(Self::AgentTurn),
            "agent_close" => Ok(Self::AgentClose),
            "cancel_tombstone" => Ok(Self::CancelTombstone),
            other => anyhow::bail!("unknown workflow_rpc_receipts kind {other:?}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowRpcState {
    Pending,
    Completed,
    Cancelled,
    Failed,
}

impl WorkflowRpcState {
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "pending" => Ok(Self::Pending),
            "completed" => Ok(Self::Completed),
            "cancelled" => Ok(Self::Cancelled),
            "failed" => Ok(Self::Failed),
            other => anyhow::bail!("unknown workflow_rpc_receipts state {other:?}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowHandoffState {
    Pending,
    SyncReturned,
    AsyncEnqueued,
    Suppressed,
}

impl WorkflowHandoffState {
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::SyncReturned => "sync_returned",
            Self::AsyncEnqueued => "async_enqueued",
            Self::Suppressed => "suppressed",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "pending" => Ok(Self::Pending),
            "sync_returned" => Ok(Self::SyncReturned),
            "async_enqueued" => Ok(Self::AsyncEnqueued),
            "suppressed" => Ok(Self::Suppressed),
            other => anyhow::bail!("unknown workflow handoff_state {other:?}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct WorkflowRecord {
    pub workflow_id: String,
    pub run_incarnation: String,
    pub parent_session_id: String,
    pub owner_user_id: String,
    pub provider_account_id: String,
    pub runtime_machine_id: String,
    pub target_machine_id: String,
    pub operation_id: String,
    pub args_hash: String,
    pub description: String,
    pub cwd: String,
    pub script_path: Option<String>,
    pub admitted_mode_rev: i64,
    pub plan_fence_pending: bool,
    pub parent_cutoff_seq: i64,
    pub trajectory_snapshot_json: String,
    pub definitions_json: String,
    pub clear_generation: i64,
    pub sync_wait_reserved: bool,
    pub sync_wait_owner: Option<String>,
    pub sync_wait_lease_until_ms: Option<i64>,
    pub handoff_state: WorkflowHandoffState,
    pub handoff_payload_json: Option<String>,
    pub state: WorkflowState,
    pub cleanup_state: WorkflowCleanupState,
    pub target_cleanup_confirmed: bool,
    pub target_purged: bool,
    pub current_phase: Option<String>,
    pub exit_code: Option<i32>,
    pub error_line: Option<i32>,
    pub error_message: Option<String>,
    pub output_tail: String,
    pub output_total_bytes: i64,
    pub output_truncated: bool,
    pub deadline_ms: i64,
    pub created_at_ms: i64,
    pub started_at_ms: Option<i64>,
    pub finished_at_ms: Option<i64>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowEventRecord {
    pub workflow_id: String,
    pub seq: i64,
    pub kind: WorkflowEventKind,
    pub phase_name: Option<String>,
    pub body: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct WorkflowAgentRecord {
    pub agent_id: String,
    pub workflow_id: String,
    pub parent_session_id: String,
    pub session_id: String,
    pub owner_user_id: String,
    pub provider_account_id: String,
    pub runtime_machine_id: String,
    pub target_machine_id: String,
    pub create_rpc_id: String,
    pub phase_name: Option<String>,
    pub role: Option<String>,
    pub type_name: String,
    pub workspace_mode: WorkflowAgentWorkspaceMode,
    pub workspace_path: String,
    pub branch_name: Option<String>,
    pub last_head_commit: Option<String>,
    pub model: String,
    pub enable_write_tools: bool,
    pub enable_mcp_tools: bool,
    pub system_prompt: Option<String>,
    pub single_shot: bool,
    pub state: WorkflowAgentState,
    pub runtime_cleanup_confirmed: bool,
    pub target_cleanup_confirmed: bool,
    pub session_soft_deleted: bool,
    pub cleanup_state: WorkflowCleanupState,
    pub turn_count: i32,
    pub active_turn_seq: i32,
    pub cancel_requested_turn_seq: Option<i32>,
    pub active_turn_token: Option<String>,
    pub active_rpc_id: Option<String>,
    pub active_schema_rev: i32,
    pub active_schema_json: Option<String>,
    pub active_dispatch_command_id: Option<String>,
    pub active_dispatch_worker_epoch: Option<String>,
    pub active_dispatch_floor_seq: i64,
    pub active_prompt_echo_seq: Option<i64>,
    pub turn_finish_seq: Option<i32>,
    pub turn_finish_json: Option<String>,
    pub last_error: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub closed_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowRpcReceiptRecord {
    pub workflow_id: String,
    pub rpc_id: String,
    pub kind: WorkflowRpcKind,
    pub args_hash: String,
    pub state: WorkflowRpcState,
    pub response_json: Option<String>,
    pub agent_id: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowNoticeRecord {
    pub completion_id: String,
    pub workflow_id: String,
    pub parent_session_id: String,
    pub clear_generation: i64,
    pub state: NoticeDeliveryState,
    pub dispatch_started_at_ms: Option<i64>,
    pub dispatch_command_id: Option<String>,
    pub dispatch_worker_epoch: Option<String>,
    pub echo_seq: Option<i64>,
    pub reason: Option<String>,
    pub last_undelivered_key: Option<String>,
    pub notice_text: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdmitWorkflow {
    pub workflow_id: String,
    pub run_incarnation: String,
    pub parent_session_id: String,
    pub owner_user_id: String,
    pub provider_account_id: String,
    pub runtime_machine_id: String,
    pub target_machine_id: String,
    pub operation_id: String,
    pub args_hash: String,
    pub description: String,
    pub cwd: String,
    pub script_path: Option<String>,
    pub admitted_mode_rev: i64,
    pub parent_cutoff_seq: i64,
    pub trajectory_snapshot_json: String,
    pub definitions_json: String,
    pub sync_wait_reserved: bool,
    pub sync_wait_owner: Option<String>,
    pub sync_wait_lease_until_ms: Option<i64>,
    pub deadline_ms: i64,
    pub now_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmitWorkflowOutcome {
    Admitted(Box<WorkflowRecord>),
    IdempotentReplay(Box<WorkflowRecord>),
    OperationConflict,
    AccountStopped,
    ParentMissingOrTrashed,
    /// Its actor cannot start one yet.
    ParentHasMoved,
    SessionConcurrencyLimit,
    MachineConcurrencyLimit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordWorkflowEvent {
    pub workflow_id: String,
    pub rpc_id: String,
    pub args_hash: String,
    pub kind: WorkflowEventKind,
    pub phase_name: Option<String>,
    pub body: String,
    pub now_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordWorkflowEventOutcome {
    Recorded(WorkflowEventRecord),
    Replay(WorkflowRpcReceiptRecord),
    BudgetExceeded,
    Cancelled,
    Conflict,
    WorkflowNotRunning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettleWorkflowTerminal {
    pub workflow_id: String,
    pub terminal_state: WorkflowState,
    pub exit_code: Option<i32>,
    pub error_line: Option<i32>,
    pub error_message: Option<String>,
    pub output_tail: String,
    pub output_total_bytes: i64,
    pub output_truncated: bool,
    pub target_cleanup_confirmed: bool,
    pub notice_text: String,
    pub current_boot_id: String,
    pub suppress_notice: bool,
    pub now_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettleWorkflowTerminalOutcome {
    pub workflow: WorkflowRecord,
    pub notice: Option<WorkflowNoticeRecord>,
    pub stopped_agents: Vec<WorkflowAgentRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RpcReserveOutcome {
    Reserved,
    Replay(WorkflowRpcReceiptRecord),
    BudgetExceeded,
    Cancelled,
    Conflict,
    WorkflowNotRunning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdmitWorkflowAgentRun {
    pub agent_id: String,
    pub workflow_id: String,
    pub parent_session_id: String,
    pub session_id: String,
    pub owner_user_id: String,
    pub provider_account_id: String,
    pub runtime_machine_id: String,
    pub target_machine_id: String,
    pub create_rpc_id: String,
    pub rpc_id: String,
    pub phase_name: Option<String>,
    pub role: Option<String>,
    pub type_name: String,
    pub workspace_mode: WorkflowAgentWorkspaceMode,
    pub workspace_path: String,
    pub branch_name: Option<String>,
    pub model: String,
    pub enable_write_tools: bool,
    pub enable_mcp_tools: bool,
    pub system_prompt: Option<String>,
    pub single_shot: bool,
    pub turn_token: String,
    pub schema_json: Option<String>,
    pub now_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdmitWorkflowAgentTurn {
    pub workflow_id: String,
    pub agent_id: String,
    pub rpc_id: String,
    pub owner_user_id: String,
    pub provider_account_id: String,
    pub runtime_machine_id: String,
    pub turn_token: String,
    pub schema_json: Option<String>,
    pub now_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmitWorkflowAgentOutcome {
    Admitted(Box<WorkflowAgentRecord>),
    WorkflowNotRunning,
    ReceiptCancelled,
    ReceiptSettled(WorkflowRpcReceiptRecord),
    AccountStopped,
    AgentNotFound,
    AgentNotWaiting,
    AgentSingleShot,
    TurnLimitExceeded,
    TotalAgentsLimitExceeded,
    RetainedHandleLimitExceeded,
    RetryableCapacity { reason: &'static str },
    PermanentCapacityExhausted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordWorkflowAgentFinish {
    pub agent_id: String,
    pub turn_seq: i32,
    pub turn_token: String,
    pub worker_epoch: Option<String>,
    pub finish_json: String,
    pub head_commit: Option<String>,
    pub now_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordWorkflowAgentFinishOutcome {
    Recorded(Box<WorkflowAgentRecord>),
    AlreadyFinished,
    InvalidTurnOrToken,
    AgentNotRunning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettleWorkflowAgentTurnEnd {
    pub agent_id: String,
    pub expected_turn_seq: i32,
    pub turn_completed: bool,
    pub fallback_text: Option<String>,
    pub error_message: Option<String>,
    pub now_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettleWorkflowAgentTurnEndOutcome {
    pub agent: WorkflowAgentRecord,
    pub rpc_id: String,
    pub receipt_state: WorkflowRpcState,
    pub response_json: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CancelWorkflowRpcOutcome {
    pub cancelled: bool,
    pub already_settled: Option<WorkflowRpcState>,
    pub affected_agent: Option<WorkflowAgentRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkflowAgentCloseOutcome {
    Closed(Box<WorkflowAgentRecord>),
    Replay(WorkflowRpcReceiptRecord),
    Conflict,
    AgentNotFound,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowAgentCleanupOutcome {
    pub agent: WorkflowAgentRecord,
    pub workflow_confirmed: bool,
}
