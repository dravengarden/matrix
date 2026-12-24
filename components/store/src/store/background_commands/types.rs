//! Domain types and constants for Controller-owned Target Machine background
//! commands (`docs/antigravity-d3-background-commands.md` §5.2).

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::agent_model::BG_COMMAND_NOTICE_PREFIX;

/// Maximum active (`starting | running | stopping`) background commands per session.
pub const MAX_CONCURRENT_PER_SESSION: i64 = 4;
/// Maximum active (`starting | running | stopping`) background commands per owner user.
pub const MAX_CONCURRENT_PER_OWNER: i64 = 8;
/// Maximum background command starts per session within a rolling 1-hour window.
pub const MAX_STARTS_PER_SESSION_HOUR: i64 = 60;
/// Maximum persisted `output_preview` size in bytes (`32 KiB`).
pub const OUTPUT_PREVIEW_MAX_BYTES: usize = 32 * 1024;
/// Maximum persisted `command_preview` size in bytes.
pub const COMMAND_PREVIEW_MAX_BYTES: usize = 512;
/// Maximum persisted `reason` size in bytes.
pub const REASON_MAX_BYTES: usize = 512;
/// Maximum persisted `notice_text` size in bytes.
pub const NOTICE_TEXT_MAX_BYTES: usize = 16 * 1024;

#[must_use]
pub fn completion_id_for_bg_command(command_id: &str) -> String {
    format!("{BG_COMMAND_NOTICE_PREFIX}{command_id}")
}

/// Strip NUL bytes (PostgreSQL rejects `\0` in TEXT) and truncate cleanly to
/// `max_bytes` on a UTF-8 char boundary.
#[must_use]
pub fn sanitize_store_text(raw: &str, max_bytes: usize) -> String {
    let cleaned = if raw.contains('\0') {
        raw.replace('\0', "")
    } else {
        raw.to_owned()
    };
    if cleaned.len() <= max_bytes {
        return cleaned;
    }
    let mut end = max_bytes;
    while end > 0 && !cleaned.is_char_boundary(end) {
        end -= 1;
    }
    cleaned[..end].to_owned()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundCommandState {
    Starting,
    Running,
    Stopping,
    Completed,
    Failed,
    Expired,
    Stopped,
    Interrupted,
}

impl BackgroundCommandState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Stopping => "stopping",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Expired => "expired",
            Self::Stopped => "stopped",
            Self::Interrupted => "interrupted",
        }
    }

    #[must_use]
    pub const fn is_active(self) -> bool {
        matches!(self, Self::Starting | Self::Running | Self::Stopping)
    }

    #[must_use]
    pub const fn is_terminal(self) -> bool {
        !self.is_active()
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "starting" => Ok(Self::Starting),
            "running" => Ok(Self::Running),
            "stopping" => Ok(Self::Stopping),
            "completed" => Ok(Self::Completed),
            "failed" => Ok(Self::Failed),
            "expired" => Ok(Self::Expired),
            "stopped" => Ok(Self::Stopped),
            "interrupted" => Ok(Self::Interrupted),
            other => anyhow::bail!("unknown background_commands state {other:?}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundCleanupState {
    Pending,
    Confirmed,
    Unconfirmed,
}

impl BackgroundCleanupState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Confirmed => "confirmed",
            Self::Unconfirmed => "unconfirmed",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "pending" => Ok(Self::Pending),
            "confirmed" => Ok(Self::Confirmed),
            "unconfirmed" => Ok(Self::Unconfirmed),
            other => anyhow::bail!("unknown background_commands cleanup_state {other:?}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundCommandRecord {
    pub command_id: String,
    pub session_id: String,
    pub owner_user_id: String,
    pub provider_account_id: String,
    pub target_machine_id: String,
    pub operation_id: String,
    pub args_hash: String,
    pub clear_generation: i64,
    pub command_preview: String,
    pub cwd: String,
    pub state: BackgroundCommandState,
    pub cleanup_state: BackgroundCleanupState,
    pub exit_code: Option<i32>,
    pub reason: Option<String>,
    pub output_preview: Option<String>,
    pub output_total_bytes: i64,
    pub output_truncated: bool,
    pub created_at_ms: i64,
    pub started_at_ms: Option<i64>,
    pub deadline_ms: i64,
    pub finished_at_ms: Option<i64>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundCommandNoticeRecord {
    pub completion_id: String,
    pub command_id: String,
    pub parent_session_id: String,
    pub clear_generation: i64,
    pub state: crate::store::NoticeDeliveryState,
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
pub struct AdmitBackgroundCommand {
    pub command_id: String,
    pub session_id: String,
    pub owner_user_id: String,
    pub provider_account_id: String,
    pub target_machine_id: String,
    pub operation_id: String,
    pub args_hash: String,
    pub expected_clear_generation: Option<i64>,
    pub command_preview: String,
    pub cwd: String,
    pub deadline_ms: i64,
    pub now_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmitBackgroundCommandOutcome {
    Admitted(BackgroundCommandRecord),
    Replayed(BackgroundCommandRecord),
    Refused { code: &'static str, message: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettleBackgroundCommand {
    pub command_id: String,
    pub state: BackgroundCommandState,
    pub cleanup_state: BackgroundCleanupState,
    pub exit_code: Option<i32>,
    pub reason: Option<String>,
    pub output_preview: Option<String>,
    pub output_total_bytes: i64,
    pub output_truncated: bool,
    pub finished_at_ms: i64,
    pub now_ms: i64,
    pub enqueue_notice: bool,
    pub notice_text: Option<String>,
}
