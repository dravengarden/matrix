//! Protocol 81 subset copied from Matrix 68e580ad7ad79c634f211474a3e522253b27a265.

use crate::{ProviderAccountId, ProviderBehaviorContract};
use serde::{Deserialize, Serialize};
#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkerState {
    Starting,
    Running,
    Busy,
    Draining,
    Exited,
    Crashed,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct DeliveryTarget {
    pub worker_epoch: String,
    pub turn_id: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Default, Debug)]
#[serde(deny_unknown_fields)]
pub struct DeliveryControls {
    pub version: u16,
    pub next_checkpoint: bool,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct WorkerSnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_no: Option<u32>,
    pub session_id: String,
    pub worker_epoch: String,
    pub generation: String,
    pub executable: Option<String>,
    pub launch: Option<StartSession>,
    pub state: WorkerState,
    pub agent_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_thread_materialized: Option<bool>,
    pub current_turn_id: Option<String>,
    pub supports_current_turn: bool,
    pub delivery_controls: DeliveryControls,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wrap_up_steering: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub btw: Option<BtwCapabilities>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub supports_subagent_cancel: bool,
    pub last_runtime_seq: u64,
    pub pending_permissions: Vec<String>,
    pub config_options: Option<serde_json::Value>,
    pub context_used: Option<u64>,
    pub context_size: Option<u64>,
    pub pending_prompt_count: u64,
    pub drain_requested: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_tasks: Option<u32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reports_worker_pins: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_pinned_background_tasks: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_cycle_id: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub native_cycle_active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incarnation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_unit: Option<AccountUnitHandle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uncertain_effect: Option<UncertainEffect>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub crashed_drain_active: bool,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct AccountUnitHandle {
    pub unit: String,
    pub invocation_id: Option<String>,
    pub boot_id: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct UncertainEffect {
    pub method: String,
    pub sequence: u64,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct BtwCapabilities {
    pub supported: bool,
    pub streaming: bool,
    pub multi_turn: bool,
    pub cancel: bool,
    pub promote_native: bool,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Default, Debug)]
#[serde(deny_unknown_fields)]
pub struct StartSession {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegation_launch: Option<DelegationLaunch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_no: Option<u32>,
    pub session_id: String,
    pub provider: String,
    pub provider_account_id: ProviderAccountId,
    pub provider_version: String,
    pub provider_generation_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_auth_generation: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_credential_auth_generation: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_behavior: Option<ProviderBehaviorContract>,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_binding: Option<Box<crate::execution::LaunchBinding>>,
    pub agent_session_id: Option<String>,
    pub system: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_compact_token_limit: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_protection: Option<bool>,
    pub generation: String,
    pub fallback_for: Option<String>,
    pub adopt_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extensions: Option<SessionExtensions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_config_preferences: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_fork: Option<Box<NativeFork>>,
}

/// A first worker copies this thread of the same account and Machine, up to
/// the named answer.
#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct NativeFork {
    pub agent_session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Default, Debug)]
