//! Domain types and constants for durable Controller-owned Tier B subagents
//! (`docs/antigravity-m3-complete-subagents.md` §5.1).

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::agent_model::SUBAGENT_NOTICE_PREFIX;
use crate::store::NoticeDeliveryState;

/// Maximum active (`starting | running`) Tier B subagents per parent session.
pub const MAX_ACTIVE_TIER_B_PER_PARENT: i64 = 4;
/// Maximum non-killed (`state <> 'killed'`) Tier B subagents per parent session.
pub const MAX_TOTAL_TIER_B_PER_PARENT: i64 = 16;
/// Maximum active (`starting | running`) Tier B subagents per runtime Machine.
pub const MAX_ACTIVE_TIER_B_PER_MACHINE: i64 = 8;
/// Maximum non-killed (`state <> 'killed'`) Tier B subagents per runtime Machine.
pub const MAX_TOTAL_TIER_B_PER_MACHINE: i64 = 32;
/// Maximum custom subagent type definitions per parent session.
pub const MAX_DEFINED_TYPES_PER_PARENT: i64 = 32;

pub const DESCRIPTION_MAX_BYTES: usize = 512;
pub const SYSTEM_PROMPT_MAX_BYTES: usize = 32 * 1024;
pub const ROLE_MAX_BYTES: usize = 128;
pub const PROMPT_PREVIEW_MAX_BYTES: usize = 512;
pub const REPORT_MAX_BYTES: usize = 16 * 1024;
pub const ERROR_MAX_BYTES: usize = 2 * 1024;
pub const NOTICE_TEXT_MAX_BYTES: usize = 16 * 1024;

