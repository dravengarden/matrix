//! Domain types for durable Cowboy Automations storage (`docs/automations.md` §5).

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "TEXT", rename_all = "snake_case")]
pub enum AutomationState {
    PendingApproval,
    Active,
    Paused,
    CircuitOpen,
    Archived,
}

impl AutomationState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PendingApproval => "pending_approval",
            Self::Active => "active",
            Self::Paused => "paused",
            Self::CircuitOpen => "circuit_open",
            Self::Archived => "archived",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "pending_approval" => Ok(Self::PendingApproval),
            "active" => Ok(Self::Active),
            "paused" => Ok(Self::Paused),
            "circuit_open" => Ok(Self::CircuitOpen),
            "archived" => Ok(Self::Archived),
            other => bail!("unknown automation state {other:?}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "TEXT", rename_all = "snake_case")]
pub enum ApprovalStatus {
    Pending,
    Approved,
    Rejected,
    Superseded,
}

impl ApprovalStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
            Self::Superseded => "superseded",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "pending" => Ok(Self::Pending),
            "approved" => Ok(Self::Approved),
            "rejected" => Ok(Self::Rejected),
            "superseded" => Ok(Self::Superseded),
            other => bail!("unknown approval status {other:?}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "TEXT", rename_all = "snake_case")]
pub enum TriggerSource {
    Scheduled,
    Manual,
    QueuedFollowup,
}

impl TriggerSource {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Scheduled => "scheduled",
            Self::Manual => "manual",
            Self::QueuedFollowup => "queued_followup",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "scheduled" => Ok(Self::Scheduled),
            "manual" => Ok(Self::Manual),
            "queued_followup" => Ok(Self::QueuedFollowup),
            other => bail!("unknown trigger_source {other:?}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "TEXT", rename_all = "snake_case")]
pub enum RunState {
    Admitted,
    DeferredQuota,
    DeferredCapacity,
    QueuedFollowup,
    PreflightRunning,
    SessionStarting,
    Running,
    AwaitingInput,
    Stopping,
    Settling,
    Completed,
    Quiet,
    NeedsAttention,
    Failed,
    Cancelled,
    Skipped,
    DeferredExpired,
}

impl RunState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Admitted => "admitted",
            Self::DeferredQuota => "deferred_quota",
            Self::DeferredCapacity => "deferred_capacity",
            Self::QueuedFollowup => "queued_followup",
            Self::PreflightRunning => "preflight_running",
            Self::SessionStarting => "session_starting",
            Self::Running => "running",
            Self::AwaitingInput => "awaiting_input",
            Self::Stopping => "stopping",
            Self::Settling => "settling",
            Self::Completed => "completed",
            Self::Quiet => "quiet",
            Self::NeedsAttention => "needs_attention",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Skipped => "skipped",
            Self::DeferredExpired => "deferred_expired",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "admitted" => Ok(Self::Admitted),
            "deferred_quota" => Ok(Self::DeferredQuota),
            "deferred_capacity" => Ok(Self::DeferredCapacity),
            "queued_followup" => Ok(Self::QueuedFollowup),
            "preflight_running" => Ok(Self::PreflightRunning),
            "session_starting" => Ok(Self::SessionStarting),
            "running" => Ok(Self::Running),
            "awaiting_input" => Ok(Self::AwaitingInput),
            "stopping" => Ok(Self::Stopping),
            "settling" => Ok(Self::Settling),
            "completed" => Ok(Self::Completed),
            "quiet" => Ok(Self::Quiet),
            "needs_attention" => Ok(Self::NeedsAttention),
            "failed" => Ok(Self::Failed),
            "cancelled" => Ok(Self::Cancelled),
            "skipped" => Ok(Self::Skipped),
            "deferred_expired" => Ok(Self::DeferredExpired),
            other => bail!("unknown automation run state {other:?}"),
        }
    }

    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed
                | Self::Quiet
                | Self::NeedsAttention
                | Self::Failed
                | Self::Cancelled
                | Self::Skipped
                | Self::DeferredExpired
        )
    }

    #[must_use]
    pub const fn is_primary_active(self) -> bool {
        matches!(
            self,
            Self::Admitted
                | Self::DeferredQuota
                | Self::DeferredCapacity
                | Self::PreflightRunning
                | Self::SessionStarting
                | Self::Running
                | Self::AwaitingInput
                | Self::Stopping
                | Self::Settling
        )
    }

    #[must_use]
    pub const fn has_started_execution(self) -> bool {
        matches!(
            self,
            Self::PreflightRunning
                | Self::SessionStarting
                | Self::Running
                | Self::AwaitingInput
                | Self::Stopping
                | Self::Settling
        )
    }

    #[must_use]
    pub const fn is_triage_worthy(self) -> bool {
        matches!(self, Self::Completed | Self::NeedsAttention | Self::Failed)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "TEXT", rename_all = "snake_case")]