#[serde(deny_unknown_fields)]
pub struct SessionExtensions {
    pub schema: u16,
    pub memory_tools: bool,
    pub memory_recall: bool,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct TurnUsage {
    pub total_tokens: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_input_tokens: Option<u64>,
    pub uncached_input_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct AccountBusy {
    pub provider: String,
    pub account_id: ProviderAccountId,
    pub holder_kind: HolderKind,
    pub operation_id: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum HolderKind {
    Worker,
    Usage,
    Login,
    Logout,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct TraceContext {
    pub traceparent: String,
    pub correlation_id: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Stage {
    ControllerDispatch,
    ControllerQueue,
    ControllerDelivery,
    MachineDispatch,
    WorkerQueue,
    WorkerPrompt,
    WorkerFirstOutput,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Outcome {
    Ok,
    Error,
    Cancelled,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct TraceCarrier {
    pub context: TraceContext,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_dispatch: Option<SpanRecord>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct SpanRecord {
    pub context: TraceContext,
    pub parent_span_id: String,
    pub stage: Stage,
    pub started_ns: u64,
    pub duration_ns: u64,
    pub outcome: Outcome,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
#[allow(clippy::large_enum_variant)]
pub enum CoreCommand {
    WrapUpHint {
        session_id: String,
        target: DeliveryTarget,
    },
    BtwAsk {
        session_id: String,
        command_id: String,
        worker_epoch: String,
        request_id: String,
        conversation_id: String,
        question: String,
        history: Vec<SideExchange>,
    },
    BtwCancel {
        session_id: String,
        command_id: String,
        worker_epoch: String,
        request_id: String,
        conversation_id: String,
    },
    BtwDiscard {
        session_id: String,
        command_id: String,
        worker_epoch: String,
        conversation_id: String,
    },
    CancelAcpTerminal {
        session_id: String,
        command_id: String,
        target: TerminalTarget,
    },
    CancelSubagent {
        session_id: String,
        command_id: String,
        subagent_session_id: String,
    },
    Steer {
        session_id: String,
        command_id: String,
        worker_epoch: String,
        turn_id: String,
        content: Vec<serde_json::Value>,
        cmid: String,
        #[serde(default)]
        next_checkpoint: bool,
    },
    EnsureSession {
        session: StartSession,
    },
    // Protocol 81, runtime_wire.rs at 68e580ad7ad79c634f211474a3e522253b27a265.
    SetConfigOption {
        session_id: String,
        command_id: String,
        config_id: String,
        value: serde_json::Value,
    },
    StopSession {
        session_id: String,
        command_id: String,
    },
    DrainCrashedWorker {
        session_id: String,
        command_id: String,
        worker_epoch: String,
        #[serde(default)]
        acknowledged_uncertain_sequence: u64,
    },
    HibernateSession {
        /// Exact worker cursor and stale requests covered by numbered turn ends.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ended_questions: Option<(u64, Vec<String>)>,
        session_id: String,
        command_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_worker_epoch: Option<String>,
    },
    Prompt {
        session_id: String,
        command_id: String,
        turn_id: String,
        content: Vec<serde_json::Value>,
        cmid: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trace: Option<TraceCarrier>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        echo_artifacts: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        observe_subagents: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_worker_epoch: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        acknowledged_uncertain_sequence: Option<u64>,
    },
    CancelTurn {
        session_id: String,
        command_id: String,
        target: DeliveryTarget,
        cmid: String,
    },
    Permission {
        session_id: String,
        command_id: String,
        request_id: String,
        option_id: Option<String>,
    },
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case", deny_unknown_fields)]
pub enum RuntimeEvent {
    TurnStarted {
        turn_id: String,
        command_id: String,
    },
    Update {
        update: serde_json::Value,
        cmid: Option<String>,
    },
    ConfigOptions {
        options: serde_json::Value,
    },
    ContextUsage {
        used: u64,
        size: u64,
        #[serde(default)]
        raw: serde_json::Value,
        #[serde(default)]
        observed_at_ms: i64,
    },
    ScheduleWakeup {
        delay_seconds: i64,
        prompt: String,
    },
    PermissionRequest {
        request_id: String,
        tool_call: serde_json::Value,
        options: serde_json::Value,
    },
    PermissionResolved {
        request_id: String,
        option_id: Option<String>,
    },
    TurnEnded {
        turn_id: String,
        stop_reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<TurnUsage>,
    },
    UndeliveredPrompt {
        command_id: String,
        cmid: Option<String>,
        content: Vec<serde_json::Value>,
        error: String,
    },
    CommandRejected {
        command_id: String,
        message: String,
    },
    Error {
        message: String,
    },
    Ready {
        agent_session_id: Option<String>,
    },
    Status {
        state: WorkerState,
        detail: Option<String>,
    },
    AgentSessionId {
        agent_session_id: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        materialized: bool,
    },
    /// Only for authenticated receipt. Never evidence of a worker transition.
    #[serde(skip)]
    Malformed,
    /// An unused event with its exact enclosing text for private retention.
    #[serde(skip)]
    Unknown {
        kind: String,
        raw: String,
    },
    // Only a tag that serde does not recognize reaches the second pass.
    // Invalid fields on a recognized tag must still fail.
    #[doc(hidden)]
    #[serde(other, skip_serializing)]
    Unrecognized,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
#[allow(clippy::large_enum_variant)]
pub enum Frame {
    BtwEvent {
        session_id: String,
        worker_epoch: String,
        request_id: String,
        conversation_id: String,
        event: SideEvent,
    },
    Hello {
        role: PeerRole,
        min_protocol: u16,
        max_protocol: u16,
        build: String,
        session_id: Option<String>,
        worker_epoch: Option<String>,
        generation: Option<String>,
        executable: Option<String>,
        fallback_for: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outer_machine_protocol: Option<u16>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        post_edit_http: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        accepted_crashed_drain: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        reports_worker_pins: bool,
    },
    Welcome {
        protocol: u16,
        controller_epoch: u64,
        workers: Vec<WorkerSnapshot>,
    },
    Reject {
        reason: String,
    },
    Heartbeat {},
    CoreCommand {
        command: CoreCommand,
    },
    WorkerEvent {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_no: Option<u32>,
        session_id: String,
        worker_epoch: String,
        runtime_seq: u64,
        event: RuntimeEvent,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        diagnostics: Vec<SpanRecord>,
    },
    CommandAck {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        busy: Option<AccountBusy>,
        session_id: String,
        command_id: String,
        accepted: bool,
        reason: Option<String>,
    },
    CrashedWorkerDrained {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_no: Option<u32>,
        session_id: String,
        worker_epoch: String,
    },
    Snapshot {
        worker: Box<WorkerSnapshot>,
    },
    Ack {
        session_id: String,
        worker_epoch: String,
        runtime_seq: u64,
    },
    Replay {
        session_id: String,
        worker_epoch: String,
        after_runtime_seq: u64,
    },
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case")]
pub enum PeerRole {
    Core,
}

impl std::fmt::Debug for RuntimeEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RuntimeEvent(..)")
    }
}

#[test]
fn colocated_launch_preserves_the_machine_attestation() {
    let mut launch = serde_json::to_value(StartSession::default()).unwrap();
    launch["execution_binding"] = serde_json::json!({
        "schema":1,"phase":"colocated_v1",
        "pending":{"schema":1,"phase":"colocated_pending_v1","preparation_id":"prep",
            "machine_id":"worker","workspace_id":"project","session_id":"n-test",
            "source_path":"/src","account_id":"00000000-0000-4000-8000-000000000001"},
        "workspace":{"id":"project","worktree_id":"n-test","source_path":"/src","cwd":"/trees/n-test"},
        "worktree_incarnation":"first"
    });
    let decoded = serde_json::from_value::<StartSession>(launch.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), launch);
    launch["execution_binding"]["mode"] = "in_place_non_git".into();
    assert!(serde_json::from_value::<StartSession>(launch).is_err());
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct TerminalTarget {
    pub worker_epoch: String,
    pub owner: String,
    pub terminal_id: String,
    pub assignment_generation: u64,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
pub struct SideExchange {
    pub question: String,
    pub answer: String,
}
#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SideEvent {
    Started,
    Status { status: String },
    Delta { text: String },
    Completed { answer: String, synthetic: bool },
    Cancelled,
    Error { message: String },
}

/// Wire subset of the signed executor profile understood by the Machine.
#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct DelegationLaunch {
    pub profile: ExecutorProfile,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex: Option<ExecutorConfig>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case")]
pub enum ExecutorProfile {
    ExecutorV1,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug, Default)]
#[serde(deny_unknown_fields)]
pub struct ExecutorConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast_mode: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<ServiceTier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_recall: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_search: Option<WebSearch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal_token_budget: Option<u64>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case")]
pub enum ServiceTier {
    Default,
    Fast,
    Flex,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case")]
pub enum WebSearch {
    Disabled,
    Cached,
    Live,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DelegationGoal {
    pub objective: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_budget: Option<u64>,
}