#[must_use]
pub fn completion_id_for_subagent_turn(subagent_id: &str, turn_seq: i64) -> String {
    format!("{SUBAGENT_NOTICE_PREFIX}{subagent_id}:{turn_seq}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubagentWorkspaceMode {
    Share,
    Branch,
}

impl SubagentWorkspaceMode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Share => "share",
            Self::Branch => "branch",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "share" => Ok(Self::Share),
            "branch" => Ok(Self::Branch),
            other => anyhow::bail!("unknown subagent workspace_mode {other:?}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubagentState {
    Starting,
    Running,
    Idle,
    Stopping,
    Failed,
    Killed,
}

impl SubagentState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Idle => "idle",
            Self::Stopping => "stopping",
            Self::Failed => "failed",
            Self::Killed => "killed",
        }
    }

    #[must_use]
    pub const fn is_active(self) -> bool {
        matches!(self, Self::Starting | Self::Running)
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "starting" => Ok(Self::Starting),
            "running" => Ok(Self::Running),
            "idle" => Ok(Self::Idle),
            "stopping" => Ok(Self::Stopping),
            "failed" => Ok(Self::Failed),
            "killed" => Ok(Self::Killed),
            other => anyhow::bail!("unknown subagent_sessions state {other:?}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubagentCleanupState {
    Unconfirmed,
    Confirmed,
}

impl SubagentCleanupState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unconfirmed => "unconfirmed",
            Self::Confirmed => "confirmed",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "unconfirmed" => Ok(Self::Unconfirmed),
            "confirmed" => Ok(Self::Confirmed),
            other => anyhow::bail!("unknown subagent_sessions cleanup_state {other:?}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubagentTurnState {
    Starting,
    Running,
    Completed,
    Stopped,
    Failed,
}

impl SubagentTurnState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Stopped => "stopped",
            Self::Failed => "failed",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "starting" => Ok(Self::Starting),
            "running" => Ok(Self::Running),
            "completed" => Ok(Self::Completed),
            "stopped" => Ok(Self::Stopped),
            "failed" => Ok(Self::Failed),
            other => anyhow::bail!("unknown subagent_turns state {other:?}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentDefinitionRecord {
    pub parent_session_id: String,
    pub name: String,
    pub description: String,
    pub system_prompt: String,
    pub enable_write_tools: bool,
    pub enable_mcp_tools: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpsertSubagentDefinition {
    pub parent_session_id: String,
    pub name: String,
    pub description: String,
    pub system_prompt: String,
    pub enable_write_tools: bool,
    pub enable_mcp_tools: bool,
    pub now_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpsertSubagentDefinitionOutcome {
    Saved(SubagentDefinitionRecord),
    CapacityExceeded,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentSessionRecord {
    pub subagent_id: String,
    pub parent_session_id: String,
    pub child_session_id: String,
    pub operation_id: String,
    pub args_hash: String,
    pub owner_user_id: String,
    pub provider_account_id: String,
    pub runtime_machine_id: String,
    pub target_machine_id: String,
    pub type_name: String,
    pub role: String,
    pub workspace_mode: SubagentWorkspaceMode,
    pub workspace_path: String,
    pub branch_name: Option<String>,
    pub model: Option<String>,
    pub enable_write_tools: bool,
    pub enable_mcp_tools: bool,
    pub state: SubagentState,
    pub cleanup_state: SubagentCleanupState,
    pub turn_count: i64,
    pub active_turn_seq: i64,
    pub snapshot_revision: i64,
    pub last_report: Option<String>,
    pub last_error: Option<String>,
    pub clear_generation: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub killed_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentTurnRecord {
    pub subagent_id: String,
    pub turn_seq: i64,
    pub operation_id: String,
    pub args_hash: String,
    pub prompt_preview: String,
    pub state: SubagentTurnState,
    pub report: Option<String>,
    pub error: Option<String>,
    pub created_at_ms: i64,
    pub finished_at_ms: Option<i64>,
    pub delivery_worker_epoch: Option<String>,
    pub delivery_turn_id: Option<String>,
    pub delivery_cmid: Option<String>,
    pub cancel_operation_id: Option<String>,
    pub cancel_requested_at_ms: Option<i64>,
    pub cancel_state: Option<String>,
    pub cancel_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentNoticeRecord {
    pub completion_id: String,
    pub subagent_id: String,
    pub turn_seq: i64,
    pub parent_session_id: String,
    pub clear_generation: i64,
    pub state: NoticeDeliveryState,
    pub dispatch_started_at_ms: Option<i64>,
    pub dispatch_command_id: Option<String>,
    pub dispatch_worker_epoch: Option<String>,
    pub echo_seq: Option<u64>,
    pub reason: Option<String>,
    pub last_undelivered_key: Option<String>,
    pub notice_text: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone)]
pub struct AdmitSubagentStart {
    pub subagent_id: String,
    pub parent_session_id: String,
    pub child_session_id: String,
    pub operation_id: String,
    pub args_hash: String,
    pub owner_user_id: String,
    pub provider_account_id: String,
    pub runtime_machine_id: String,
    pub target_machine_id: String,
    pub type_name: String,
    pub role: String,
    pub workspace_mode: SubagentWorkspaceMode,
    pub model: Option<String>,
    pub enable_write_tools: bool,
    pub enable_mcp_tools: bool,
    pub prompt_preview: String,
    pub clear_generation: i64,
    pub now_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmitSubagentStartOutcome {
    Admitted(Box<SubagentSessionRecord>),
    Replayed(Box<SubagentSessionRecord>),
    OperationConflict,
    AccountUnavailable,
    /// The parent's actor cannot start one yet.
    ParentHasMoved,
    ParentActiveLimit,
    ParentTotalLimit,
    MachineActiveLimit,
    MachineTotalLimit,
}

#[derive(Debug, Clone)]
pub struct AdmitSubagentTurn {
    pub parent_session_id: String,
    pub subagent_id: String,
    pub operation_id: String,
    pub args_hash: String,
    pub prompt_preview: String,
    pub now_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmitSubagentTurnOutcome {
    Admitted {
        session: Box<SubagentSessionRecord>,
        turn: SubagentTurnRecord,
    },
    Replayed {
        session: Box<SubagentSessionRecord>,
        turn: SubagentTurnRecord,
    },
    OperationConflict,
    NotFound,
    Busy,
    Killed,
    NotReusable,
    AccountUnavailable,
    ParentActiveLimit,
    MachineActiveLimit,
}

#[derive(Debug, Clone)]
pub struct SettleSubagentTurn {
    pub subagent_id: String,
    pub expected_turn_seq: i64,
    pub next_session_state: SubagentState,
    pub turn_state: SubagentTurnState,
    pub report: Option<String>,
    pub error: Option<String>,
    pub notice_text: Option<String>,
    pub current_parent_clear_generation: i64,
    pub now_ms: i64,
}