pub enum ChallengeKind {
    Intent,
    Challenge,
}

impl ChallengeKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Intent => "intent",
            Self::Challenge => "challenge",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "intent" => Ok(Self::Intent),
            "challenge" => Ok(Self::Challenge),
            other => bail!("unknown approval challenge kind {other:?}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "TEXT", rename_all = "snake_case")]
pub enum ChallengeAction {
    Approve,
    Reject,
    ResumeCircuit,
    Archive,
}

impl ChallengeAction {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Reject => "reject",
            Self::ResumeCircuit => "resume_circuit",
            Self::Archive => "archive",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "approve" => Ok(Self::Approve),
            "reject" => Ok(Self::Reject),
            "resume_circuit" | "resume" => Ok(Self::ResumeCircuit),
            "archive" => Ok(Self::Archive),
            other => bail!("unknown approval challenge action {other:?}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "TEXT", rename_all = "snake_case")]
pub enum StateDisposition {
    Committed,
    Unchanged,
    Discarded,
    NeverStaged,
}

impl StateDisposition {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Committed => "committed",
            Self::Unchanged => "unchanged",
            Self::Discarded => "discarded",
            Self::NeverStaged => "never_staged",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "committed" => Ok(Self::Committed),
            "unchanged" => Ok(Self::Unchanged),
            "discarded" => Ok(Self::Discarded),
            "never_staged" => Ok(Self::NeverStaged),
            other => bail!("unknown state disposition {other:?}"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct AutomationRecord {
    pub id: String,
    pub owner_user_id: String,
    pub slug: String,
    pub title: String,
    pub description: String,
    pub state: AutomationState,
    pub circuit_open_latched: bool,
    pub active_revision_id: Option<String>,
    pub pending_revision_id: Option<String>,
    /// Why the pending revision can never be approved and must be staged again.
    #[serde(default)]
    #[sqlx(default)]
    pub restage_reason: Option<String>,
    pub last_run_id: Option<String>,
    pub pause_epoch: i64,
    pub schedule_anchor_ms: Option<i64>,
    pub last_scheduled_slot_ms: Option<i64>,
    pub next_slot_at_ms: Option<i64>,
    pub next_due_at_ms: Option<i64>,
    pub consecutive_failures: i64,
    pub last_manual_run_at_ms: Option<i64>,
    pub state_version: i64,
    pub state_digest: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub archived_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct AutomationRevisionRecord {
    pub id: String,
    pub automation_id: String,
    pub owner_user_id: String,
    pub revision_seq: i64,
    pub approval_status: ApprovalStatus,
    pub definition_digest: String,
    pub bundle_definition_digest: String,
    pub context_tree_digest: String,
    pub bundle_bytes: i64,
    #[serde(default)]
    pub canonical_config_json: String,
    #[serde(default)]
    pub prompt_text: String,
    #[serde(default)]
    pub context_files_json: String,
    #[serde(default)]
    pub pinned_files_json: String,
    pub execution_machine_id: String,
    pub execution_machine_fingerprint: String,
    pub runtime_machine_id: String,
    pub runtime_machine_fingerprint: String,
    pub workspace_id: String,
    pub workspace_canonical_path: String,
    pub pinned_runtime_id: Option<String>,
    pub pinned_exec_sha256: Option<String>,
    pub execution_profile: String,
    pub provider_id: String,
    pub provider_account_id: Option<String>,
    pub staged_by_session_id: Option<String>,
    pub approved_by_user_id: Option<String>,
    pub approved_at_ms: Option<i64>,
    pub rejected_by_user_id: Option<String>,
    pub rejected_at_ms: Option<i64>,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct AutomationRunRecord {
    pub id: String,
    pub automation_id: String,
    pub revision_id: String,
    pub owner_user_id: String,
    pub trigger_source: TriggerSource,
    pub scheduled_slot_ms: Option<i64>,
    pub due_at_ms: Option<i64>,
    pub pause_epoch: i64,
    pub provider_account_id: String,
    pub execution_machine_id: String,
    pub runtime_machine_id: String,
    pub session_id: Option<String>,
    pub active_turn_id: Option<String>,
    pub worker_epoch: Option<String>,
    pub command_id: Option<String>,
    pub provider_generation_digest: Option<String>,
    pub target_executor_digest: Option<String>,
    pub workspace_incarnation_id: Option<String>,
    pub state: RunState,
    pub deferred_until_ms: Option<i64>,
    pub defer_expires_at_ms: Option<i64>,
    pub defer_attempts: i64,
    pub defer_reason: Option<String>,
    pub base_state_version: i64,
    pub committed_state_version: Option<i64>,
    pub state_disposition: Option<StateDisposition>,
    pub preflight_json: Option<String>,
    pub outcome_json: Option<String>,
    pub malformed_outcome_attempted: bool,
    pub headline: Option<String>,
    pub summary_md: Option<String>,
    pub artifacts_json: Option<String>,
    pub unstructured: bool,
    pub usage_json: Option<String>,
    pub error_code: Option<String>,
    pub error_detail: Option<String>,
    pub stop_requested_at_ms: Option<i64>,
    pub stop_reason: Option<String>,
    pub seen_at_ms: Option<i64>,
    pub created_at_ms: i64,
    pub started_at_ms: Option<i64>,
    pub finished_at_ms: Option<i64>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct ApprovalChallengeRecord {
    pub challenge_id: String,
    pub automation_id: String,
    pub owner_user_id: String,
    pub kind: ChallengeKind,
    pub action: ChallengeAction,
    pub revision_id: Option<String>,
    pub expected_definition_digest: Option<String>,
    pub expected_context_tree_digest: Option<String>,
    pub expected_pause_epoch: i64,
    pub expected_state: String,
    pub operation_id: String,
    pub browser_session_id: Option<String>,
    pub state: String,
    pub expires_at_ms: i64,
    pub consumed_at_ms: Option<i64>,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone)]
pub struct CallerMachinePlacement {
    pub execution_machine_id: String,
    pub runtime_machine_id: String,
}

#[derive(Debug, Clone)]
pub struct StageRevisionInput {
    pub owner_user_id: String,
    pub existing_automation_id: Option<String>,
    pub slug: String,
    pub title: String,
    pub description: String,
    pub definition_digest: String,
    pub bundle_definition_digest: String,
    pub context_tree_digest: String,
    pub bundle_bytes: i64,
    pub canonical_config_json: String,
    pub prompt_text: String,
    pub context_files_json: String,
    pub pinned_files_json: String,
    pub execution_machine_id: String,
    pub execution_machine_fingerprint: String,
    pub runtime_machine_id: String,
    pub runtime_machine_fingerprint: String,
    pub workspace_id: String,
    pub workspace_canonical_path: String,
    pub pinned_runtime_id: Option<String>,
    pub pinned_exec_sha256: Option<String>,
    pub execution_profile: String,
    pub provider_id: String,
    pub provider_account_id: Option<String>,
    pub staged_by_session_id: Option<String>,
    /// Optional verified caller placement (for MCP same-Machine enforcement).
    pub caller_placement: Option<CallerMachinePlacement>,
    pub operation_id: String,
    pub request_hash: String,
    pub max_automations_per_owner: i64,
    pub max_pending_revisions_per_automation: i64,
    pub max_owner_bytes: i64,
    pub now_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StageRevisionResult {
    pub automation: AutomationRecord,
    pub revision: AutomationRevisionRecord,
    pub replayed: bool,
}

#[derive(Debug, Clone)]
pub struct CreateChallengeInput {
    pub automation_id: String,
    pub owner_user_id: String,
    pub kind: ChallengeKind,
    pub action: ChallengeAction,
    pub revision_id: Option<String>,
    pub expected_definition_digest: Option<String>,
    pub expected_context_tree_digest: Option<String>,
    pub expected_pause_epoch: i64,
    pub expected_state: String,
    pub operation_id: String,
    pub browser_session_id: Option<String>,
    pub token_sha256: String,
    pub expires_at_ms: i64,
    pub now_ms: i64,
}

#[derive(Debug, Clone)]
pub struct ConsumeChallengeInput {
    pub challenge_id: String,
    pub automation_id: String,
    pub owner_user_id: String,
    pub action: ChallengeAction,
    pub token_sha256: String,
    pub browser_session_id: String,
    pub operation_id: String,
    pub expected_revision_id: Option<String>,
    pub expected_definition_digest: Option<String>,
    pub expected_context_tree_digest: Option<String>,
    pub expected_pause_epoch: i64,
    pub next_slot_at_ms: Option<i64>,
    pub next_due_at_ms: Option<i64>,
    pub now_ms: i64,
}

#[derive(Debug, Clone, Copy)]
pub struct AdmissionLimits {
    pub max_concurrent_runs: i64,
    pub max_concurrent_per_account: i64,
    pub manual_run_min_interval_ms: i64,
}

#[derive(Debug, Clone)]
pub struct AdvanceScheduleNeutralInput {
    pub automation_id: String,
    pub expected_revision_id: String,
    pub expected_pause_epoch: i64,
    pub expected_next_slot_at_ms: i64,
    pub expected_next_due_at_ms: i64,
    pub last_scheduled_slot_ms: i64,
    pub next_slot_at_ms: Option<i64>,
    pub next_due_at_ms: Option<i64>,
    pub now_ms: i64,
}

#[derive(Debug, Clone)]
pub struct ClaimScheduledSlotInput {
    pub automation_id: String,
    pub expected_revision_id: String,
    pub expected_pause_epoch: i64,
    pub expected_next_slot_at_ms: i64,
    pub expected_next_due_at_ms: i64,
    pub nominal_slot_ms: i64,
    pub due_at_ms: i64,
    pub next_slot_at_ms: Option<i64>,
    pub next_due_at_ms: Option<i64>,
    /// Next slot to write when overlap skips an `after_completion` scheduled trigger.
    pub next_slot_on_skip: Option<(i64, i64)>,
    pub overlap_policy: String,
    pub limits: AdmissionLimits,
    pub now_ms: i64,
}

#[derive(Debug, Clone)]
pub struct AdmitManualRunInput {
    pub automation_id: String,
    pub owner_user_id: String,
    pub operation_id: String,
    pub request_hash: String,
    pub overlap_policy: String,
    pub caller_placement: Option<CallerMachinePlacement>,
    pub limits: AdmissionLimits,
    pub now_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum AdmitRunOutcome {
    Admitted {
        run: AutomationRunRecord,
        cancelled_previous_run_id: Option<String>,
    },
    QueuedFollowup {
        run: AutomationRunRecord,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stopping_previous_run_id: Option<String>,
    },
    DeferredCapacity {
        run: AutomationRunRecord,
        reason: String,
    },
    SkippedOverlap {
        run: AutomationRunRecord,
    },
    SlotAlreadyClaimed,
    StaleSnapshot,
    RateLimited {
        retry_after_ms: i64,
    },
    NotRunnable {
        reason: String,
    },
    Replayed {
        response_json: String,
    },
}

#[derive(Debug, Clone)]
pub struct BindRunLaunchInput<'a> {
    pub run_id: &'a str,
    pub expected_pause_epoch: i64,
    pub session_id: &'a str,
    pub turn_id: &'a str,
    pub worker_epoch: &'a str,
    pub command_id: &'a str,
    pub provider_generation_digest: &'a str,
    pub target_executor_digest: &'a str,
    pub workspace_incarnation_id: &'a str,
    pub base_state_version: i64,
    pub now_ms: i64,
}

#[derive(Debug, Clone)]
pub struct RecordRunReportInput<'a> {
    pub run_id: &'a str,
    pub turn_id: &'a str,
    pub headline: &'a str,
    pub summary_md: Option<&'a str>,
    pub outcome_json: &'a str,
    pub artifacts_json: Option<&'a str>,
    pub now_ms: i64,
}

#[derive(Debug, Clone)]
pub struct SettleRunInput {
    pub run_id: String,
    pub terminal_state: RunState,
    pub max_consecutive_failures: i64,
    pub headline: Option<String>,
    pub summary_md: Option<String>,
    pub outcome_json: Option<String>,
    pub artifacts_json: Option<String>,
    pub unstructured: bool,
    pub usage_json: Option<String>,
    pub error_code: Option<String>,
    pub error_detail: Option<String>,
    pub committed_state_version: Option<i64>,
    pub state_digest: Option<String>,
    pub state_disposition: Option<StateDisposition>,
    pub notify_category: Option<String>,
    pub notify_expires_at_ms: Option<i64>,
    pub next_slot_after_completion: Option<(i64, i64)>,
    pub update_schedule_anchor: bool,
    pub now_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettleRunResult {
    pub settled: bool,
    pub run: AutomationRunRecord,
    pub circuit_opened: bool,
    pub promoted_followup_run_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct AutomationMachineFenceRecord {
    pub run_id: String,
    pub machine_id: String,
    pub fence_kind: String,
    pub state: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone)]
pub struct EligiblePushDeliveryTarget {
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
    pub subscription_generation: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutomationNotificationPrefsRecord {
    pub endpoint_sha256: String,
    pub owner_user_id: String,
    pub completed: bool,
    pub needs_attention: bool,
    pub failed: bool,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct OperationReceiptRecord {
    pub owner_user_id: String,
    pub operation_id: String,
    pub action: String,
    pub request_hash: String,
    pub status: String,
    pub response_json: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TriageRunItem {
    pub run: AutomationRunRecord,
    pub automation_slug: String,
    pub automation_title: String,
    pub automation_state: AutomationState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkSeenOutcome {
    Marked,
    AlreadySeen,
    NotTerminal,
    NotFound,
}
