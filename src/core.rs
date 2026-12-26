//! Normalized session model + the in-memory `Hub` (design §5/§6).
//!
//! cowboy is the **single source of truth**: it assigns a monotonic `seq` per
//! session so ordering is global and unambiguous, keeps the per-session event
//! log, and fans every event out to all connected WebSocket clients equally.
//!
//! **Normalization shortcut.** ACP *is* the provider-agnostic model, and the
//! `agent-client-protocol` types are already `Serialize`. So rather than
//! re-modelling every variant, a passed-through agent update is carried as the
//! serialized `SessionUpdate` JSON ([`Event::Update`]); only the cowboy-specific
//! events (permission lifecycle, process lifecycle) get their own variants.

use parking_lot::Mutex;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, mpsc};

use crate::persistence::EventReducer;
use crate::runtime_wire::{WorkerSnapshot, WorkerState};
use matrix_store::transcript::projection as transcript_projection;

pub mod activity_preview;
mod code_scope;
mod colocated_publication;
mod context_rollover;
mod dispatch_wait;
use context_rollover::BoundaryEvents as _;
pub use dispatch_wait::MACHINE_CONNECTION_WAIT;
mod experiments;
mod mcp_launch;
mod review_defaults;
mod rule_inputs;
pub mod wait_reason;
pub use review_defaults::LanguageServerTrust;
use rule_inputs::{rule_now, rule_status};
mod btw;
pub mod session_continuation;
mod session_fork;
mod session_ids;
mod session_lineage;
mod session_parent;
pub use session_fork::{FORK_ORIGIN_UPDATE, ForkPoint, ForkRecord, ForkState};
pub use session_lineage::{AuthParentEntry, AuthParentStatus, LineageCaptureGuard};
pub use session_parent::SessionPublication;
mod hub_actor_evidence;
mod hub_actor_prompt;
mod hub_actor_sessions;
mod hub_config;
pub mod settings;
pub use crate::matrix_session_rules::configuration::accepts as config_option_accepts;
use crate::matrix_session_rules::configuration::reconcile as reconcile_config_preferences;
pub use hub_actor_evidence::{ActorEvidence, prompt_kind};
pub use hub_actor_prompt::{
    ATTEMPT_TAKEN, ActorPrompt, ActorPromptEnd, ActorPromptWait, Of, attempt_cmid, is_attempt_cmid,
};
pub use hub_actor_sessions::{
    ACTOR_REFUSAL, ActorFacts, ActorReport, ActorRow, ActorRows, ActorView, ActorWay, Late,
    SessionMark, WorkOwner,
};
pub use hub_wakeup::WORKERS_BACK_MS;
mod hub_dispatch_origin;
pub use hub_dispatch_origin::RetainedOwnerPrompts;
mod hub_in_flight;
pub use hub_in_flight::{PendingPromptSalvage, PromptSalvageRequest, UndeliveredPromptSalvage};
mod hub_subagents;
mod hub_wakeup;
mod hub_wrap_up;
use crate::matrix_session_rules::configuration::Previews as ConfigPreviews;
use crate::matrix_session_rules::{Rules as _, flight, stop};
pub use hub_config::ConfigOptionFilter;
use hub_provider_pins::unresolved_crash_detail_for_session;
pub use hub_wrap_up::{
    DraftWrapUpOutcome, FrontSubmitOutcome, QueuedWrapUpOutcome, WrapUpFollowUp,
};
mod hub_events;
pub use hub_events::FanoutFrame;
pub use hub_queue::{
    AutomationDispatchToken, DraftTransferReservation, InFlightDispatchCmidGuard,
    PendingDraftTransferCommit, PendingRecoveryActivationCommit, PromptAdmission,
    RecoveryActivationCommitStep, RecoveryActivationReservation, RecoveryReserveErr, signed_in,
};
mod hub_managed_calls;
pub use hub_managed_calls::{
    NoticeClaimGuard, NoticeRequeueRequest, OwnerNoticeWithdrawalOp, OwnerQueueMutation,
    PendingNoticeWithdrawal, PendingRecoveryPark, PendingUndeliveredRequeue, RetainedLogScan,
    StoreAckRx, StoreAckSink, UndeliveredRequeue,
};
mod hub_peer_notice;
pub use hub_peer_notice::PromptProgress;
mod hub_provider_pins;
pub(crate) use hub_provider_pins::{
    CommitReconcile, PrepareProviderReloadRollback, PreparedProviderReloadRollback,
    ReloadCommitOutcome, StopAttemptOutcome, UncertainRollbackReconcile,
};
mod hub_queue;
pub use context_rollover::{KeepaliveInactiveProof, status_allows_sleep};
pub use hub_queue::{
    Asked, HELD_SEND_CLOCK_SKEW_MS, HELD_SEND_REPLAY_HORIZON_MS, HoldOutcome,
    MAX_HELD_COMMAND_BYTES, PAUSE_NEEDS_A_PERSON, PROMPT_CANCEL_UNCERTAIN, PROMPT_CANCELLED, Retry,
    SteerSource, SteerSourceKind, TARGET_RETRY_FIELD, TARGET_WAIT_REASON, next_wait,
    wait_awaits_target,
};
mod hub_superagent;
mod hub_sync;
mod mobile_review;
mod moved_output;
mod output_handover;
mod output_pause;
mod stored_queue;
use mobile_review::*;
pub use output_handover::{Aside, AsideReport, Keeper, OpenRows};
pub use output_pause::{OUTPUT_LOST, OUTPUT_NOT_REPEATED, OUTPUT_NOT_STORED};
pub(crate) use output_pause::{Offer, Worker as OutputWorker};
pub use stored_queue::{NOT_STORED, SaveTicket};
mod session_attention;
mod session_residency;
pub use {session_attention::SessionAttention, session_residency::ColdRestoreProjection};
mod clear_conversation;
mod lost_execution;
mod lost_handoffs;
pub use lost_handoffs::{HandoffOwner, LostHandoff};
mod owner_turn_loss;
mod runtime_epoch_fence;
mod session_agent_advance;
mod session_broadcast;
mod session_leaving;
pub use clear_conversation::{ClearCommit, ClearEpoch};
pub use session_leaving::{Leaving, Returning};
pub use {runtime_epoch_fence::RuntimeEpoch, session_agent_advance::ExecutionMaintenanceGuard};
mod runtime_reconciliation;
mod session_trash;
mod startup_failure;
mod unread_history;
pub use startup_failure::StartupFailureCleanup;
pub use unread_history::HISTORY_UNAVAILABLE;
mod session_triggers;
mod worker_background;
pub use code_scope::{CodeReadScope, SessionCodeScope};
pub use session_trash::{TRASHED_SESSION_REFUSAL, Trashed};
mod product_permissions;
mod prompts_held;
pub use product_permissions::ProductPermissionObservation;
mod persistence_queue;
pub use persistence_queue::NORMAL_BYTES as STORE_BATCH_MAX_BYTES;
pub use persistence_queue::{PersistenceHealth, StoreAdmission, StoreReceiver, StoreSink};

/// How many recent events a fresh client gets over WS (the live tail). Older
/// history is paged in over HTTP. Sized to comfortably fill a few phone screens.
pub const SNAPSHOT_TAIL: usize = 200;
/// Maximum serialized event payload sent for one session during WebSocket
/// bootstrap. A few tool-heavy sessions can otherwise make every mobile
/// reconnect replay several megabytes before live fan-out starts. Older events
/// remain available through cursor-based HTTP history.
pub const SNAPSHOT_MAX_BYTES: usize = 128 * 1024;
/// Idle sessions keep a smaller replay tail. Opening one pages older rows
/// through `/api/history`; a busy turn keeps the full 1 MiB so the focused
/// transcript does not stall mid-stream.
pub const HOT_TAIL_IDLE_MAX_BYTES: usize = 512 * 1024;
const BROADCAST_CAPACITY: usize = 1_024;
/// Event-count ceiling for the cursor-based HTTP history route. The byte budget
/// above is the primary bound; this limits render work for many tiny events.
pub const HISTORY_PAGE: usize = 64;

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub fn hot_tail_budget_bytes(status: Status) -> usize {
    match status {
        Status::Busy => HOT_TAIL_MAX_BYTES,
        _ => HOT_TAIL_IDLE_MAX_BYTES,
    }
}

use hub_events::{is_turn_end, is_user_message_chunk};
/// A typed refusal ends a turn, but leaves the native worker available. This
/// controller-owned detail holds queued work through idle snapshots without
/// inferring a refusal from ordinary assistant prose.
pub const MODEL_REFUSAL_DETAIL: &str = "The model declined this request. Review its message before editing the request, changing models, or starting a new session. Queued messages require an explicit send.";

/// Whether the current native-agent context has received a user turn.
///
/// Codex allocates a thread id at `session/new` but does not create a resumable
/// rollout until the first user turn. Stop at the latest clear marker so an old
/// conversation cannot make a newly-cleared, still-empty context look durable.
/// If the hot tail begins after both markers, conservatively preserve the id.
fn current_context_has_user_message(session: &Session) -> bool {
    if let Some(proven) = session.restored_context_has_user_message {
        return proven;
    }
    for envelope in session.log.iter().rev() {
        if is_user_message_chunk(envelope) {
            return true;
        }
        if matches!(&envelope.event, Event::Update { update } if session_fork::is_fork_origin(update))
        {
            // A forked native thread holds the copied conversation.
            return true;
        }
        if crate::context_rollover::is_context_boundary(envelope) {
            return matches!(&envelope.event, Event::Update { update } if crate::context_rollover::resumes_native(update));
        }
    }
    !session.reached_start
}

/// Whether the session may move to another Provider version: its current
/// context holds a saved native session to resume, or nothing to lose (never
/// prompted, or cleared), so the next turn starts a fresh native session on
/// either release.
fn provider_version_portable(session: &Session) -> bool {
    !current_context_has_user_message(session) || session.meta.agent_session_id.is_some()
}

fn is_human_question_chunk(envelope: &Envelope) -> bool {
    matches!(
        &envelope.event,
        Event::Update { update }
            if update.get("sessionUpdate").and_then(serde_json::Value::as_str)
                == Some("user_message_chunk")
                && crate::prompt_origin::is_human_prompt_update(update)
                && !matches!(
                    update.pointer("/content/text").and_then(serde_json::Value::as_str)
                        .map(str::trim),
                    Some("/compact" | "/compress")
                )
    )
}

fn question_chunk_text(envelope: &Envelope) -> &str {
    match &envelope.event {
        Event::Update { update } => update
            .pointer("/content/text")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(""),
        _ => "",
    }
}

#[cfg(test)]
mod question_summary_title_tests;

pub use crate::agent_model::{Event, Status};
// Plain session model items live in crate::model; these paths stay for
// existing callers.
use crate::agent_model::SCHED_PREFIX;
pub use crate::model::{
    Delivery, DraftSchedule, Envelope, ExplicitSend, HISTORY_MAX_BYTES, HOT_TAIL,
    HOT_TAIL_MAX_BYTES, NON_ACTIVITY_SESSION_UPDATES_SQL, ProviderUpdate, ProviderUpdateAvailable,
    ProviderUpdateOffer, QuestionPageSummary, QueuedMessage, SessionMeta, SessionOrigin,
    SessionParentRelation, TriggerSessionMeta, bound_history_page, counts_as_activity,
    estimated_envelope_bytes, merge_session_order, question_summary_title, settings_keys,
};
#[cfg(test)]
pub(crate) use crate::model::{HOT_TAIL_TRIM_BATCH, NON_ACTIVITY_SESSION_UPDATES};
pub(crate) use crate::model::{estimated_json_bytes, trim_hot_log};
pub use crate::persistence::bound_restored_hot_log;

/// Client message id prefix reserved for Controller-owned managed call turns.
pub const MANAGED_CALL_CMID_PREFIX: &str = "managed-call:";

/// One managed child turn as observed in the Hub's hot log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedTurn {
    /// The prompt is queued, in flight or already echoed into the transcript.
    pub prompted: bool,
    pub stop_reason: Option<String>,
    pub final_text: String,
    pub generated_images: Vec<serde_json::Value>,
    pub usage: Option<crate::agent_model::TurnUsage>,
    pub status: Status,
}

/// The LAST user prompt in a session's log, rebuilt for a retry.
#[derive(Debug, Default, PartialEq, Eq)]
struct LastUserPrompt {
    /// Concatenated text of the prompt's text blocks.
    text: String,
    /// The complete block list when the prompt carried anything other than
    /// text (images, resources); empty for a text-only prompt, exactly like a
    /// plain text send.
    content: Vec<serde_json::Value>,
    /// The originating client's cmid when the echo still carries it (live
    /// envelopes only; the tag is not persisted).
    cmid: Option<String>,
}

/// Rebuild the LAST user prompt in a session's log — the turn cut off by a
/// crash or restart — from its `user_message_chunk` group. The ACP worker echoes
/// one chunk per content block, so the group is the maximal run of consecutive
/// user chunks ending at the last one. Degrades to empty values.
fn last_user_prompt(
    log: &[Envelope],
    delivery: Option<&crate::sol_delegation_delivery::DeliveryState>,
) -> LastUserPrompt {
    let user_block = |env: &Envelope| -> Option<serde_json::Value> {
        let Event::Update { update } = &env.event else {
            return None;
        };
        (update
            .get("sessionUpdate")
            .and_then(serde_json::Value::as_str)
            == Some("user_message_chunk"))
        .then(|| {
            update
                .get("content")
                .cloned()
                .unwrap_or(serde_json::Value::Null)
        })
    };
    let Some(last) = log.iter().rposition(|env| user_block(env).is_some()) else {
        return LastUserPrompt::default();
    };
    let start = log[..last]
        .iter()
        .rposition(|env| user_block(env).is_none())
        .map_or(0, |index| index + 1);
    let cmid = log[start..=last].iter().find_map(|env| env.cmid.clone());
    let mut blocks: Vec<serde_json::Value> = log[start..=last]
        .iter()
        .filter_map(user_block)
        .filter(|block| !crate::context_rollover::is_renewal_block(block))
        .collect();
    if let Some(delivery) =
        delivery.filter(|delivery| delivery.claim_for(cmid.as_deref()).is_some())
    {
        crate::sol_delegation_delivery::strip_claimed(&mut blocks, delivery);
    }
    let text: String = blocks
        .iter()
        .filter_map(|block| block.get("text").and_then(serde_json::Value::as_str))
        .collect();
    let text_only = blocks.iter().all(|block| {
        block
            .get("type")
            .and_then(serde_json::Value::as_str)
            .is_none_or(|kind| kind == "text")
    });
    LastUserPrompt {
        text,
        content: if text_only { Vec::new() } else { blocks },
        cmid,
    }
}

/// `(type, mimeType)` of every block that is not text: the identity of an
/// attachment-only prompt, whose text is empty and whose image bytes may live
/// inline in one copy and behind an artifact URL in another.
fn attachment_signature(content: &[serde_json::Value]) -> Vec<(String, String)> {
    content
        .iter()
        .filter(|block| {
            block
                .get("type")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|kind| kind != "text")
        })
        .map(|block| {
            let field = |name: &str| {
                block
                    .get(name)
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            };
            (field("type"), field("mimeType"))
        })
        .collect()
}

/// Controller-verified proof that one named session's login stays valid on
/// another release: the target's signed authentication is identical to the
/// release the login signed in under (`provider_account::native_release_compatible`),
/// exactly as new-session admission carries a login over. It binds the
/// session, its login generation and the exact target release. Runtime
/// admission (Store and Machine) still rechecks the login before any launch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedReleaseCarry {
    pub session_id: String,
    pub auth_generation: u64,
    pub version: String,
    pub digest: String,
}

fn configuration_behavior(
    provider: &str,
    behavior: Option<&cowboy_provider_sdk::ProviderBehaviorContract>,
) -> cowboy_provider_sdk::ConfigurationBehavior {
    behavior.map_or_else(
        || crate::provider::legacy_behavior(provider).configuration,
        |behavior| behavior.configuration.clone(),
    )
}

fn default_config_preferences(
    provider: &str,
    behavior: Option<&cowboy_provider_sdk::ProviderBehaviorContract>,
) -> serde_json::Value {
    let defaults = behavior.map_or_else(
        || crate::provider::legacy_behavior(provider).default_preferences,
        |behavior| behavior.default_preferences.clone(),
    );
    let mut value = serde_json::to_value(defaults).unwrap_or_else(|_| serde_json::json!({}));
    crate::managed_config::strip_opt_in_defaults(&mut value);
    value
}

/// Immutable attributes assigned when a Cowboy session is registered.
#[derive(Clone)]
pub struct SessionRegistration {
    pub id: String,
    pub provider: String,
    pub provider_account_id: crate::provider_account::ProviderAccountId,
    pub provider_version: String,
    pub provider_generation_digest: String,
    pub provider_auth_generation: Option<u64>,
    pub provider_behavior: Option<cowboy_provider_sdk::ProviderBehaviorContract>,
    pub machine_id: String,
    pub workspace_id: Option<String>,
    pub workspace_name: Option<String>,
    pub workspace_source_path: Option<String>,
    pub execution_binding: Option<crate::execution_environment::ExecutionBinding>,
    pub cwd: String,
    pub title: String,
    pub origin: SessionOrigin,
    pub system: bool,
    pub owner_user_id: Option<String>,
    pub owner_username: Option<String>,
}

/// How many prompts are on their way to their runtime at once.
pub const MAX_DISPATCHES: usize = 32;

/// A request from the Hub to the background dispatcher task (in `crate::server`)
/// to actually send a queued prompt to its agent. The Hub owns the queue +
/// serialization state but cannot call the `Supervisor` (which holds the Hub),
/// so the drain decision happens under the Hub lock and the resulting dispatch
/// is handed off over this channel — breaking the Hub→Supervisor cycle.
#[derive(Debug, Clone)]
pub struct DispatchReq {
    /// Held across the channel and async preflight until runtime handoff.
    pub ownership: std::sync::Arc<DispatchOwnership>,
    pub session_id: String,
    pub text: String,
    pub content: Vec<serde_json::Value>,
    /// cmid of the originating submit (chat send) — carried so the agent's
    /// user-message echo can be tagged for optimistic reconcile. None for a
    /// drained queue item (its optimistic row already reconciled via `queues`).
    pub cmid: Option<String>,
    /// A user-requested send (chat submit, send now, force push).
    pub explicit: bool,
    /// Stored content origin (last content writer), preserved across requeue.
    pub origin: Option<crate::prompt_origin::DeliveryOrigin>,
    /// Initiating authority that admitted/triggered the send, preserved across requeue.
    pub initiator: Option<crate::prompt_origin::DeliveryOrigin>,
    /// Computed authoritative dispatch origin for this send.
    pub dispatch_origin: crate::prompt_origin::DeliveryOrigin,
    /// Authoritative trigger recorded in `prompt_dispatches`.
    pub trigger: crate::prompt_origin::DeliveryOrigin,
}

pub struct DispatchOwnership {
    hub: std::sync::Weak<HubInner>,
    session: String,
    epoch: u64,
    supervision: Option<crate::superagent::DispatchContext>,
}

impl std::fmt::Debug for DispatchOwnership {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DispatchOwnership")
            .field("session", &self.session)
            .field("epoch", &self.epoch)
            .finish_non_exhaustive()
    }
}

impl DispatchOwnership {
    fn new(hub: &Hub, session: &str, epoch: u64) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            hub: std::sync::Arc::downgrade(&hub.inner),
            session: session.into(),
            epoch,
            supervision: None,
        })
    }
}

impl Drop for DispatchOwnership {
    fn drop(&mut self) {
        if let Some(hub) = self.hub.upgrade()
            && let Some(session) = hub.sessions.lock().get_mut(&self.session)
        {
            Hub::settle_flight(session, flight::Command::HandedOver { epoch: self.epoch });
        }
    }
}

/// One session's full persisted state, handed to
/// [`Hub::restore_reconciling_runtime`] at startup.
pub struct RestoredSession {
    pub meta: SessionMeta,
    pub log: Vec<Envelope>,
    pub event_count: u64,
    pub reached_start: bool,
    pub next_seq: u64,
    pub queue: Vec<QueuedMessage>,
    pub drafts: Vec<QueuedMessage>,
    /// Latest agent-advertised config options, retained so a new device can
    /// render the session controls before its worker is warm.
    pub config_options: Option<serde_json::Value>,
    /// User-selected values that the service must re-apply when the worker is
    /// recreated. Defaults are seeded for newly-created OpenAI sessions.
    pub config_preferences: serde_json::Value,
    pub mobile_review_state: serde_json::Value,
    /// Explicit sidebar folder placement (`sessions.folder_id`).
    pub folder_id: Option<String>,
    /// Wall-clock epoch ms of the newest durable event that counts as
    /// activity, so idle-based policies keep measuring across restarts.
    pub last_event_at_ms: Option<i64>,
}

/// The owner turn a restored log shows. A send cut by the restored tail's
/// start began on an older event: leave it to durable history rather than
/// anchor the fragment.
fn restored_owner_turn(log: &[Envelope], reached_start: bool) -> Option<u64> {
    crate::prompt_origin::newest_owner_turn(log)
        .filter(|seq| reached_start || log.first().is_none_or(|first| first.seq != *seq))
}

impl Hub {
    /// A restored session's delivery hold, from its setting.
    fn restored_delivery_hold(&self, id: &str) -> Option<String> {
        self.setting(&format!(
            "{}{id}",
            settings_keys::SESSION_DELIVERY_HOLD_PREFIX
        ))
        .and_then(|value| value.as_str().map(str::to_owned))
    }
}

/// When a restored session was last active, from its newest durable event.
/// Without a record (or with a clock in the future) it counts as just active,
/// the conservative choice for every idle-based policy.
fn restored_last_activity(last_event_at_ms: Option<i64>, now_ms: i64) -> std::time::Instant {
    let now = std::time::Instant::now();
    last_event_at_ms
        .and_then(|at| u64::try_from(now_ms.saturating_sub(at)).ok())
        .and_then(|idle| now.checked_sub(std::time::Duration::from_millis(idle)))
        .unwrap_or(now)
}

/// Per-session info for the UI's session-info dialog — the metadata plus the
/// live in-memory counts (event log length + staged queue/drafts sizes).
#[derive(Debug, Clone, Serialize)]
pub struct SessionInfo {
    #[serde(flatten)]
    pub meta: SessionMeta,
    pub event_count: u64,
    pub queue_count: usize,
    pub drafts_count: usize,
}

/// Per-session state: metadata + the seq-ordered event log.
struct Session {
    worker_background: worker_background::WorkerBackground,
    trash_pending: bool,
    /// Monotonic proof that no turn has begun in this session lifetime.
    startup_history_only: bool,
    pending_actions: crate::matrix_session_rules::attention::State,
    meta: SessionMeta,
    usage_evidence: Option<context_rollover::UsageEvidence>,
    compaction_usage: context_rollover::CompactionUsage,
    history_boundary: context_rollover::HistoryBoundary,
    // A Controller-local observation lifetime, not the native worker lifetime.
    code_incarnation: code_scope::CodeIncarnation,
    /// The durable Session lineage the owning Machine last reported. `None`
    /// means that Machine reports none (no admitted writer, an older release, a
    /// local runtime), in which case only the process-local observation lifetime
    /// above fences this Session. Learned from snapshots, never constructed here.
    machine_lineage: Option<String>,
    runtime_epochs: runtime_epoch_fence::EpochFence,
    /// A user Clear is committing: queued prompts wait and Steer is refused.
    clear_pending: bool,
    exit_flags: stop::State,
    active_turn_id: Option<String>,
    /// Active fork/handoff captures pinning this session against concurrent Clear.
    lineage_pins: usize,
    /// Lowest event seq whose `AppendEvent` was rejected by the store queue
    /// since the last Clear (prevents freezing a lineage prefix over lost rows).
    unpersisted_min_seq: Option<u64>,
    /// True while Cancel Switch is atomically committing queue removal, receipt,
    /// and lineage deletion so the dispatcher cannot start the prompt meanwhile.
    handoff_fences: session_continuation::HandoffFences,
    /// True while a native fork destination is still in `ForkState::Staging`.
    native_fork_staging: bool,
    /// Hot event tail when persistence is enabled; the full log in memory-only
    /// development mode.
    log: Vec<Envelope>,
    /// Present until a restored cold tail has been installed under the Hub lock.
    cold_tail: Option<session_residency::ColdTail>,
    /// Held because its history cannot be read; see [`unread_history`].
    history_unavailable: bool,
    /// Held because its output is not stored; see [`output_pause`].
    output_pause: Option<&'static str>,
    provider_auth_recovery_attempt: Option<(u64, u64)>,
    restored_context_has_user_message: Option<bool>,
    /// Soft heap estimate for `log`, maintained alongside canonical upserts so
    /// large tool payloads are bounded without serializing every text chunk.
    log_bytes: usize,
    event_count: u64,
    reached_start: bool,
    next_seq: u64,
    /// Sequence of the event that began the session's latest owner turn
    /// ([`crate::prompt_origin::newest_owner_turn`]). Unlike `log` it survives
    /// trimming and a cleared transcript, so a call budget never loses its
    /// turn to eviction. `None` until a person prompts it in this lifetime.
    owner_turn_seq: Option<u64>,
    /// Durable history was read to its start and holds no owner turn.
    owner_turn_absent: bool,
    /// When the session last showed activity (see [`counts_as_activity`]).
    /// Monotonic; a restart restores it from the newest such durable event,
    /// so idle-based policies do not restart their wait on every deploy.
    last_activity: std::time::Instant,
    last_model_activity: Option<std::time::Instant>,
    /// Last seen agent-advertised config options (raw ACP
    /// `configOptions` array — see acp.rs intercept). `None` until the agent
    /// fires its first `config_option_update` notification. Re-sent to every
    /// new client on connect so the composer dropdowns populate from a fresh
    /// reload.
    config_options: Option<serde_json::Value>,
    /// Display-only option previews; never persisted or treated as an agent
    /// acknowledgement.
    config_previews: ConfigPreviews,
    /// Session-owned config values. This is deliberately separate from the
    /// latest agent snapshot: an agent's startup defaults must not erase a
    /// user's choice before the service has re-applied it.
    config_preferences: serde_json::Value,
    /// Prompts waiting for the current turn to finish, in send order. Drained
    /// one-at-a-time on each turn-end (see `Hub::try_drain`).
    queue: Vec<QueuedMessage>,
    /// Parked messages the user composed but hasn't committed to send.
    drafts: Vec<QueuedMessage>,
    /// The queued-message id currently held open for editing, if any. A held
    /// head pauses the whole queue drain (the user is editing "don't send this
    /// or the ones behind it"). GLOBAL across terminals; cleared when the editing
    /// client releases or after a disconnected client's bounded reconnect
    /// grace. One hold per session (matches the original single client-side
    /// `editingHold` model).
    editing: Option<String>,
    editing_token: Option<String>,
    editing_epoch: u64,
    active_turn_compacting: bool,
    /// Scheduled drafts whose fire timer elapsed while held open for editing.
    deferred_scheduled_drafts: Vec<String>,
    steer_reservations: HashMap<String, hub_queue::SteerReservation>,
    /// True while a queue-dispatched prompt of ours is in flight but the session
    /// hasn't yet flipped back to idle. Guards the dispatch-before-`Busy` window
    /// so a same-tick re-drain can't double-send and overlap turns. Cleared once
    /// per completed turn or on death (see `complete_turn` / `set_status`).
    in_flight: bool,
    /// Monotonic identity for the current in-flight dispatch guard. Runtime
    /// reconciliation captures this before applying an idle lifecycle edge so
    /// it cannot clear a newer guard created while that edge drains the queue.
    in_flight_epoch: u64,
    /// A durable interrupt/send admission owns automatic queue dispatch until
    /// its outcome is known. Unknown effects survive restart without replay.
    delivery_hold: Option<String>,
    /// The pause ends only when a person says so. Then `meta.paused` is set.
    pause_needs_person: bool,
    /// Held-send receipts and wait flags beside the rows' explicit intents
    /// (see [`QueuedMessage::explicit`]).
    explicit: hub_queue::ExplicitIntent,
    /// A channel/preflight-owned prompt has not reached its runtime yet.
    dispatch_pending: Option<u64>,
    /// Popped queue head retained in durable `sessions.queue` until the atomic
    /// `(sessions.queue, settings[session_in_flight_prompts:<sid>])` handoff
    /// transaction commits before wire transmission (R5-H2).
    durable_handoff_head: Option<(u64, QueuedMessage)>,
    /// Client message ids of prompts this Hub recently handed to a worker. A
    /// reconnecting client resends every unconfirmed submit; between the dispatch
    /// and the persisted user echo only this window knows the prompt already
    /// ran. Bounded; the echoed `cmid` in `log` covers the rest and survives a
    /// Controller restart.
    dispatched_cmids: VecDeque<flight::Dispatched>,
    dispatched_origins: HashMap<String, crate::prompt_origin::PromptDispatchRecord>,
    dispatched_origin_order: VecDeque<String>,
    /// See [`signed_in`].
    sent_by_hand: VecDeque<String>,
    /// Single-use pending worker echoes `(origin, expected_blocks)`.
    pending_echoes: HashMap<String, (crate::prompt_origin::DeliveryOrigin, usize)>,
    pending_echo_order: VecDeque<String>,
    /// The active, bounded dispatch echo (including its linked-context replay).
    active_echo: Option<transcript_projection::ActiveEcho>,
    restored_last_event_at_ms: Option<i64>,
    pending_retired_dispatches: Vec<String>,
    committed_parked_cmids: VecDeque<String>,
    reserved_recovery_cmids: HashSet<String>,
    in_flight_dispatch_cmids: HashSet<String>,
    activating_recovery_drafts: hub_queue::LockedDrafts,
    /// A worker reports the same completed turn through both `TurnEnded` and a
    /// trailing `Busy` -> `Running` lifecycle edge. The first edge may drain the
    /// next prompt before the second arrives. Latch that completion until the
    /// next authoritative `Busy` edge so the duplicate completion cannot clear
    /// the newly-created in-flight guard and dispatch a second queued prompt.
    turn_completion_latched: bool,
    /// Monotonic identity for the current lifecycle edge. Bumped only when the
    /// status actually changes, so duplicate worker snapshots do not disguise a
    /// stuck turn while a Busy -> Running -> Busy replacement invalidates every
    /// watchdog armed for the previous turn.
    lifecycle_epoch: u64,
    /// The Machine rejected the last launch because the pinned Provider
    /// generation has no directory there any more (retired under a surviving
    /// worker, or never installed). The Provider update pass moves the session
    /// to the installed release; nothing else can open it again. Transient.
    provider_generation_missing: bool,
    /// Mobile-only code-review workspace state. Desktop never consumes it.
    mobile_review: MobileReviewState,
    /// Monotonic `ScheduleWakeup` admission generation ([`hub_wakeup`]).
    wakeup_generation: u64,
    /// Pending `ScheduleWakeup` generation awaiting Store admission ACK.
    pending_wakeup_generation: Option<u64>,
    /// Last durably admitted wakeup `(generation, fire_at_ms, prompt)`.
    committed_wakeup: Option<(u64, i64, String)>,
}

fn latest_crash_detail_for_session(session: &Session) -> Option<&str> {
    if session.meta.status != Status::Crashed {
        return None;
    }
    let mut seen_detail_less_crash = false;
    for envelope in session.log.iter().rev() {
        let Event::Lifecycle { status, detail } = &envelope.event else {
            continue;
        };
        if *status != Status::Crashed {
            return None;
        }
        if detail.as_deref() == Some(hub_queue::HELD_DETAIL) {
            continue;
        }
        if let Some(detail) = detail.as_deref() {
            return (!seen_detail_less_crash
                || !matrix_store::account_controls::is_step_failure(detail))
            .then_some(detail);
        }
        seen_detail_less_crash = true;
    }
    None
}

/// A command sent by a client (Web UI, native shell, API / test harnesses)
/// to the daemon over the WebSocket. Tag is `type`, snake-cased.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Inbound {
    BtwAsk {
        session_id: String,
        request_id: String,
        conversation_id: String,
        question: String,
        #[serde(default)]
        history: Vec<crate::runtime_wire::BtwExchange>,
    },
    BtwCancel {
        session_id: String,
        request_id: String,
        conversation_id: String,
    },
    BtwDiscard {
        session_id: String,
        conversation_id: String,
    },
    /// Coarse, user-gesture-only browser activity used to slide the idle
    /// deadline. Heartbeats, agent output, and background refreshes never send it.
    AuthActivity,
    /// Foreground liveness check; never extends the user session idle deadline.
    ConnectionProbe {
        nonce: u64,
    },
    /// Start a new agent session.
    NewSession {
        provider: String,
        #[serde(default)]
        cwd: Option<String>,
    },
    /// Send a user turn to a session. Two shapes:
    ///
    /// - **Web UI** sends `text: "..."` (legacy text-only path; daemon wraps
    ///   it in a single ACP `Text` content block).
    /// - **API / direct callers** send `content: [...ACP ContentBlock JSON]` to
    ///   carry rich content (e.g. pasted images). When both are present,
    ///   `content` wins. At least one must be non-empty; otherwise the prompt is
    ///   dropped server-side with a warn log.
    Prompt {
        session_id: String,
        #[serde(default)]
        text: String,
        #[serde(default)]
        content: Vec<serde_json::Value>,
    },
    /// Cancel a session's current turn.
    Cancel {
        session_id: String,
    },
    /// Stop one ACP subagent of the session (its child session
    /// `subagent_session_id`) while the turn and other subagents continue.
    CancelSubagent {
        session_id: String,
        subagent_session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_target: Option<crate::store::subagents::SubagentStopTarget>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        operation_id: Option<String>,
    },
    WatchSessionTaskOutput {
        session_id: String,
        task_id: String,
    },
    /// Cancel a prompt submitted by an ACP bridge before it becomes the active
    /// turn. `cmid` is the bridge-generated correlation id. This deliberately
    /// removes only that queued prompt and never disturbs another surface's
    /// active turn.
    CancelSubmitted {
        session_id: String,
        cmid: String,
    },
    /// Answer a pending permission request.
    Permission {
        session_id: String,
        request_id: String,
        #[serde(default)]
        option_id: Option<String>,
    },
    /// Tear down a session: cancel any in-flight turn, drop the agent thread,
    /// remove the entry from the Hub, and broadcast the updated session list
    /// to every connected client (so other surfaces auto-clear).
    DeleteSession {
        session_id: String,
    },
    /// Move sessions and folders to Trash (`docs/sessions-folders.md#trash`).
    /// A folder takes everything filed in it. All-or-nothing: a working
    /// session refuses the whole request.
    TrashItems {
        #[serde(default)]
        session_ids: Vec<String>,
        #[serde(default)]
        folder_ids: Vec<String>,
    },
    /// Restore trashed sessions and folders to where they were.
    RestoreItems {
        #[serde(default)]
        session_ids: Vec<String>,
        #[serde(default)]
        folder_ids: Vec<String>,
    },
    /// Permanently delete trashed sessions and folders now, before their
    /// retention ends. Live items are refused; use `trash_items` first.
    PurgeItems {
        #[serde(default)]
        session_ids: Vec<String>,
        #[serde(default)]
        folder_ids: Vec<String>,
    },
    /// Rename a session — the user-customizable title shown in the `AppBar`
    /// and (post-rename) in the sidebar list. Empty title is rejected at
    /// the server before this point.
    RenameSession {
        session_id: String,
        title: String,
    },
    /// Compatibility tombstone for pre-removal Web clients. The command is
    /// accepted and ignored so a stale installed PWA cannot re-enable the retired
    /// behavior or surface a protocol error before it updates.
    SetSessionAutoResume {
        session_id: String,
        #[serde(default)]
        value: Option<bool>,
    },
    /// User toggle: manually pause/resume the queue drain. Holds the auto-drain
    /// without interrupting the running turn (see [`Hub::set_paused`]).
    SetPaused {
        session_id: String,
        paused: bool,
    },
    /// Compatibility tombstone for the retired synthetic continuation action.
    ResumeTurn {
        session_id: String,
    },
    /// Overlay action: retry an errored/crashed turn (re-run the last prompt).
    RetryTurn {
        session_id: String,
    },
    /// Compatibility tombstone for retired auto-resume settings.
    SetSetting {
        key: String,
        value: serde_json::Value,
    },
    /// Generic optimistic-sync mutation (Cowboy state-sync). The client applies
    /// it locally for an INSTANT update, then sends it here; the daemon (the
    /// arbiter) linearizes it per `state`, version-stamps, and broadcasts an
    /// [`Outbound::SyncPatch`] every terminal folds. `id` is the client-minted
    /// mutation id (the `cmid` generator) — it makes a retry idempotent (the
    /// arbiter dedupes on it). `state` selects the synced value (`"title"`,
    /// `"order"`, …); `name`+`args` are the mutator + its JSON-plain args, applied
    /// by the typed handler in `Hub::sync_apply`. Supersedes the bespoke
    /// rename/reorder commands for the web client.
    Sync {
        state: String,
        id: String,
        name: String,
        #[serde(default)]
        args: serde_json::Value,
    },
    /// Set one config option on the session (mode / model / effort / future).
    /// ACP exposes a unified typed `session/set_config_option` request that
    /// handles all three via the same shape. The agent answers with the
    /// refreshed `configOptions` array, which the daemon then re-broadcasts as
    /// [`Outbound::ConfigOptions`].
    SetConfigOption {
        session_id: String,
        config_id: String,
        /// Free-form value — typically a string variant id (`"sonnet"`,
        /// `"high"`, `"bypassPermissions"`), but the protocol allows
        /// booleans too. Forwarded verbatim.
        value: serde_json::Value,
    },
    /// Client opened/selected a session — revive its agent if it died with a
    /// daemon restart, WITHOUT sending a turn. Idempotent (a no-op when the
    /// agent is already alive), so it's safe to send on every open / reconnect.
    /// Lets a reopened session warm up before the user types (design §7).
    /// Handled in server.rs via [`crate::supervisor::Supervisor::ensure_alive`].
    OpenSession {
        session_id: String,
    },

    /// Reset a session's agent context ("clear conversation"). Over ACP, clearing
    /// is the CLIENT's job — Claude/Codex expose no `clear` agent command
    /// (only `compact`), so this can't be a slash command. The daemon tears the
    /// agent down and respawns it with a FRESH `session/new` (dropping the prior
    /// `agent_session_id` so it does NOT `session/load`), then drops a
    /// `context_cleared` marker into a fresh timeline. Clear is intentionally a
    /// destructive boundary: both agent context and prior transcript are discarded.
    ResetSession {
        session_id: String,
    },

    // --- Server-authoritative queue + drafts (synced across all terminals) ----
    //
    // The Web UI sends these instead of dispatching prompts itself: the daemon
    // owns the per-session queue/drafts and the drain (next-on-turn-end), so
    // every connected terminal sees identical state and only one turn ever runs.
    /// Send a user turn the queue-aware way: dispatch immediately if the session
    /// is idle and nothing is queued/in-flight, otherwise append to the queue.
    /// (The API keeps using `Prompt` for a direct, un-queued dispatch.)
    Submit {
        session_id: String,
        #[serde(default)]
        text: String,
        #[serde(default)]
        content: Vec<serde_json::Value>,
        /// Optional client message id for optimistic reconcile + idempotent
        /// retry (Phase 2 uses it for the chat/queue path). See QueuedMessage.
        #[serde(default)]
        cmid: Option<String>,
        /// Force push to front and interrupt the active turn (defaults false).
        #[serde(default)]
        force: bool,
        /// Insert at front without interrupting the active turn (defaults false).
        #[serde(default)]
        front: bool,
        /// Queue-backed Antigravity wrap-up steer (mutually exclusive with force).
        #[serde(default)]
        wrap_up: bool,
        /// Captured live target for best-effort wrap-up hint (optional).
        #[serde(default)]
        wrap_up_target: Option<crate::send_delivery::DeliveryTarget>,
    },
    /// Drop one queued prompt. `cmid` is the client's durable outbox id for
    /// this command, so a replay whose row already ran receives an addressed
    /// `stale` result instead of retrying forever.
    RemoveQueued {
        session_id: String,
        id: String,
        #[serde(default)]
        cmid: Option<String>,
    },
    /// Edit a queued prompt in place (text + content). Empty both → removed.
    EditQueued {
        session_id: String,
        id: String,
        #[serde(default)]
        text: String,
        #[serde(default)]
        content: Vec<serde_json::Value>,
        #[serde(default)]
        cmid: Option<String>,
    },
    /// Drop a session's whole queue.
    ClearQueue {
        session_id: String,
    },
    /// "Send now": move a queued prompt to the front and drain it if the session
    /// can take a turn this instant; otherwise it just becomes next in line.
    RequestSendQueued {
        session_id: String,
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cmid: Option<String>,
        /// When the client issued it (epoch ms). A replay older than the
        /// held-send receipt window is refused without effect.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        issued_ms: Option<i64>,
    },
    /// "Force push": interrupt the running turn and make this prompt run next.
    ForcePushQueued {
        session_id: String,
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cmid: Option<String>,
        /// When the client issued it (epoch ms). A replay older than the
        /// held-send receipt window is refused without effect.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        issued_ms: Option<i64>,
    },
    /// Move a queued prompt back to drafts.
    QueuedToDraft {
        session_id: String,
        id: String,
    },
    /// Hold (or release, with `id: null`) the queue head for editing — pauses the
    /// drain on every terminal while one client edits.
    SetQueueEditing {
        session_id: String,
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        token: Option<String>,
    },
    /// Park the composer's content as a new draft.
    AddDraft {
        session_id: String,
        #[serde(default)]
        text: String,
        #[serde(default)]
        content: Vec<serde_json::Value>,
        /// Client message id → optimistic draft reconcile + idempotent retry.
        #[serde(default)]
        cmid: Option<String>,
    },
    /// Edit a draft in place. Empty both → removed.
    EditDraft {
        session_id: String,
        id: String,
        #[serde(default)]
        text: String,
        #[serde(default)]
        content: Vec<serde_json::Value>,
        #[serde(default)]
        cmid: Option<String>,
    },
    /// Drop one draft.
    RemoveDraft {
        session_id: String,
        id: String,
        #[serde(default)]
        cmid: Option<String>,
    },
    /// Drop a session's whole draft list.
    ClearDrafts {
        session_id: String,
    },
    /// Activate one draft: submit it (send-or-queue) and remove it from drafts.
    ActivateDraft {
        session_id: String,
        id: String,
        #[serde(default)]
        cmid: Option<String>,
        #[serde(default)]
        front: bool,
        #[serde(default)]
        wrap_up: bool,
        #[serde(default)]
        wrap_up_target: Option<crate::send_delivery::DeliveryTarget>,
        #[serde(default)]
        editing_token: Option<String>,
    },
    /// Activate every draft, front-to-back.
    ActivateAllDrafts {
        session_id: String,
    },
    /// Attach/replace a future fire time on a draft (create it if `id`/`cmid`
    /// match nothing). The server-side scheduler auto-activates it at `fire_at_ms`
    /// — fires even with every client offline. `text`/`content` overwrite the
    /// target only when non-empty. See `Hub::schedule_draft`.
    ScheduleDraft {
        session_id: String,
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        cmid: Option<String>,
        #[serde(default)]
        text: String,
        #[serde(default)]
        content: Vec<serde_json::Value>,
        fire_at_ms: i64,
        #[serde(default)]
        delivery: Delivery,
    },
    /// Strip the schedule off a draft (it stays a plain parked draft).
    UnscheduleDraft {
        session_id: String,
        id: String,
    },
    /// Move a draft to another session's drafts (the "parked it in the wrong
    /// session" fix). The whole message — text + attachments — relocates to the
    /// END of `to_session`'s drafts. `session_id` is the SOURCE.
    MoveDraft {
        session_id: String,
        id: String,
        to_session: String,
    },

    // --- Reorder (drag-to-arrange, server-authoritative + synced) -------------
    /// Reorder the session list to match `order` (a full list of session ids;
    /// any omitted ids keep their relative order at the end). Persisted +
    /// broadcast so every terminal shows the same arrangement.
    ReorderSessions {
        order: Vec<String>,
    },
    /// Reorder one session's send-queue to match `order` (queued message ids).
    ReorderQueue {
        session_id: String,
        order: Vec<String>,
    },
    /// Reorder one session's drafts to match `order` (draft ids).
    ReorderDrafts {
        session_id: String,
        order: Vec<String>,
    },
}

/// What the server pushes to a WebSocket client.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Outbound {
    /// Live delivery only. Never part of sequenced worker or transcript history.
    BtwEvent {
        session_id: String,
        request_id: String,
        conversation_id: String,
        event: crate::runtime_wire::BtwEventPayload,
    },
    /// Per-cookie session deadlines. The server emits this only to the socket
    /// authenticated by that cookie; it never enters Hub broadcast history.
    AuthSession {
        session: serde_json::Value,
    },
    /// Admission state for this logical interactive client. This is sent
    /// directly while a client waits for, acquires, or loses an active seat;
    /// it is never broadcast to another account or client.
    ClientCapacity {
        capacity: serde_json::Value,
    },
    /// Full session list (sent on connect and on global order / bulk changes).
    Sessions {
        sessions: Vec<SessionMeta>,
    },
    /// Incremental metadata update for one created or modified session.
    /// Sent only to WebSockets that negotiate `session_deltas=1`; legacy
    /// clients receive a translated full `Sessions` list instead.
    SessionUpdated {
        session: Box<SessionMeta>,
    },
    /// Incremental removal of one deleted/purged session. Sent only to
    /// WebSockets that negotiate `session_deltas=1`; legacy clients receive a
    /// translated full `Sessions` list instead.
    SessionRemoved {
        session_id: String,
    },
    /// A session task ledger changed; authorized clients refetch its projection.
    SessionTasksUpdated {
        session_id: String,
        controller_boot_epoch: String,
        controller_watermark_seq: u64,
    },
    SessionTaskOutputAvailable {
        session_id: String,
        task_id: String,
        total_bytes: u64,
        output_evicted: bool,
    },
    /// Full enrolled-Machine projection. `resync` marks the deterministic
    /// connect snapshot; live revisions are monotonic within one Controller
    /// process so a delayed async projection cannot overwrite newer state.
    Machines {
        revision: u64,
        machines: Vec<crate::machine_protocol::MachineSummary>,
        #[serde(default)]
        resync: bool,
    },
    /// Marks the end of the deterministic WebSocket connect snapshot. Thin
    /// protocol bridges wait for this before accepting client requests, so
    /// `session/list` cannot race an incomplete session cache.
    BootstrapComplete,
    /// Replay of one session's RECENT log tail. Lazy browser clients request it
    /// over HTTP when focused; legacy/bridge WebSockets receive it at connect.
    /// Capped by count and serialized bytes; older pages are fetched on demand.
    Snapshot {
        session_id: String,
        events: Vec<Envelope>,
        reached_start: bool,
    },
    /// A single live event.
    Event {
        envelope: Envelope,
    },
    /// Application-level heartbeat, sent to each client on a fixed interval.
    /// Browsers don't expose WS protocol ping/pong to JS, so a client can't tell
    /// a live-but-silent (idle) connection from a HALF-OPEN one (TCP alive, no
    /// data — common on mobile/5G, where `onclose` never fires and the status
    /// silently freezes). This gives the client a steady signal: no message —
    /// heartbeat included — for a couple of intervals means the socket is dead,
    /// so reconnect (→ fresh snapshot). A failed send also reaps a dead client
    /// server-side. Carries no data; the client only reads its arrival time.
    Ping,
    /// Addressed reply on the requesting socket, never broadcast or persisted.
    ConnectionProbe {
        nonce: u64,
    },
    /// Agent-advertised per-session config options (mode / model / effort and
    /// whatever else upstream adds). Sent (a) on client connect for every
    /// session whose options were captured during this daemon's lifetime,
    /// and (b) live whenever the agent fires `config_option_update`. The
    /// payload is the raw ACP array — see acp.rs intercept.
    ConfigOptions {
        session_id: String,
        options: serde_json::Value,
    },
    // (Queue + drafts now flow on the generic SyncPatch channel as state
    // "queue:<session_id>", not a dedicated variant — see Hub::emit_pending.)
    /// A generic snapshot patch for one synced `state` (Cowboy state-sync): the
    /// ABSOLUTE `value` at `version`, plus the mutation ids newly confirmed. Sent
    /// on connect as a resync (`confirmed` = every applied id, to seed/heal a
    /// client) and after each accepted [`Inbound::Sync`] (`confirmed` = just that
    /// mutation). The client keeps the highest `version` per state, drops
    /// confirmed pending, and folds `value`. `fromVersion` is implicitly 0
    /// (absolute snapshot). `value` is the state's derived JSON (title map / order
    /// array / queues).
    SyncPatch {
        state: String,
        version: u64,
        value: serde_json::Value,
        confirmed: Vec<String>,
        /// True for a connect/reconnect RESYNC: the client adopts `value` as
        /// ground truth regardless of version (the daemon's version clock resets
        /// on restart, so a reconnecting client must not ignore the lower
        /// post-restart version). False for a live patch (version-gated).
        #[serde(default)]
        resync: bool,
    },
    /// Compatibility tombstone for cached clients from before automatic resume
    /// was retired. New clients ignore this empty snapshot.
    Settings {
        settings: std::collections::HashMap<String, serde_json::Value>,
    },
    /// The Controller's account usage snapshot, including which accounts are
    /// refreshing. Sent whenever it changes so every client shows one state.
    Usage {
        snapshot: serde_json::Value,
    },
    /// Owner-scoped invalidation of native account observations and progress.
    /// Clients share one cached read; no credentials enter this notification.
    AccountUsageChanged {
        owner_user_id: String,
    },
    /// Agent calls a session's agent is waiting for a person to approve, or
    /// `None` once nothing waits. Re-sent while the agent keeps asking, so a
    /// reconnecting client recovers it; it expires after `ttl_ms` otherwise.
    CallApproval {
        session_id: String,
        #[serde(default)]
        approval: Option<serde_json::Value>,
    },
    /// Lightweight invalidation telling viewers of a Swarm Coordinator session
    /// that roster, board messages, tasks, or Swarm state changed.
    SwarmUpdated {
        session_id: String,
        swarm_id: String,
    },
    PeerWatchesUpdated {
        session_id: String,
    },
    /// Lightweight invalidation telling viewers of a parent session that one of
    /// its Stage 4 workflows changed state, phase, logs, or child agents.
    WorkflowUpdated {
        session_id: String,
        workflow_id: String,
        state: String,
    },
    /// An error to surface to the user (bad command, unknown session, ...).
    /// Broadcast to every connected client — cowboy's "one shared progress"
    /// design means any window watching the same session should see why a
    /// command was rejected, not just the originator.
    Error {
        /// Session the error belongs to; absent (never `null`) for daemon-level
        /// errors such as a malformed inbound frame or unknown session id.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        message: String,
    },
    /// Addressed outcome for a client-authored command that will never take
    /// effect. Unlike `Error` it names the originating `cmid`, so the device
    /// holding that outbox entry can stop retrying and show why; every other
    /// client ignores an id it does not own.
    CommandResult {
        /// Empty for a service-scoped sync rename rather than a session command.
        session_id: String,
        cmid: String,
        outcome: CommandOutcome,
        message: String,
    },
}

/// Why a client-authored command was refused for good.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandOutcome {
    /// The target session no longer exists for this principal.
    NotFound,
    /// The session exists but refuses this command.
    Rejected,
    /// The session exists but the targeted row already left the queue or
    /// drafts, so the command has nothing left to act on.
    Stale,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct HubMemoryStats {
    pub session_count: usize,
    pub hot_log_bytes: usize,
    pub broadcast_last_bytes: usize,
}

/// One worker event and everything it causes become one step of a moved
/// session's transcript.
#[derive(Debug, Clone, Serialize)]
pub enum MovedMark {
    /// The following rows come from one worker event.
    Begin,
    /// They are complete. With `output` the event itself is finished too, and
    /// may be acknowledged once they are durable.
    ///
    /// An event that needs one more write in the main Store, which may only
    /// follow its rows, takes two steps: its rows without `output`, and after
    /// that write an empty step with it. A crash between them repeats the
    /// event, and never loses it.
    End {
        #[serde(skip)]
        output: Option<crate::transcript::writer::Output>,
    },
    /// The projection stopped in the middle. None of it counts.
    Abort,
    /// The owner deletes a held session with what is not stored of it.
    Abandon,
    /// The session was read from the ledger again after it was held.
    Resume,
    /// The Clear that somebody waited for is over. `applied` says that the Hub
    /// has forgotten all rows before this mark.
    Cleared { applied: bool },
    /// Write what came before, and then set aside what comes for the session.
    SetAside(#[serde(skip)] AsideReport),
    /// Give what was set aside to whom keeps the transcript now.
    Keep(#[serde(skip)] Keeper),
}

/// Persistence intent sent on the write-behind channel from `Hub` to the
/// background DB writer task in `crate::server`. Each variant maps 1:1 to a
/// [`crate::store::Store`] call.
#[derive(Debug, Clone, Serialize)]
pub enum StoreWrite {
    /// Writes nothing. Fence all preceding writes for None, or the target
    /// Session and its ordering dependencies for a cold evidence read.
    Barrier {
        #[serde(skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        /// A fence of all writes leaves out those that wait for the ledger.
        #[serde(skip)]
        beside_ledger: bool,
        #[serde(skip)]
        ack_id: Option<u64>,
    },
    InsertSession(Box<SessionMeta>),
    AppendEvent(Envelope),
    /// About the rows of a session whose transcript the ledger keeps.
    Moved {
        session_id: String,
        mark: MovedMark,
    },
    UpdateStatus {
        session_id: String,
        status: Status,
    },
    /// Record one notification occurrence (docs/task-notifications.md).
    RecordOccurrence(crate::task_notifications::Occurrence),
    /// Persist one session-scoped error independently of the lifecycle stream
    /// (for example, a rejected command or an ACP failure reported as text).
    RecordSessionError {
        id: String,
        session_id: String,
        occurred_at_ms: i64,
        message: String,
    },
    UpdateTitle {
        session_id: String,
        title: String,
    },
    UpdateCwd {
        session_id: String,
        cwd: String,
        title: Option<String>,
    },
    ReloadProvider(Box<SessionMeta>),
    ReloadProviderWithRollback {
        meta: Box<SessionMeta>,
        rollback_key: String,
        rollback_value: serde_json::Value,
        ack_id: Option<u64>,
    },
    /// Acknowledged compare-and-set transition of the durable Provider reload
    /// rollback setting from `BeforeStopAttempt` to `StopAttempted` for the
    /// exact reload `operation_id`, target release, and `stop_command_id`
    /// (R3-H10).
    MarkReloadStopAttempted {
        session_id: String,
        rollback_key: String,
        expected_operation_id: String,
        expected_target_version: String,
        expected_target_digest: String,
        rollback_value: serde_json::Value,
        ack_id: Option<u64>,
    },
    RollbackProvider {
        meta: Box<SessionMeta>,
        expected_target_version: String,
        expected_target_digest: String,
        ack_id: Option<u64>,
    },
    SetAgentSessionId {
        session_id: String,
        agent_session_id: Option<String>,
    },
    /// Clear: no native id, and the fence of discarded ids, in one transaction.
    ClearAgentSession {
        session_id: String,
        fence_key: String,
        fence: serde_json::Value,
    },
    /// Persist the latest agent-advertised config option snapshot so a fresh
    /// device can render session controls before the worker is warm.
    UpdateConfigOptions {
        session_id: String,
        options: serde_json::Value,
    },
    /// Persist user-selected session config values independently from the
    /// provider's current capability snapshot.
    UpdateConfigPreferences {
        session_id: String,
        preferences: serde_json::Value,
    },
    /// Persist the last agent-reported context usage so a dormant session
    /// still shows it after a Controller restart. `None` clears it.
    UpdateSessionUsage {
        session_id: String,
        usage: Option<crate::agent_model::SessionUsage>,
    },
    /// Clear conversation, with the restart fence (`None` keeps the native id).
    ClearEvents {
        session_id: String,
        calls_before_ms: i64,
        fence: Option<(String, serde_json::Value)>,
        /// Completed through the store acknowledgement sink (user Clear).
        ack_id: Option<u64>,
        /// `session_owner_turn_lost:<id>`, written in the same transaction.
        turn_lost: Option<(String, serde_json::Value)>,
        /// `session_cleared_worker:<id>`: the worker epochs a user Clear
        /// discarded, written in the same transaction.
        cleared_worker: Option<(String, serde_json::Value)>,
    },
    DeleteSession(String),
    FreezeLineagePrefix {
        session_id: String,
        before_seq: u64,
        ack_id: Option<u64>,
    },
    RecordTurnCompletion(crate::store::TurnCompletion),
    /// Persist a session's queue + drafts (whole lists, as JSONB) so staged
    /// messages survive a daemon restart — matching the durability the old
    /// client-side localStorage gave them. Any completion notices settled
    /// (withdrawn/parked) or non-delivery dispatch claims released commit
    /// atomically with the queue mutation in one SQL transaction.
    UpdatePending {
        session_id: String,
        queue: Vec<QueuedMessage>,
        drafts: Vec<QueuedMessage>,
        settled_notices: Vec<(String, String)>,
        released_claims: Vec<crate::store::NoticeClaimRelease>,
        #[serde(default)]
        retired_dispatches: Vec<String>,
        #[serde(default)]
        require_claim_release: bool,
        #[serde(skip)]
        ack_id: Option<u64>,
        /// Delete the wakeup due at this time: this queue holds its prompt.
        #[serde(default)]
        consumed_wakeup: Option<i64>,
        /// Hears whether these rows are stored.
        #[serde(skip)]
        ticket: Option<SaveTicket>,
    },
    /// Atomically commit `sessions.queue`/`drafts` alongside a per-command
    /// in-flight prompt upsert or deduplicated salvage transaction (R5-H1, R5-H2).
    UpdatePendingInFlight {
        session_id: String,
        queue: Vec<QueuedMessage>,
        drafts: Vec<QueuedMessage>,
        op: crate::store::InFlightPromptOp,
        #[serde(skip)]
        ack_id: Option<u64>,
    },
    /// FIFO retirement of tracked in-flight prompt entries without disturbing
    /// `seen_receipts` or unrelated commands.
    MutateInFlightPrompts {
        session_id: String,
        mutation: crate::store::InFlightPromptMutation,
    },
    /// Persist the manual session ordering (a `position` per id) so a drag-
    /// arranged list survives a daemon restart.
    UpdateWorkspaceOrder {
        owner: String,
        order: Vec<String>,
    },
    UpdateSessionOrder {
        order: Vec<String>,
    },
    /// Persist one owner's whole sidebar folder set (bounded by
    /// `session_folders::FOLDER_CAP`, so a whole-set write beats deltas).
    ReplaceSessionFolders {
        owner_user_id: crate::session_folders::FolderOwner,
        folders: Vec<crate::session_folders::SessionFolder>,
    },
    /// Persist explicit sidebar placements (`None` = back to the root).
    UpdateSessionPlacement {
        placements: Vec<(String, Option<String>)>,
    },
    /// Persist the Trash state of sessions (`None` = restored).
    SetSessionsTrashed {
        session_ids: Vec<String>,
        trashed_at_ms: Option<i64>,
        cascade: Vec<(String, String)>,
    },
    /// Persist one session's Mobile-only code-review workspace state.
    UpdateMobileReviewState {
        session_id: String,
        value: serde_json::Value,
    },
    /// Upsert a session's pending `ScheduleWakeup` so an armed
    /// wakeup survives a daemon restart and still fires.
    UpsertWakeup {
        session_id: String,
        fire_at_ms: i64,
        prompt: String,
        /// The session's `wakeup_generation` this admission arms.
        generation: u64,
        /// Completed `Ok(admitted)`; the live timer arms only on `Ok(true)`.
        ack_id: Option<u64>,
    },
    /// Drop a session's persisted wakeup once it has fired (or been dropped).
    DeleteWakeup {
        session_id: String,
    },
    /// Persist one internal auth/admin setting. Never projected to product clients.
    PutSetting {
        key: String,
        value: serde_json::Value,
    },
}

pub fn estimated_store_write_bytes(write: &StoreWrite) -> usize {
    match write {
        StoreWrite::AppendEvent(envelope) => estimated_envelope_bytes(envelope),
        StoreWrite::UpdateConfigOptions { options, .. }
        | StoreWrite::UpdateConfigPreferences {
            preferences: options,
            ..
        }
        | StoreWrite::UpdateMobileReviewState { value: options, .. } => {
            estimated_json_bytes(options).saturating_add(128)
        }
        StoreWrite::UpdatePending {
            session_id,
            queue,
            drafts,
            settled_notices,
            released_claims,
            ..
        } => queue.iter().chain(drafts.iter()).fold(
            session_id
                .len()
                .saturating_add(64)
                .saturating_add(
                    settled_notices
                        .iter()
                        .map(|(cid, reason)| cid.len().saturating_add(reason.len()))
                        .sum::<usize>(),
                )
                .saturating_add(
                    released_claims
                        .iter()
                        .map(|release| {
                            release
                                .completion_id
                                .len()
                                .saturating_add(8)
                                .saturating_add(release.receipt_key.len())
                                .saturating_add(
                                    release.expected_command_id.as_deref().map_or(0, str::len),
                                )
                        })
                        .sum::<usize>(),
                ),
            |size, message| {
                size.saturating_add(message.id.len())
                    .saturating_add(message.text.len())
                    .saturating_add(message.cmid.as_deref().map_or(0, str::len))
                    .saturating_add(message.content.iter().fold(64usize, |size, block| {
                        size.saturating_add(estimated_json_bytes(block))
                    }))
            },
        ),
        StoreWrite::UpdatePendingInFlight {
            session_id,
            queue,
            drafts,
            op,
            ..
        } => hub_in_flight::estimated_in_flight_write_bytes(session_id, queue, drafts, op),
        StoreWrite::MutateInFlightPrompts { session_id, .. } => {
            session_id.len().saturating_add(128)
        }
        StoreWrite::UpsertWakeup {
            session_id, prompt, ..
        } => session_id
            .len()
            .saturating_add(prompt.len())
            .saturating_add(32),
        StoreWrite::RecordSessionError {
            id,
            session_id,
            message,
            ..
        } => message
            .len()
            .saturating_add(id.len())
            .saturating_add(session_id.len())
            .saturating_add(64),
        // Metadata and private settings can carry payloads too. Count their
        // complete representation without allocating a second serialized copy.
        _ => {
            let mut count = SerializedBytes(0);
            if serde_json::to_writer(&mut count, write).is_err() {
                return usize::MAX;
            }
            count.0.saturating_add(64)
        }
    }
}

struct SerializedBytes(usize);

impl std::io::Write for SerializedBytes {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = self.0.saturating_add(bytes.len());
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Live arbiter state for the title-sync channel (the Cowboy state-sync
/// reference arbiter, in Rust). Coordinates optimistic cross-terminal renames:
/// each accepted mutation bumps `version` and yields a snapshot patch (the whole
/// `titles` override map + the confirmed id). EPHEMERAL by design — durability
/// rides on the existing per-title persistence (`StoreWrite::UpdateTitle`) and
/// the `SessionMeta.title` mirror, so this map holds only live rename overrides
/// and resets (empty, version 0) on restart, while the persisted title reloads
/// into `SessionMeta`. `seen` dedupes a retried mutation so it never double-
/// patches (the arbiter's idempotency half; the client's confirmed-drop is the
/// other half).
/// Per-state bookkeeping for the generic optimistic-sync channel (the
/// Cowboy state-sync reference arbiter, in Rust). One entry per synced state
/// (`"title"`, `"order"`, `"queue:<session>"`, …). `version` is the state's
/// monotonic clock; `seen` dedupes a retried mutation so it never double-patches
/// (the arbiter's idempotency half; the client's confirmed-drop is the other).
/// EPHEMERAL: the VALUE itself is always derived from the typed source of truth
/// (SessionMeta / the order list / the queues), which is what's persisted — so
/// this holds no value, only the clock + dedupe set, and resets on restart while
/// the derived value reloads from pg.
#[derive(Default)]
struct SyncArbiter {
    version: u64,
    seen: HashSet<String>,
}

/// The single source of truth. Cloneable handle (`Arc` inside) shared by the
/// server, the supervisor, and every agent thread's ACP client.
#[derive(Clone)]
pub struct Hub {
    inner: std::sync::Arc<HubInner>,
}

pub struct ContextEditGuard {
    hub: Hub,
    id: String,
}

impl Drop for ContextEditGuard {
    fn drop(&mut self) {
        self.hub.inner.context_edits.lock().remove(&self.id);
        self.hub.try_drain(&self.id);
    }
}

/// Unanswered client-set config values of one session, with when each was set.
type InFlightConfig = HashMap<String, (serde_json::Value, std::time::Instant)>;

// Registration, defaults and parent projection all publish through this
// channel. Only delay metadata for the reserved creation ID. In particular,
// folder and order patches must reach subscribers before the first row.
struct SessionFanout {
    sender: broadcast::Sender<Arc<FanoutFrame>>,
    creating: Mutex<HashSet<String>>,
}

impl SessionFanout {
    fn send(
        &self,
        frame: Arc<FanoutFrame>,
    ) -> Result<usize, broadcast::error::SendError<Arc<FanoutFrame>>> {
        if let Outbound::SessionUpdated { session } = frame.outbound()
            && self.creating.lock().contains(&session.id)
        {
            return Ok(0);
        }
        self.sender.send(frame)
    }
}

struct HubInner {
    runtime_restrictions: Mutex<Arc<crate::project_placement::RuntimeRestrictions>>,
    mcp_launch: Mutex<Option<std::sync::Arc<mcp_launch::Resolver>>>,
    sessions: Mutex<HashMap<String, Session>>,
    residency_store: Mutex<Option<crate::store::Store>>,
    residency_metrics: session_residency::Metrics,
    reserved_session_ids: Mutex<HashSet<String>>,
    context_edits: Mutex<HashSet<String>>,
    memory_ceilings: Mutex<HashMap<String, (u32, bool, bool)>>,
    agent_advance_reservations: Mutex<session_agent_advance::LifecycleReservations>,
    agent_advance_gates: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// User Clears begun per session ([`Hub::clear_epoch`]).
    clear_epochs: Mutex<HashMap<String, u64>>,
    auth_parents: Mutex<HashMap<String, AuthParentEntry>>,
    purged_sidebar_continuations:
        Mutex<HashMap<String, crate::matrix_session_rules::parent::Purged>>,
    /// Internal service and session settings restored from the durable table.
    settings: settings::Settings,
    rollover_policy_epoch: std::sync::atomic::AtomicU64,
    admin_cardea_issuer: std::sync::OnceLock<Option<String>>,
    product_permissions: Mutex<product_permissions::Observations>,
    /// Persisted Busy sessions awaiting an authoritative, connected worker
    /// snapshot after the control plane restarts. Broker registry placeholders
    /// do not settle this set; a bounded server-side grace timer finalizes the
    /// remainder as genuine interruptions.
    runtime_reconciliation: runtime_reconciliation::Restored,
    lost_drafts: lost_handoffs::Drafts,
    left_handoffs: lost_handoffs::Left,
    /// Sessions marked Interrupted because their restored turn was absent
    /// from the reconnecting worker's snapshot.
    restart_interrupted: Mutex<HashMap<String, u64>>,
    /// Config values a client set that the agent has not yet reported back,
    /// per session. A preset sends several options in a row and the agent
    /// answers each with a full snapshot; the answer to the first still
    /// carries the old values of the rest. Overlaying these keeps that stale
    /// snapshot from flipping the selection back. Lock after `sessions`.
    config_in_flight: Mutex<HashMap<String, InFlightConfig>>,
    /// Display/outbound config option policy filter installed by Controller.
    /// Cloned before acquiring `sessions`; never calls back into `Hub`.
    config_option_filter: Mutex<Option<ConfigOptionFilter>>,
    /// Newer installed Provider releases sessions may adopt, republished by
    /// the Provider update pass. Lock after `sessions`.
    provider_update_offers: Mutex<HashMap<String, ProviderUpdateOffer>>,
    /// Pre-reload release bindings captured by `begin_provider_reload` so a
    /// reset cancelled before its stop leaves can restore the surviving worker's
    /// exact release. Lock after `sessions`.
    provider_reload_rollbacks:
        Mutex<HashMap<String, hub_provider_pins::ProviderReloadRollbackSlot>>,
    /// When an unattended Provider update last left a session crashed, by
    /// (Machine, Provider, generation digest). Never held with `sessions`.
    /// When an unattended Provider update last left each session crashed.
    /// Never held with `sessions`.
    automatic_update_failed_sessions: Mutex<HashMap<String, std::time::Instant>>,
    /// The execution incarnation a target last proved lost and when it first
    /// did, by session. A replacement has a new incarnation, so a stale entry
    /// never refuses it.
    lost_execution: Mutex<HashMap<String, (String, std::time::Instant)>>,
    /// Canonicalizes the raw ACP stream for the in-memory replay tail. The DB
    /// writer still reduces compact deltas so streaming text coalesces without
    /// enqueueing the accumulated string on every token.
    history_reducer: Mutex<EventReducer>,
    runtime_projection: parking_lot::RwLock<()>,
    /// Latest subagent observations per session (docs/background-tasks.md):
    /// the bootstrap `subagent_state` and lookups read it beside the store.
    /// Never held with `sessions`.
    background: Mutex<HashMap<String, BackgroundLedger>>,
    /// Frozen experiment launch overrides cached per session from durable
    /// `session_experiment_assignments` rows so worker launches carry the exact
    /// Matrix surface and Cowboy MCP profile synchronously.
    session_experiment_overrides:
        Mutex<HashMap<String, crate::runtime_wire::ExperimentExtensionOverrides>>,
    /// Creation-time experiment debug pins staged for a reserved `session_id`
    /// exclusively by authorized `experiments.create_debug_session` flows and
    /// consumed atomically during durable session creation.
    experiment_debug_pins: Mutex<HashMap<String, crate::store::experiments::DebugPinRequest>>,
    /// Identifies this Controller process to clients. A new epoch tells a
    /// client to replace, never merge, its cached subagent ordering.
    boot_epoch: String,
    /// Optional content-addressed image store. When present, inline ACP images
    /// are replaced with `/api/artifacts/…` URLs before the Hub clones the
    /// envelope into history, the persistence queue, and live fan-out.
    artifacts: Mutex<Option<crate::artifacts::ArtifactStore>>,
    /// Insertion order of session ids, so the list view is stable.
    order: Mutex<Vec<String>>,
    /// Sessions-sidebar folder tree + explicit placements, the typed truth
    /// behind the `"folders"` sync state (`docs/sessions-folders.md`).
    folders: Mutex<crate::session_folders::SessionFolders>,
    workspace_orders: Mutex<HashMap<String, Vec<String>>>,
    /// Metadata of each owner's draft documents changed this lifetime, behind
    /// the `"drafts"` announcement state. Documents converge over HTTP; this
    /// only tells the owner's other devices which revision to fetch.
    draft_announcements: Mutex<HashMap<String, serde_json::Map<String, serde_json::Value>>>,
    purging_draft_folders: Mutex<HashMap<String, usize>>,
    folder_tx_in_flight: Mutex<bool>,
    until_restart: session_trash::UntilRestart,
    subagent_start_leases: Mutex<HashMap<String, usize>>,
    folder_tx_lock: Arc<tokio::sync::Mutex<()>>,
    draft_transfer_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    preference_announcements: Mutex<HashMap<String, serde_json::Map<String, serde_json::Value>>>,
    /// Live fan-out to all connected clients. Lagging receivers are dropped by
    /// `broadcast` and simply miss events until their next reconnect snapshot.
    /// One immutable frame is shared by the Web Push observer and every socket:
    /// cloning an `Outbound` per receiver would otherwise duplicate a
    /// multi-megabyte tool result once per connected device.
    tx: SessionFanout,
    session_fanout_seq: AtomicU64,
    broadcast_last_bytes: AtomicUsize,
    #[cfg(any(test, feature = "test-support"))]
    full_settings_snapshots: AtomicU64,
    #[cfg(any(test, feature = "test-support"))]
    full_session_list_snapshots: AtomicU64,
    /// Optional write-behind channel to the DB writer. `None` ⇒ in-memory
    /// only (no `--database-url` configured).
    store_tx: Option<StoreSink>,
    /// The sessions whose transcript the ledger keeps.
    moved: Mutex<HashMap<String, moved_output::Moved>>,
    /// Hand-off to the background dispatcher task that owns the `Supervisor`.
    /// Set once at startup via [`Hub::set_dispatch_tx`]; `None` until then (and
    /// in tests), in which case a drain decision is computed but no prompt is
    /// actually sent. See [`DispatchReq`].
    dispatch_tx: Mutex<Option<mpsc::Sender<DispatchReq>>>,
    /// See [`Hub::dispatch_places`].
    dispatch_places: Arc<tokio::sync::Semaphore>,
    /// The prompt of each session's actor that is on its way. Lock after
    /// `sessions`.
    actor_prompts: Mutex<HashMap<String, hub_actor_prompt::Travelling>>,
    actor_sessions: Mutex<hub_actor_sessions::ActorSessions>,
    /// Hand-off to the background scheduler task that fires agent-armed
    /// `ScheduleWakeup`s. Set once at startup via [`Hub::set_scheduler_tx`];
    /// `None` until then (and in tests) ⇒ wakeups are simply not honored.
    scheduler_tx: Mutex<Option<mpsc::Sender<crate::scheduler::ScheduleCmd>>>,
    /// Per-state arbiters for the generic optimistic-sync channel, keyed by
    /// state name (`"title"`, `"order"`, …). See [`SyncArbiter`].
    sync: Mutex<HashMap<String, SyncArbiter>>,
    /// Active and pending-release completion-notice dispatch stamps. Never held with `sessions`.
    notice_claims: Mutex<hub_managed_calls::NoticeClaims>,
    store_acks: hub_managed_calls::StoreAckSink,
    stored_queues: Mutex<stored_queue::StoredQueues>,
    /// Serialize read/compare/apply and ordered write-behind snapshots.
    sync_apply_gate: Mutex<()>,
    review_default_receipts: Mutex<review_defaults::Receipts>,
    /// Monotonic source of queued/draft message ids (`q1`, `q2`, …). Seeded from
    /// the wall-clock-free counter; uniqueness across a daemon lifetime is all
    /// that's required (ids are list-local keys, not persisted-across-restart
    /// identities — restored lists keep whatever ids they were saved with).
    next_qid: AtomicU64,
    /// Monotonic suffix for durable session-error ids created outside the
    /// transcript sequence. Wall-clock milliseconds make ids restart-safe;
    /// this counter disambiguates multiple errors in the same millisecond.
    next_error_id: AtomicU64,
}

/// Children of one session whose latest observation the Hub keeps for the
/// bootstrap watermark. Older terminal children fall back to the store.
const BACKGROUND_LATEST_PER_SESSION: usize = 512;

/// Per-session subagent observation state (docs/background-tasks.md I2–I5).
#[derive(Default)]
struct BackgroundLedger {
    /// Last accepted snapshot identity per child, for duplicate/stale fencing.
    marks: HashMap<String, crate::transcript_anchors::SnapshotMark>,
    /// Latest accepted snapshot per child with the Hub's anchor seq.
    latest: HashMap<String, (u64, serde_json::Value)>,
    /// The worker incarnation (Machine worker epoch) last seen for the session.
    incarnation: Option<String>,
}

/// The Hub's half of a `subagent_state` bootstrap.
#[derive(Debug, Clone, Default)]
pub struct SubagentObservations {
    /// `(anchor seq, latest update)` per child observed by this process.
    pub items: Vec<(u64, serde_json::Value)>,
    /// Highest seq allocated for the session when read.
    pub watermark_seq: u64,
    pub incarnation: Option<String>,
    /// The Hub holds the whole transcript (no store): its view is complete.
    pub memory_only: bool,
}

impl Hub {
    #[must_use]
    pub fn new() -> Self {
        Self::with_store(None)
    }

    /// Hub plus a write-behind channel. The receiver half is owned by the
    /// DB writer task (spawned in `crate::server`).
    #[must_use]
    pub fn with_store(store_tx: Option<StoreSink>) -> Self {
        // Shared fan-out buffer. A client that falls this many events behind
        // LAGS and the broadcast drops its missed events (the server then closes
        // it to force a resync — see server.rs). One long autonomous turn (a book
        // chapter) can emit hundreds of chunks, so a roomy buffer keeps a briefly
        // slow mobile client from lagging on a normal blip. It is a single shared
        // ring, but tool and image events are not guaranteed to be small.
        // A slow/backgrounded client is closed and resnapshotted on lag, so
        // retaining thousands of potentially multi-megabyte tool/image events
        // only pins heap without improving correctness. 1,024 still absorbs a
        // long burst while bounding the shared ring's retained payload.
        let (tx, _) = broadcast::channel(BROADCAST_CAPACITY);
        Self {
            inner: std::sync::Arc::new(HubInner {
                runtime_restrictions: Mutex::default(),
                mcp_launch: Mutex::new(None),
                sessions: Mutex::new(HashMap::new()),
                residency_store: Mutex::new(None),
                residency_metrics: session_residency::Metrics::default(),
                reserved_session_ids: Mutex::new(HashSet::new()),
                settings: settings::Settings::default(),
                rollover_policy_epoch: std::sync::atomic::AtomicU64::new(0),
                context_edits: Mutex::new(HashSet::new()),
                memory_ceilings: Mutex::default(),
                agent_advance_reservations: Mutex::new(Default::default()),
                agent_advance_gates: Mutex::new(HashMap::new()),
                clear_epochs: Mutex::new(HashMap::new()),
                auth_parents: Mutex::new(HashMap::new()),
                purged_sidebar_continuations: Mutex::new(HashMap::new()),
                admin_cardea_issuer: Default::default(),
                product_permissions: Mutex::new(product_permissions::Observations::default()),
                runtime_reconciliation: runtime_reconciliation::Restored::default(),
                lost_drafts: Default::default(),
                left_handoffs: Default::default(),
                restart_interrupted: Mutex::new(HashMap::new()),
                config_in_flight: Mutex::new(HashMap::new()),
                config_option_filter: Mutex::new(None),
                provider_update_offers: Mutex::new(HashMap::new()),
                provider_reload_rollbacks: Mutex::new(HashMap::new()),
                automatic_update_failed_sessions: Mutex::new(HashMap::new()),
                lost_execution: Mutex::new(HashMap::new()),
                history_reducer: Mutex::new(EventReducer::default()),
                runtime_projection: parking_lot::RwLock::new(()),
                background: Mutex::new(HashMap::new()),
                session_experiment_overrides: Mutex::new(HashMap::new()),
                experiment_debug_pins: Mutex::new(HashMap::new()),
                boot_epoch: {
                    let mut bytes = [0u8; 8];
                    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut bytes);
                    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
                },
                artifacts: Mutex::new(None),
                order: Mutex::new(Vec::new()),
                folders: Mutex::new(crate::session_folders::SessionFolders::default()),
                workspace_orders: Mutex::new(HashMap::new()),
                draft_announcements: Mutex::new(HashMap::new()),
                purging_draft_folders: Mutex::new(HashMap::new()),
                folder_tx_in_flight: Mutex::new(false),
                until_restart: session_trash::UntilRestart::default(),
                subagent_start_leases: Mutex::new(HashMap::new()),
                folder_tx_lock: Arc::new(tokio::sync::Mutex::new(())),
                draft_transfer_locks: Mutex::new(HashMap::new()),
                preference_announcements: Mutex::new(HashMap::new()),
                tx: SessionFanout {
                    sender: tx,
                    creating: Mutex::default(),
                },
                session_fanout_seq: AtomicU64::new(0),
                broadcast_last_bytes: AtomicUsize::new(0),
                #[cfg(any(test, feature = "test-support"))]
                full_settings_snapshots: AtomicU64::new(0),
                #[cfg(any(test, feature = "test-support"))]
                full_session_list_snapshots: AtomicU64::new(0),
                store_tx,
                moved: Mutex::default(),
                dispatch_tx: Mutex::new(None),
                dispatch_places: Arc::new(tokio::sync::Semaphore::new(MAX_DISPATCHES)),
                actor_prompts: Mutex::default(),
                actor_sessions: Mutex::default(),
                scheduler_tx: Mutex::new(None),
                sync: Mutex::new(HashMap::new()),
                sync_apply_gate: Mutex::new(()),
                review_default_receipts: Mutex::new(review_defaults::Receipts::default()),
                notice_claims: Mutex::new(hub_managed_calls::NoticeClaims::default()),
                store_acks: hub_managed_calls::StoreAckSink::default(),
                stored_queues: Mutex::default(),
                next_qid: AtomicU64::new(1),
                next_error_id: AtomicU64::new(1),
            }),
        }
    }

    /// Wire the background dispatcher's hand-off channel. Called once at startup
    /// (in `crate::server`) after the dispatcher task is spawned, before any
    /// client connects. Until set, drains compute but dispatch nothing.
    pub fn set_dispatch_tx(&self, tx: mpsc::Sender<DispatchReq>) {
        *self.inner.dispatch_tx.lock() = Some(tx);
    }

    /// A place for each prompt that is being sent. The dispatcher and the
    /// prompts of session actors take theirs from the same ones.
    #[must_use]
    pub fn dispatch_places(&self) -> Arc<tokio::sync::Semaphore> {
        Arc::clone(&self.inner.dispatch_places)
    }

    /// Wire the background scheduler's hand-off channel (mirrors
    /// [`Self::set_dispatch_tx`]). Until set, [`Self::schedule_wakeup`] is a no-op.
    pub fn set_scheduler_tx(&self, tx: mpsc::Sender<crate::scheduler::ScheduleCmd>) {
        *self.inner.scheduler_tx.lock() = Some(tx);
    }

    pub fn set_artifacts(&self, artifacts: crate::artifacts::ArtifactStore) {
        *self.inner.artifacts.lock() = Some(artifacts);
    }

    /// Put the bytes back into image blocks whose history copy only holds an
    /// `/api/artifacts/…` URL ([`Self::push_tagged`] externalizes large images
    /// before the log keeps them). A retry resubmits history, and the worker
    /// needs inline `data`. Fails with the missing reference when an artifact
    /// is gone or no store is configured; blocks are left untouched then.
    fn restore_externalized_images(
        &self,
        content: &mut [serde_json::Value],
    ) -> std::result::Result<(), String> {
        let store = self.inner.artifacts.lock().clone();
        for block in content.iter_mut() {
            let Some(object) = block.as_object_mut() else {
                continue;
            };
            if object.get("type").and_then(serde_json::Value::as_str) != Some("image")
                || object.contains_key("data")
            {
                continue;
            }
            let Some(url) = object
                .get("url")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
            else {
                continue;
            };
            let Some(name) = url.strip_prefix("/api/artifacts/") else {
                continue;
            };
            let path = store
                .as_ref()
                .and_then(|store| store.path(name))
                .ok_or_else(|| url.clone())?;
            let bytes = std::fs::read(&path).map_err(|_| url.clone())?;
            let data = base64::engine::general_purpose::STANDARD.encode(bytes);
            object.remove("url");
            object.insert("data".to_owned(), serde_json::Value::String(data));
        }
        Ok(())
    }

    /// Store a prompt's large images ahead of dispatch. `true` lets a remote
    /// worker echo them by digest, which [`Self::push_tagged`] resolves.
    pub fn store_prompt_images(&self, content: &[serde_json::Value]) -> bool {
        let Some(artifacts) = self.inner.artifacts.lock().clone() else {
            return false;
        };
        artifacts
            .store_prompt_images(content)
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "prompt images stay inline in the echo");
                false
            })
    }

    pub fn set_memory_ceiling(&self, id: &str, agent: u32, tools: bool, recall: bool) {
        self.inner
            .memory_ceilings
            .lock()
            .insert(id.to_owned(), (agent, tools, recall));
    }
    pub fn memory_ceiling(&self, id: &str, agent: u32) -> Option<(bool, bool)> {
        self.inner
            .memory_ceilings
            .lock()
            .get(id)
            .map(|(n, t, r)| (*n == agent && *t, *n == agent && *r))
    }
    #[must_use]
    pub fn memory_stats(&self) -> HubMemoryStats {
        let sessions = self.inner.sessions.lock();
        HubMemoryStats {
            session_count: sessions.len(),
            hot_log_bytes: sessions.values().map(|session| session.log_bytes).sum(),
            broadcast_last_bytes: self.inner.broadcast_last_bytes.load(Ordering::Relaxed),
        }
    }

    /// Publish a session's pending agent-call approval to its viewers.
    pub fn broadcast_call_approval(&self, session_id: &str, approval: Option<serde_json::Value>) {
        self.fanout(Outbound::CallApproval {
            session_id: session_id.to_owned(),
            approval,
        });
        self.broadcast_sidebar_parent_inputs(session_id);
    }

    /// Publish the current account usage snapshot to every client.
    pub fn broadcast_usage(&self, snapshot: serde_json::Value) {
        self.fanout(Outbound::Usage { snapshot });
    }

    pub fn broadcast_account_usage_changed(&self, owner: &str) {
        self.fanout(Outbound::AccountUsageChanged {
            owner_user_id: owner.to_owned(),
        });
    }

    /// Publish one authoritative Machine registry revision over the existing
    /// product WebSocket. Machine state remains owned by the durable Store;
    /// Hub is transport only and retains no second copy.
    pub fn broadcast_machines(
        &self,
        revision: u64,
        machines: Vec<crate::machine_protocol::MachineSummary>,
    ) {
        self.fanout(Outbound::Machines {
            revision,
            machines,
            resync: false,
        });
    }

    /// Arm (or replace) a scheduled DRAFT's timer at absolute `fire_at_ms`. The
    /// draft itself (with its `schedule`) is the persisted record — this only
    /// drives the in-memory timer, so it's used both for a fresh schedule and
    /// the startup re-arm (overdue times fire one at a time per account).
    fn arm_draft_timer(&self, session_id: &str, draft_id: &str, fire_at_ms: i64) {
        if let Some(tx) = self.inner.scheduler_tx.lock().as_ref() {
            let _ = tx.try_send(crate::scheduler::ScheduleCmd::ArmDraft {
                session_id: session_id.to_owned(),
                draft_id: draft_id.to_owned(),
                fire_at_ms,
            });
        }
    }

    /// Cancel a scheduled draft's timer — called whenever the draft leaves its
    /// scheduled state (unscheduled, removed, manually activated, moved, cleared)
    /// so a dropped draft can't still fire. No-op if the scheduler isn't wired.
    fn cancel_draft_timer(&self, session_id: &str, draft_id: &str) {
        if let Some(tx) = self.inner.scheduler_tx.lock().as_ref() {
            let _ = tx.try_send(crate::scheduler::ScheduleCmd::CancelDraft {
                session_id: session_id.to_owned(),
                draft_id: draft_id.to_owned(),
            });
        }
    }

    /// Re-arm every persisted scheduled draft on startup (absolute fire times, no
    /// re-persist — they're already in the drafts jsonb). Scans in-memory sessions
    /// AFTER restore. Already-overdue schedules fire one at a time per account (catch-up
    /// for downtime), mirroring [`Self::rearm_wakeup`].
    pub fn rearm_scheduled_drafts(&self) {
        let arms: Vec<(String, String, i64)> = {
            let sessions = self.inner.sessions.lock();
            sessions
                .values()
                .flat_map(|s| {
                    let sid = s.meta.id.clone();
                    s.drafts.iter().filter_map(move |m| {
                        (!m.id.starts_with("recovery-"))
                            .then_some(m.schedule.as_ref())
                            .flatten()
                            .map(|sc| (sid.clone(), m.id.clone(), sc.fire_at_ms))
                    })
                })
                .collect()
        };
        for (sid, did, fire_at_ms) in arms {
            self.arm_draft_timer(&sid, &did, fire_at_ms);
        }
    }

    /// Populate the in-memory state from a previously-stored snapshot.
    /// Should be called once at startup, BEFORE any client connects, so the
    /// `Sessions` broadcast on first connect already includes everything.
    /// Skips ordinary write-behind: these rows are already in the DB. Durable
    /// compatibility repairs discovered during restore are written back.
    ///
    /// Without runtime reconciliation, restored sessions are forced to a dead
    /// state. Production startup instead uses
    /// [`Self::restore_reconciling_runtime`], because detached Machine workers
    /// can outlive the controller and authoritatively reclaim a persisted Busy
    /// turn during the bounded reconnect window.
    ///
    /// The persisted status still tells us what it was doing when we died,
    /// and we keep that one bit: a session that was `Busy` (a turn in flight)
    /// becomes [`Status::Interrupted`] — "your last turn never finished" — while
    /// an idle/alive one just becomes `Exited` (dormant, nothing unfinished).
    /// The write-behind store applies the `Busy` write within ms of a turn
    /// starting, so for any turn that ran more than an instant the bit is
    /// durable before a restart (store.rs accepts the sub-ms crash window).
    /// Restore persisted state before Machine runtimes reconnect.
    ///
    /// Persisted Busy sessions retain their Busy/in-flight guard during the
    /// bounded reconnect window. A connected worker snapshot adopts them; the
    /// server later calls [`Self::finalize_runtime_reconciliation`] for any
    /// session that still has no owner. This ordering is what makes normal
    /// control-plane deployment transparent to detached workers.
    pub fn restore_reconciling_runtime(&self, sessions: Vec<RestoredSession>) {
        self.restore_impl(sessions, &[], true, &HashMap::new());
    }

    /// Restore the persisted sidebar folder tree. Session placements ride on
    /// each [`RestoredSession::folder_id`] instead.
    pub fn restore_workspace_orders(&self, orders: Vec<(String, Vec<String>)>) {
        *self.inner.workspace_orders.lock() = orders.into_iter().collect();
    }

    /// Identity links invalidate the owner's inventory independently of the
    /// registry revision. Equal revisions still carry new grouping metadata.
    pub fn announce_preferences(&self, owner: &str, scope: &str, revision: i64) {
        if scope == crate::context_rollover::PREFERENCE_SCOPE {
            self.bump_rollover_policy_epoch();
        }
        {
            let mut all = self.inner.preference_announcements.lock();
            let scopes = all.entry(owner.to_owned()).or_default();
            if scopes
                .get(scope)
                .and_then(serde_json::Value::as_i64)
                .is_some_and(|old| {
                    old > revision || (old == revision && scope != "provider_accounts")
                })
            {
                return;
            }
            scopes.insert(scope.to_owned(), revision.into());
        }
        self.sync_emit(
            "preferences",
            serde_json::json!({owner:{scope:revision}}),
            Vec::new(),
        );
    }

    pub fn announce_draft(&self, owner: &str, metadata: serde_json::Value) {
        let Some(id) = metadata.get("id").and_then(serde_json::Value::as_str) else {
            return;
        };
        let id = id.to_owned();
        {
            let mut announcements = self.inner.draft_announcements.lock();
            let documents = announcements.entry(owner.to_owned()).or_default();
            let newer = documents
                .get(&id)
                .and_then(|previous| previous.get("revision"))
                .and_then(serde_json::Value::as_i64)
                .is_none_or(|previous| {
                    metadata
                        .get("revision")
                        .and_then(serde_json::Value::as_i64)
                        .is_some_and(|revision| revision > previous)
                });
            if !newer {
                return;
            }
            documents.insert(id.clone(), metadata.clone());
        }
        self.sync_emit(
            "drafts",
            serde_json::json!({ owner: { id: metadata } }),
            Vec::new(),
        );
    }

    /// Restore persisted sessions while reconciling detached runtime workers.
    /// A persisted `Busy` row is interrupted only when no matching live worker
    /// exists. This prevents a control-plane deploy from generating a false
    /// interruption marker while the original ACP prompt is still running in
    /// its detached worker.
    #[cfg(test)]
    fn restore_with_workers(&self, sessions: Vec<RestoredSession>, workers: &[WorkerSnapshot]) {
        self.restore_impl(sessions, workers, false, &HashMap::new());
    }

    fn restore_impl(
        &self,
        sessions: Vec<RestoredSession>,
        workers: &[WorkerSnapshot],
        defer_missing_busy: bool,
        cold_projections: &HashMap<String, ColdRestoreProjection>,
    ) {
        let live: HashMap<&str, &WorkerSnapshot> = workers
            .iter()
            .filter(|worker| worker.has_connected_owner())
            .map(|worker| (worker.session_id.as_str(), worker))
            .collect();
        self.seed_restored_ids(&sessions);

        // Sessions whose turn was cut off by the restart (persisted `Busy`).
        // Collected under the lock, marked after it's released — `push` below
        // re-locks `sessions`, so holding the lock here would deadlock.
        let mut interrupted: Vec<String> = Vec::new();
        // Sessions whose pending lists changed during compatibility repair →
        // persist after restore. This includes duplicate-id healing and removal
        // of retired synthetic continuations left by an older controller.
        let mut pending_dirty: Vec<String> = Vec::new();
        // Provider option snapshots are authoritative over persisted selections.
        // Heal values retired by a model/provider upgrade before any worker can
        // replay them, then write the repaired preference object back to storage.
        let mut config_preferences_dirty: Vec<(String, serde_json::Value)> = Vec::new();
        // Ids already seen across ALL sessions — ids must be globally unique so a
        // later cross-session move can't collide. The first occurrence keeps its
        // id; a duplicate (corruption from the old counter-reset bug) gets a fresh
        // one past `max_qid`.
        let mut seen: HashSet<String> = HashSet::new();
        let mut placements: Vec<(String, String)> = Vec::new();
        {
            let mut sessions_lock = self.inner.sessions.lock();
            let mut order = self.inner.order.lock();
            let mut history_reducer = self.inner.history_reducer.lock();
            for r in sessions {
                let RestoredSession {
                    mut meta,
                    mut log,
                    event_count,
                    mut reached_start,
                    next_seq,
                    mut queue,
                    mut drafts,
                    config_options,
                    mut config_preferences,
                    mobile_review_state,
                    folder_id,
                    last_event_at_ms,
                } = r;
                let (mut healed, removed_legacy_continuation) =
                    self.repair_restored_pending(&meta.id, &mut queue, &mut drafts, &mut seen);
                let id = meta.id.clone();
                let explicit =
                    hub_queue::ExplicitIntent::restored(self, &id, &mut queue, &mut healed);
                if reconcile_config_preferences(config_options.as_ref(), &mut config_preferences) {
                    config_preferences_dirty.push((id.clone(), config_preferences.clone()));
                }
                meta.paused = self
                    .setting(&format!(
                        "{}{id}",
                        settings_keys::SESSION_QUEUE_PAUSED_PREFIX
                    ))
                    .and_then(|value| value.as_bool())
                    .unwrap_or(false);
                // An older release may have resumed without a person.
                let pause_needs_person = self.restored_pause_reason(&id);
                meta.paused |= pause_needs_person;
                let cold = cold_projections.get(&id);
                let startup_history_only = cold.map_or_else(
                    || {
                        self.restored_startup_history(
                            &meta,
                            &log,
                            event_count,
                            reached_start,
                            next_seq,
                        )
                    },
                    |projection| projection.startup_history_only,
                );
                let runtime = live.get(id.as_str()).copied();
                let was_busy = meta.status == Status::Busy && runtime.is_none();
                meta.status = runtime_reconciliation::restored_status(
                    meta.status,
                    runtime,
                    defer_missing_busy,
                );
                worker_background::restore_native_thread(&mut meta, runtime);
                if was_busy {
                    if defer_missing_busy {
                        (self.inner.runtime_reconciliation.waiting.lock()).insert(id.clone(), None);
                    } else {
                        interrupted.push(id.clone());
                    }
                }
                if healed || removed_legacy_continuation {
                    pending_dirty.push(id.clone());
                }
                let startup_history_only =
                    startup_history_only && !startup_failure::turn_status(meta.status);
                let history_boundary =
                    context_rollover::HistoryBoundary::from_log(&log, reached_start);
                let log_bytes = session_attention::prepare_restored_log(
                    &mut log,
                    meta.status,
                    self.inner.store_tx.is_some(),
                    &mut reached_start,
                );
                let owner_turn_seq = restored_owner_turn(&log, reached_start);
                let exit_flags = self.restored_exit_flags(&id, meta.status, &log);
                for envelope in &log {
                    let _ = history_reducer.reduce(envelope.clone());
                }
                sessions_lock.insert(
                    id.clone(),
                    Session {
                        worker_background: worker_background::restored(runtime, &mut meta),
                        trash_pending: false,
                        startup_history_only,
                        pending_actions: session_attention::restored(&log, runtime, &mut meta),
                        meta,
                        code_incarnation: code_scope::CodeIncarnation::default(),
                        usage_evidence: None,
                        compaction_usage: context_rollover::CompactionUsage::Idle,
                        history_boundary,
                        machine_lineage: None,
                        runtime_epochs: Default::default(),
                        clear_pending: false,
                        exit_flags,
                        active_turn_id: None,
                        lineage_pins: 0,
                        unpersisted_min_seq: None,
                        handoff_fences: Default::default(),
                        native_fork_staging: self.native_fork_staging(&id),
                        log,
                        cold_tail: cold.map(session_residency::ColdTail::new),
                        history_unavailable: cold.is_some_and(|cold| cold.history_unavailable),
                        output_pause: None,
                        provider_auth_recovery_attempt: None,
                        restored_context_has_user_message: cold
                            .map(|projection| projection.context_has_user_message),
                        log_bytes,
                        event_count,
                        reached_start,
                        next_seq,
                        owner_turn_seq,
                        owner_turn_absent: false,
                        last_activity: restored_last_activity(last_event_at_ms, now_ms()),
                        last_model_activity: None,
                        config_options,
                        config_previews: ConfigPreviews::default(),
                        config_preferences,
                        queue,
                        drafts,
                        editing: None,
                        editing_token: None,
                        editing_epoch: 0,
                        active_turn_compacting: false,
                        deferred_scheduled_drafts: Vec::new(),
                        steer_reservations: self.restored_steer_reservations(&id),
                        in_flight: (defer_missing_busy && was_busy)
                            || runtime.is_some_and(WorkerSnapshot::owns_in_flight_turn),
                        in_flight_epoch: 0,
                        delivery_hold: self.restored_delivery_hold(&id),
                        pause_needs_person,
                        explicit,
                        dispatch_pending: None,
                        durable_handoff_head: None,
                        dispatched_cmids: VecDeque::new(),
                        dispatched_origins: HashMap::new(),
                        dispatched_origin_order: VecDeque::new(),
                        sent_by_hand: VecDeque::new(),
                        pending_echoes: HashMap::new(),
                        pending_echo_order: VecDeque::new(),
                        active_echo: None,
                        restored_last_event_at_ms: last_event_at_ms,
                        pending_retired_dispatches: Vec::new(),
                        committed_parked_cmids: VecDeque::new(),
                        reserved_recovery_cmids: HashSet::new(),
                        in_flight_dispatch_cmids: HashSet::new(),
                        activating_recovery_drafts: hub_queue::LockedDrafts::default(),
                        turn_completion_latched: false,
                        provider_generation_missing: false,
                        lifecycle_epoch: 0,
                        mobile_review: MobileReviewState::from_stored(mobile_review_state),
                        wakeup_generation: 0,
                        pending_wakeup_generation: None,
                        committed_wakeup: None,
                    },
                );
                if let Some(folder_id) = folder_id {
                    placements.push((id.clone(), folder_id));
                }
                order.push(id);
            }
        }
        {
            let mut folders = self.inner.folders.lock();
            for (session_id, folder_id) in placements {
                folders.restore_placement(session_id, folder_id);
            }
        }
        // For each interrupted session: persist the corrected status AND append a
        // permanent timeline marker. The live status is ephemeral — a resume
        // overwrites it — but this Lifecycle entry stays in the log forever, so
        // "this turn was cut off" is visible after the fact too. Idempotent across
        // repeated restarts: the status write-back flips the persisted value off
        // `busy`, so the next restore reads `interrupted` and adds no second marker
        // (only a fresh `busy` → interrupt does).
        for id in interrupted {
            self.record_restart_interruption(&id);
        }
        self.take_rows_as_stored();
        // Persist repaired pending lists so a retired continuation cannot return
        // after another restart and healed ids remain globally unique.
        for id in pending_dirty {
            // A held session cannot show the answers yet.
            if self.history_unavailable(&id).is_none() {
                self.settle_restored_cancels(&id);
            }
            self.emit_pending(&id);
        }
        self.persist_restored_config_preferences(config_preferences_dirty);
    }

    fn persist_restored_config_preferences(&self, dirty: Vec<(String, serde_json::Value)>) {
        let Some(tx) = self.inner.store_tx.as_ref() else {
            return;
        };
        for (session_id, preferences) in dirty {
            let _ = tx.send(StoreWrite::UpdateConfigPreferences {
                session_id,
                preferences,
            });
        }
    }

    /// Reader-first fence shared by snapshots and streamed events. A native
    /// id, config update or permission request cannot adopt an unsupported
    /// environment through the event path while snapshots reject it.
    pub fn accepts_runtime_projection(&self, session_id: &str) -> bool {
        !self
            .inner
            .sessions
            .lock()
            .get(session_id)
            .is_some_and(|session| session.meta.require_runtime_launch().is_err())
    }

    /// A known session whose runtime Machine is not `machine_id`. Unknown IDs
    /// stay false: a Machine may hold workers for sessions the Hub has dropped.
    pub fn session_runs_elsewhere(&self, session_id: &str, machine_id: &str) -> bool {
        self.inner
            .sessions
            .lock()
            .get(session_id)
            .is_some_and(|session| session.meta.machine_id != machine_id)
    }

    /// The newest event sequence already assigned in a session, used as a
    /// managed call's cursor before its prompt is submitted.
    #[must_use]
    pub fn last_event_seq(&self, session_id: &str) -> Option<u64> {
        self.inner
            .sessions
            .lock()
            .get(session_id)
            .map(|s| s.next_seq.saturating_sub(1))
    }

    /// Observe one managed child turn after `after_seq` from the hot log.
    /// Keep the last assistant message, using native message identity where
    /// available. Providers without IDs retain the tool-boundary fallback.
    #[must_use]
    pub fn managed_turn(&self, session_id: &str, after_seq: u64) -> Option<ManagedTurn> {
        let sessions = self.inner.sessions.lock();
        let s = sessions.get(session_id)?;
        let queued = self.has_in_queue(s, |cmid| cmid.starts_with(MANAGED_CALL_CMID_PREFIX));
        let mut turn = ManagedTurn {
            prompted: self.waiting(s).in_flight || queued,
            stop_reason: None,
            final_text: String::new(),
            generated_images: Vec::new(),
            usage: None,
            status: s.meta.status,
        };
        let mut final_text = String::new();
        let mut message_id: Option<&str> = None;
        // The first Antigravity release whose proxy marks late tool events
        // and strips any native copy of the marker.
        let after_answer = s.meta.provider == "antigravity"
            && semver::Version::parse(&s.meta.provider_version)
                .is_ok_and(|version| version >= semver::Version::new(0, 2, 15));
        for entry in s.log.iter().filter(|entry| entry.seq > after_seq) {
            match &entry.event {
                Event::Update { update } => {
                    if crate::managed_calls::media::generated_update(update) {
                        turn.generated_images.push(update.clone());
                    }
                    match update
                        .get("sessionUpdate")
                        .and_then(serde_json::Value::as_str)
                    {
                        Some("user_message_chunk") => turn.prompted = true,
                        Some("agent_message_chunk") => {
                            let next_id =
                                update.get("messageId").and_then(serde_json::Value::as_str);
                            if let Some(next_id) = next_id {
                                if message_id != Some(next_id) {
                                    final_text.clear();
                                }
                                message_id = Some(next_id);
                            }
                            if let Some(text) = update
                                .get("content")
                                .and_then(|content| content.get("text"))
                                .and_then(serde_json::Value::as_str)
                            {
                                final_text.push_str(text);
                            }
                        }
                        // Advisory notices are not part of the reply and may
                        // arrive after it.
                        Some(
                            "agent_thought_chunk"
                            | "usage_update"
                            | "available_commands_update"
                            | "current_mode_update"
                            | "config_option_update"
                            | "notice",
                        )
                        | None => {}
                        // A tool event Antigravity's proxy marks as arriving
                        // after its validated answer does not end it; the
                        // proxy strips any native copy of the marker.
                        Some(_)
                            if after_answer
                                && update.pointer("/_meta/cowboy.dev~1afterAnswer")
                                    == Some(&serde_json::Value::Bool(true)) => {}
                        Some(_) => {
                            final_text.clear();
                            message_id = None;
                        }
                    }
                }
                Event::TurnEnd { stop_reason, usage } => {
                    turn.stop_reason = Some(stop_reason.clone());
                    turn.usage = *usage;
                    break;
                }
                _ => {}
            }
        }
        turn.final_text = final_text;
        Some(turn)
    }

    /// Queue the parent's notice that one of its opted-in managed calls ended.
    /// An idle parent starts a turn; a busy one sees it at its next turn. The
    /// call-scoped id makes a repeated notice a no-op.
    pub fn submit_call_notice(&self, session_id: &str, call_id: &str, text: String) {
        let cmid = format!("{}{call_id}", crate::agent_model::CALL_NOTICE_PREFIX);
        self.submit_automatic(session_id, text, cmid, "managed_call");
    }

    /// Subscribe to the live event stream.
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<Arc<FanoutFrame>> {
        self.inner.tx.sender.subscribe()
    }

    /// Read only the binding fields needed by runtime admission. The reader
    /// runs under the sessions mutex and must not acquire other locks.
    pub(crate) fn read_runtime_binding<T>(
        &self,
        session_id: &str,
        read: impl FnOnce(&SessionMeta) -> T,
    ) -> Option<T> {
        let sessions = self.inner.sessions.lock();
        sessions.get(session_id).map(|session| read(&session.meta))
    }

    /// Product user id stamped on this session. `None` if the session is
    /// unknown or still in the unowned shared pool.
    #[must_use]
    pub fn session_owner_user_id(&self, session_id: &str) -> Option<String> {
        self.read_runtime_binding(session_id, |meta| meta.owner_user_id.clone())
            .flatten()
    }

    /// Whether a live session exists and is stamped for `user_id`.
    #[must_use]
    pub fn owned_by_product_user(&self, session_id: &str, user_id: &str) -> bool {
        self.session_owner_user_id(session_id).as_deref() == Some(user_id)
    }

    /// Per-session info (metadata + live event/queue/draft counts) for the
    /// session-info dialog. `None` for an unknown session.
    #[must_use]
    pub fn session_info(&self, session_id: &str) -> Option<SessionInfo> {
        let sessions = self.inner.sessions.lock();
        let s = sessions.get(session_id)?;
        let mut meta = s.meta.clone();
        meta.worker_pinned = s.worker_background.pinned();
        meta.startup_failed = s.startup_failed();
        meta.history_unavailable = s.history_reason();
        let waits = self.waiting(s);
        meta.paused = waits.paused;
        let view = self.actor_view(session_id);
        Some(SessionInfo {
            meta,
            event_count: s.event_count,
            queue_count: waits.queued,
            drafts_count: view.map_or(s.drafts.len(), |view| view.drafts.len()),
        })
    }

    /// Whether a session is machine-driven and view-only. The WS dispatch
    /// rejects user-driven turns for these; only the backend wake endpoint
    /// (`POST /api/sessions/{id}/prompt`) drives them.
    #[must_use]
    pub fn session_is_system(&self, session_id: &str) -> bool {
        let sessions = self.inner.sessions.lock();
        sessions.get(session_id).is_some_and(|s| s.meta.system)
    }

    /// Drop one offer after its update was applied, together with the
    /// one-shot "update when idle" request that may have caused it.
    pub fn settle_provider_update_offer(&self, session_id: &str) {
        self.inner.provider_update_offers.lock().remove(session_id);
        self.set_provider_update_when_idle(session_id, false);
    }

    /// Whether the user asked this session to adopt the installed Provider
    /// release as soon as it is idle. Persisted; consumed by the update pass.
    #[must_use]
    pub fn provider_update_when_idle(&self, session_id: &str) -> bool {
        self.inner
            .settings
            .lock()
            .get(&format!(
                "{}{session_id}",
                settings_keys::SESSION_PROVIDER_UPDATE_WHEN_IDLE_PREFIX
            ))
            .and_then(serde_json::Value::as_bool)
            == Some(true)
    }

    /// Record or cancel the one-shot request and reflect it in the offer.
    pub fn set_provider_update_when_idle(&self, session_id: &str, when_idle: bool) {
        if self.provider_update_when_idle(session_id) != when_idle {
            self.set_setting(
                format!(
                    "{}{session_id}",
                    settings_keys::SESSION_PROVIDER_UPDATE_WHEN_IDLE_PREFIX
                ),
                serde_json::json!(when_idle),
            );
        }
        let changed = self
            .inner
            .provider_update_offers
            .lock()
            .get_mut(session_id)
            .is_some_and(|offer| {
                let changed = offer.when_idle != when_idle;
                offer.when_idle = when_idle;
                changed
            });
        if changed {
            self.broadcast_session(session_id);
        }
    }

    /// Runtime-owned prompt guard, excluding channel/preflight ownership.
    #[must_use]
    pub fn in_flight_prompt_epoch(&self, session_id: &str) -> Option<u64> {
        self.inner
            .sessions
            .lock()
            .get(session_id)
            .filter(|session| session.in_flight && session.dispatch_pending.is_none())
            .map(|session| session.in_flight_epoch)
    }

    /// Total events held in memory across all live sessions — the event-count
    /// metric for the info panel.
    #[must_use]
    pub fn event_total(&self) -> u64 {
        let sessions = self.inner.sessions.lock();
        sessions.values().map(|s| s.event_count).sum()
    }

    /// Recent log TAIL for a fresh client (last [`SNAPSHOT_TAIL`] events) plus
    /// `reached_start` = whether the tail IS the whole log. Older pages are
    /// fetched on demand over HTTP (`history_page`), not shipped here — a long
    /// session must not re-send its entire history on every connect/reconnect.
    #[must_use]
    pub fn snapshot(&self, session_id: &str) -> Option<(Vec<Envelope>, bool)> {
        let sessions = self.inner.sessions.lock();
        sessions
            .get(session_id)
            .filter(|s| s.cold_tail.is_none())
            .map(|s| session_residency::bounded_snapshot(&s.log, s.reached_start))
    }

    /// Up to [`HISTORY_PAGE`] events older than `before_seq`. Cursor pagination
    /// remains efficient when canonicalization leaves gaps in the durable seqs.
    /// Returns ascending events plus the next cursor and whether the beginning
    /// of the retained in-memory window was reached.
    #[must_use]
    pub fn history_page(
        &self,
        session_id: &str,
        before_seq: u64,
    ) -> Option<(Vec<Envelope>, Option<u64>, bool)> {
        let sessions = self.inner.sessions.lock();
        sessions.get(session_id).map(|s| {
            let end = s.log.partition_point(|e| e.seq < before_seq);
            let count_start = end.saturating_sub(HISTORY_PAGE);
            let candidates = s.log[count_start..end].to_vec();
            let candidate_count = candidates.len();
            let events = bound_history_page(candidates);
            let reached_start =
                s.reached_start && count_start == 0 && events.len() == candidate_count;
            let next_before_seq =
                (!reached_start).then(|| events.first().map_or(before_seq, |event| event.seq));
            (events, next_before_seq, reached_start)
        })
    }

    #[must_use]
    pub fn question_page_before(
        &self,
        session_id: &str,
        before_seq: u64,
    ) -> Option<(Vec<Envelope>, Option<u64>, bool)> {
        let sessions = self.inner.sessions.lock();
        sessions.get(session_id).map(|session| {
            let end = session.log.partition_point(|event| event.seq < before_seq);
            let roots = session.log[..end]
                .iter()
                .enumerate()
                .filter_map(|(index, event)| {
                    let previous_was_user =
                        index > 0 && is_user_message_chunk(&session.log[index - 1]);
                    (is_human_question_chunk(event) && !previous_was_user).then_some(index)
                })
                .collect::<Vec<_>>();
            let Some(&root_index) = roots.last() else {
                return (Vec::new(), None, true);
            };
            // A question page describes one conversational turn. Background
            // terminals may continue to emit after TurnEnd; including that
            // unbounded tail makes a page grow forever and can strand the next
            // bootstrap behind thousands of non-renderable tool deltas.
            let page_end = session.log[root_index..end]
                .iter()
                .position(is_turn_end)
                .map_or(end, |offset| root_index + offset + 1);
            let events = session.log[root_index..page_end].to_vec();
            let reached_start = roots.len() == 1 && session.reached_start;
            let next_before_seq = (!reached_start).then_some(session.log[root_index].seq);
            (events, next_before_seq, reached_start)
        })
    }

    #[must_use]
    pub fn question_page_summaries(
        &self,
        session_id: &str,
        before_seq: Option<u64>,
        limit: usize,
    ) -> Option<(Vec<QuestionPageSummary>, Option<u64>, usize, bool)> {
        let sessions = self.inner.sessions.lock();
        sessions.get(session_id).map(|session| {
            let roots = session
                .log
                .iter()
                .enumerate()
                .filter_map(|(index, envelope)| {
                    let previous_was_user =
                        index > 0 && is_user_message_chunk(&session.log[index - 1]);
                    (is_human_question_chunk(envelope) && !previous_was_user).then_some(envelope)
                })
                .collect::<Vec<_>>();
            let end = before_seq.map_or(roots.len(), |cursor| {
                roots.partition_point(|envelope| envelope.seq < cursor)
            });
            let start = end.saturating_sub(limit);
            let pages = roots[start..end]
                .iter()
                .enumerate()
                .map(|(offset, envelope)| {
                    let ordinal = u64::try_from(start + offset + 1).unwrap_or(u64::MAX);
                    QuestionPageSummary {
                        id: envelope.seq,
                        title: question_summary_title(question_chunk_text(envelope), ordinal),
                        ordinal,
                    }
                })
                .collect();
            let next_before_seq = (start > 0).then_some(roots[start].seq);
            (pages, next_before_seq, roots.len(), session.reached_start)
        })
    }

    #[must_use]
    pub fn question_page_at(&self, session_id: &str, root_seq: u64) -> Option<Vec<Envelope>> {
        let sessions = self.inner.sessions.lock();
        sessions.get(session_id).and_then(|session| {
            let root_index = session
                .log
                .iter()
                .position(|envelope| envelope.seq == root_seq)?;
            let envelope = &session.log[root_index];
            let previous_was_user =
                root_index > 0 && is_user_message_chunk(&session.log[root_index - 1]);
            if !is_human_question_chunk(envelope) || previous_was_user {
                return None;
            }
            let next_root = (root_index + 1..session.log.len())
                .find(|&index| {
                    is_human_question_chunk(&session.log[index])
                        && !is_user_message_chunk(&session.log[index - 1])
                })
                .unwrap_or(session.log.len());
            let end = session.log[root_index..next_root]
                .iter()
                .position(is_turn_end)
                .map_or(next_root, |offset| root_index + offset + 1);
            Some(session.log[root_index..end].to_vec())
        })
    }

    /// Register a new session in `Starting` state and broadcast the new list.
    #[cfg(any(test, feature = "test-support"))]
    pub fn create_local_session(
        &self,
        id: String,
        provider: String,
        cwd: String,
        title: String,
        origin: SessionOrigin,
        system: bool,
    ) {
        self.create_session(SessionRegistration {
            id,
            provider,
            provider_version: String::new(),
            provider_generation_digest: String::new(),
            provider_account_id: crate::provider_account::ProviderAccountId::default(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: "local".to_owned(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: None,
            cwd,
            title,
            origin,
            system,
            owner_user_id: None,
            owner_username: None,
        });
    }

    /// Register a session on a specific stable machine identity.
    pub fn create_session(&self, registration: SessionRegistration) {
        self.project_new_session(Self::prepare_session(registration), true);
    }

    /// Construct metadata without publishing it or enqueuing a database write.
    pub fn prepare_session(registration: SessionRegistration) -> SessionMeta {
        let SessionRegistration {
            id,
            provider,
            provider_account_id,
            provider_version,
            provider_generation_digest,
            provider_auth_generation,
            provider_behavior,
            machine_id,
            workspace_id,
            workspace_name,
            workspace_source_path,
            execution_binding,
            cwd,
            title,
            origin,
            system,
            owner_user_id,
            owner_username,
        } = registration;
        SessionMeta {
            active_agent_no: 1,
            agent_count: 1,
            continued_from: None,
            handoff_resumed: false,
            forked_from: None,
            parent_session_id: None,
            sidebar_parent_id: None,
            trashed_with: None,
            trash_kept: false,
            parent_relation: None,
            delegation_task_id: None,
            startup_failed: false,
            history_unavailable: None,
            sidebar_detached: false,
            trigger: None,
            id: id.clone(),
            created_at_ms: Some(session_ids::next_creation_time_ms()),
            provider,
            provider_account_id,
            provider_version,
            provider_generation_digest,
            provider_auth_generation,
            provider_behavior,
            machine_id,
            workspace_id,
            workspace_name,
            workspace_source_path,
            execution_binding,
            cwd,
            title,
            status: Status::Starting,
            origin,
            agent_session_id: None,
            paused: false,
            closing: false,
            system,
            subagent_parent_id: None,
            subagent_policy: None,
            swarm_id: None,
            swarm_coordinator_id: None,
            swarm_member_id: None,
            swarm_member_name: None,
            swarm_policy: None,
            workflow_id: None,
            workflow_parent_id: None,
            workflow_agent_id: None,
            workflow_agent_policy: None,
            context_used: 0,
            context_size: 0,
            usage: None,
            awaiting: None,
            attention: Default::default(),
            background_tasks: 0,
            passive_background_tasks: 0,
            worker_pinned: false,
            supports_current_turn: false,
            btw: None,
            wrap_up_steering: false,
            recoverable_live_worker: false,
            provider_update: None,
            provider_update_available: None,
            resource_wait: None,
            resource_wait_kind: None,
            resource_wait_action: None,
            prompts_held_mark: None,
            next_schedule_ms: None,
            owner_user_id,
            owner_username,
            trashed_at_ms: None,
        }
    }

    /// Only for a committed row, with current account admission held by caller.
    /// Refuse a collision rather than replacing live transcript/runtime state.
    pub fn project_persisted_session(&self, meta: SessionMeta) -> bool {
        self.project_new_session(meta, false)
    }

    fn project_new_session(&self, mut meta: SessionMeta, persist: bool) -> bool {
        self.apply_persisted_child_identity(&mut meta);
        let id = meta.id.clone();
        // Managed children take only their parent's preset.
        let config_preferences = if meta
            .execution_binding
            .as_ref()
            .is_some_and(|binding| binding.managed().is_some())
        {
            serde_json::json!({})
        } else {
            default_config_preferences(&meta.provider, meta.provider_behavior.as_ref())
        };
        {
            let mut sessions = self.inner.sessions.lock();
            if sessions.contains_key(&id) {
                return false;
            }
            self.inner.reserved_session_ids.lock().insert(id.clone());
            let mut order = self.inner.order.lock();
            sessions.insert(
                id.clone(),
                Session {
                    worker_background: Default::default(),
                    trash_pending: false,
                    startup_history_only: !startup_failure::turn_status(meta.status),
                    pending_actions: Default::default(),
                    meta: meta.clone(),
                    code_incarnation: code_scope::CodeIncarnation::default(),
                    usage_evidence: None,
                    compaction_usage: context_rollover::CompactionUsage::Idle,
                    history_boundary: context_rollover::HistoryBoundary::Known(None),
                    machine_lineage: None,
                    runtime_epochs: Default::default(),
                    clear_pending: false,
                    exit_flags: stop::State::default(),
                    active_turn_id: None,
                    lineage_pins: 0,
                    unpersisted_min_seq: None,
                    handoff_fences: Default::default(),
                    native_fork_staging: self.native_fork_staging(&id),
                    log: Vec::new(),
                    cold_tail: None,
                    history_unavailable: false,
                    output_pause: None,
                    provider_auth_recovery_attempt: None,
                    restored_context_has_user_message: None,
                    log_bytes: 0,
                    event_count: 0,
                    reached_start: true,
                    next_seq: 0,
                    owner_turn_seq: None,
                    owner_turn_absent: false,
                    last_activity: std::time::Instant::now(),
                    last_model_activity: None,
                    config_options: None,
                    config_previews: ConfigPreviews::default(),
                    config_preferences: config_preferences.clone(),
                    queue: Vec::new(),
                    drafts: Vec::new(),
                    editing: None,
                    editing_token: None,
                    editing_epoch: 0,
                    active_turn_compacting: false,
                    deferred_scheduled_drafts: Vec::new(),
                    steer_reservations: HashMap::new(),
                    in_flight: false,
                    in_flight_epoch: 0,
                    delivery_hold: None,
                    pause_needs_person: false,
                    explicit: hub_queue::ExplicitIntent::default(),
                    dispatch_pending: None,
                    durable_handoff_head: None,
                    dispatched_cmids: VecDeque::new(),
                    dispatched_origins: HashMap::new(),
                    dispatched_origin_order: VecDeque::new(),
                    sent_by_hand: VecDeque::new(),
                    pending_echoes: HashMap::new(),
                    pending_echo_order: VecDeque::new(),
                    active_echo: None,
                    restored_last_event_at_ms: None,
                    pending_retired_dispatches: Vec::new(),
                    committed_parked_cmids: VecDeque::new(),
                    reserved_recovery_cmids: HashSet::new(),
                    activating_recovery_drafts: hub_queue::LockedDrafts::default(),
                    in_flight_dispatch_cmids: HashSet::new(),
                    turn_completion_latched: false,
                    provider_generation_missing: false,
                    lifecycle_epoch: 0,
                    mobile_review: MobileReviewState::default(),
                    wakeup_generation: 0,
                    pending_wakeup_generation: None,
                    committed_wakeup: None,
                },
            );
            order.push(id.clone());
            drop(order);
            if let Some(tx) = self.inner.store_tx.as_ref() {
                if persist {
                    let _ = tx.send(StoreWrite::InsertSession(Box::new(meta)));
                }
                if config_preferences
                    .as_object()
                    .is_some_and(|preferences| !preferences.is_empty())
                    && !self.is_actor_session(&id)
                {
                    let _ = tx.send(StoreWrite::UpdateConfigPreferences {
                        session_id: id.clone(),
                        preferences: config_preferences,
                    });
                }
            }
            // Ordinary inserts publish under the insertion lock. A staged
            // creation publishes under the same lock after sidebar placement.
            if !self.inner.tx.creating.lock().contains(&id) {
                self.broadcast_session_locked(&sessions, &id);
            }
        }
        true
    }

    /// Remove a session entirely. Drops its event log and broadcasts the
    /// updated session list. Returns `true` if a session was actually
    /// removed. Note: this does NOT touch the supervisor — callers must
    /// also call [`crate::supervisor::Supervisor::delete_session`] (or the
    /// agent thread will linger uselessly until its rx is dropped on
    /// process shutdown).
    pub fn delete_session(&self, session_id: &str) -> bool {
        !self.is_actor_session(session_id) && self.remove_session(session_id, true)
    }

    /// Remove a session after a caller-owned durable transaction has already
    /// recorded its deletion and absolute purge deadline.
    pub fn detach_session(&self, session_id: &str) -> bool {
        self.remove_session(session_id, false)
    }

    fn remove_session(&self, session_id: &str, persist: bool) -> bool {
        let removed_owner = {
            let mut sessions = self.inner.sessions.lock();
            if self.agent_advance_reserved(session_id) {
                return false;
            }
            let mut order = self.inner.order.lock();
            let before = session_parent::sidebar_roots(&sessions);
            let removed_owner = sessions.remove(session_id).map(|session| {
                self.remember_purged_continuation(&session.meta);
                session.meta.owner_user_id
            });
            order.retain(|id| id != session_id);
            self.inner.folders.lock().forget_session(session_id);
            drop(order);
            if removed_owner.is_some() {
                self.forget_actor(session_id);
                self.inner.history_reducer.lock().clear_session(session_id);
                self.reproject_sidebar_parents(&mut sessions, before, None);
            }
            removed_owner
        };
        if let Some(owner_user_id) = removed_owner {
            self.inner.background.lock().remove(session_id);
            self.inner
                .provider_reload_rollbacks
                .lock()
                .remove(session_id);
            self.forget_sync_states(session_id);
            if persist && let Some(tx) = self.inner.store_tx.as_ref() {
                if self.output_is_abandoned(session_id) {
                    self.mark_output(session_id, MovedMark::Abandon);
                }
                let _ = tx.send(StoreWrite::DeleteSession(session_id.to_owned()));
            }
            for prefix in settings_keys::SESSION_STATE_PREFIXES {
                let key = format!("{prefix}{session_id}");
                if self.setting(&key).is_some() {
                    self.set_setting(key, serde_json::Value::Null);
                }
            }
            self.broadcast_session_removed(session_id, owner_user_id);
            true
        } else {
            false
        }
    }

    pub fn rename_session(&self, session_id: &str, title: String) {
        if self.actor_renames(session_id, &title, None) {
            return;
        }
        {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return;
            };
            s.meta.title.clone_from(&title);
        }
        if let Some(tx) = self.inner.store_tx.as_ref() {
            let _ = tx.send(StoreWrite::UpdateTitle {
                session_id: session_id.to_owned(),
                title,
            });
        }
        self.broadcast_session(session_id);
    }

    /// Bind admin validation to this Service's immutable startup selection.
    pub fn select_admin_cardea_issuer(&self, issuer: Option<&str>) {
        let active = self
            .inner
            .admin_cardea_issuer
            .get_or_init(|| issuer.map(str::to_owned));
        assert_eq!(
            active.as_deref(),
            issuer,
            "Cardea selection changed during startup"
        );
    }

    pub fn admin_cardea_issuer(&self) -> Option<&str> {
        self.inner.admin_cardea_issuer.get()?.as_deref()
    }

    /// Run `f` while holding the internal settings mutex. Callers must not await
    /// or lock sessions: queue admission orders sessions before settings.
    pub fn with_settings_mut<R>(
        &self,
        f: impl FnOnce(&mut HashMap<String, serde_json::Value>) -> R,
    ) -> R {
        let mut settings = self.inner.settings.lock();
        product_permissions::mutate(self, &mut settings, f)
    }

    /// Snapshot internal settings for authenticated admin reads.
    #[must_use]
    pub fn settings_snapshot(&self) -> HashMap<String, serde_json::Value> {
        #[cfg(any(test, feature = "test-support"))]
        self.inner
            .full_settings_snapshots
            .fetch_add(1, Ordering::Relaxed);
        self.inner.settings.snapshot()
    }

    /// Count explicit materializations of broad Controller read projections
    /// in deterministic workload tests. Not present in production builds.
    #[cfg(any(test, feature = "test-support"))]
    pub fn full_snapshot_read_counts(&self) -> (u64, u64) {
        (
            self.inner.full_settings_snapshots.load(Ordering::Relaxed),
            self.inner
                .full_session_list_snapshots
                .load(Ordering::Relaxed),
        )
    }

    /// One internal setting; JSON null means absent.
    pub fn setting(&self, key: &str) -> Option<serde_json::Value> {
        let [value] = self.settings_at([key]);
        value.filter(|value| !value.is_null())
    }

    /// The stored values of `keys` as of one moment, without copying the rest.
    /// Unlike [`Self::setting`] this returns a stored null as it is.
    #[must_use]
    pub fn settings_at<const N: usize>(&self, keys: [&str; N]) -> [Option<serde_json::Value>; N] {
        self.inner.settings.read(keys)
    }

    /// Restore internal auth/admin state before the HTTP server starts.
    pub fn load_settings(&self, entries: Vec<(String, serde_json::Value)>) {
        self.with_settings_mut(|settings| settings.extend(entries));
    }

    /// Insert one setting while the caller holds the settings mutex.
    pub fn commit_setting_locked(
        settings: &mut HashMap<String, serde_json::Value>,
        key: String,
        value: serde_json::Value,
    ) -> HashMap<String, serde_json::Value> {
        settings.insert(key, value);
        settings.clone()
    }

    /// Persist an internal setting after the settings lock has been dropped.
    pub fn publish_setting(
        &self,
        key: String,
        value: serde_json::Value,
        _snapshot: HashMap<String, serde_json::Value>,
    ) {
        // The store rejects unregistered keys deterministically; enqueueing
        // one would only exhaust retries and mark persistence degraded.
        let persisted = settings_keys::is_persisted_setting_key(&key);
        debug_assert!(
            persisted,
            "Hub setting {key:?} is not registered in core::settings_keys"
        );
        if !persisted {
            tracing::error!(key, "refusing to persist an unregistered Hub setting");
        } else if let Some(tx) = self.inner.store_tx.as_ref() {
            let _ = tx.send(StoreWrite::PutSetting { key, value });
        }
        // Settings is a compatibility tombstone. Never expose internal auth or
        // admin state to product clients.
        self.fanout(Outbound::Settings {
            settings: HashMap::new(),
        });
    }

    /// Persist one internal setting and publish the empty compatibility snapshot.
    pub fn set_setting(&self, key: String, value: serde_json::Value) {
        let snapshot = self.with_settings_mut(|settings| {
            Self::commit_setting_locked(settings, key.clone(), value.clone())
        });
        self.publish_setting(key, value, snapshot);
    }

    /// Close the queue admission race before awaiting a durable context edit.
    /// Messages arriving during the write remain queued, including schedules.
    pub fn begin_context_edit(
        &self,
        id: &str,
        _allow_queued: bool,
    ) -> Result<ContextEditGuard, String> {
        let sessions = self.inner.sessions.lock();
        let session = sessions.get(id).ok_or("Session unavailable")?;
        let waiting = self.waiting(session);
        if self.agent_advance_reserved(id) || waiting.leaving || waiting.delivery_held {
            return Err("Wait for the current submission, or clear the pending context to release queued messages".into());
        }
        if !self.inner.context_edits.lock().insert(id.to_owned()) {
            return Err("A context edit is already being saved".into());
        }
        Ok(ContextEditGuard {
            hub: self.clone(),
            id: id.to_owned(),
        })
    }

    fn context_allows_dispatch(&self, id: &str, cmid: Option<&str>) -> bool {
        !self.agent_advance_reserved(id)
            && !self.is_left_out(id)
            && !self.inner.context_edits.lock().contains(id)
            && crate::session_context::allows_dispatch(self, id, cmid)
    }

    pub fn has_queued_cmid(&self, id: &str, cmid: &str) -> bool {
        let sessions = self.inner.sessions.lock();
        (sessions.get(id)).is_some_and(|s| self.has_in_queue(s, |queued| queued == cmid))
    }

    pub fn context_state_changed(&self, id: &str) {
        self.try_drain(id);
    }

    pub fn set_resource_wait(&self, session_id: &str, reason: Option<String>) {
        let changed = {
            let mut sessions = self.inner.sessions.lock();
            if let Some(s) = sessions.get_mut(session_id)
                && s.meta.resource_wait != reason
            {
                s.meta.resource_wait_kind = reason.as_deref().and_then(wait_reason::kind);
                s.meta.resource_wait = reason;
                true
            } else {
                false
            }
        };
        if changed {
            self.broadcast_session(session_id);
        }
    }

    /// Manually PAUSE / RESUME the queue drain (the user's ⏸ toggle). Pausing
    /// holds the auto-drain (`drain_head` returns early on `paused`) WITHOUT
    /// touching the running turn — it finishes normally; only the next queued
    /// message is held. Resuming kicks the drain (which still waits for any
    /// in-flight turn to end, then advances). Persisted and broadcast so every
    /// terminal and a restarted Controller retain the user's decision.
    /// It does not end a pause that waits for a person.
    pub fn set_paused(&self, session_id: &str, paused: bool) {
        self.pause_or_resume(session_id, paused, false);
    }

    fn pause_or_resume(&self, session_id: &str, paused: bool, by_person: bool) {
        if self.refuses_actor(session_id, None) {
            return;
        }
        let (changed, revive_hibernated) = {
            let mut sessions = self.inner.sessions.lock();
            match sessions.get_mut(session_id) {
                Some(s) if s.pause_needs_person && !by_person => (false, false),
                // The release of a restored session leaves it paused.
                Some(s) if !paused && s.waits_after_restore() => (false, false),
                Some(s) if s.meta.paused != paused => {
                    s.meta.paused = paused;
                    self.set_setting(
                        format!("{}{session_id}", settings_keys::SESSION_QUEUE_PAUSED_PREFIX),
                        serde_json::Value::Bool(paused),
                    );
                    // After the pause: what is stored in between still holds.
                    if std::mem::take(&mut s.pause_needs_person) {
                        self.set_setting(
                            format!("{}{session_id}", settings_keys::SESSION_PAUSE_REASON_PREFIX),
                            serde_json::Value::Null,
                        );
                    }
                    (
                        true,
                        s.exit_flags.may_revive() && s.meta.status == Status::Exited,
                    )
                }
                _ => (false, false),
            }
        };
        if changed {
            self.broadcast_session(session_id);
            if !paused {
                self.drain_head(session_id, revive_hibernated, false, None);
            }
        }
    }

    /// Record support from the exact live worker, without adding transcript rows.
    pub fn set_current_turn_support(
        &self,
        session_id: &str,
        supported: bool,
        btw: Option<crate::runtime_wire::BtwCapabilities>,
    ) {
        let changed = {
            let mut sessions = self.inner.sessions.lock();
            match sessions.get_mut(session_id) {
                Some(s) if s.meta.supports_current_turn != supported || s.meta.btw != btw => {
                    s.meta.supports_current_turn = supported;
                    s.meta.btw = btw;
                    true
                }
                _ => false,
            }
        };
        if changed {
            self.broadcast_session(session_id);
        }
    }
    // --- Generic optimistic-sync channel (Cowboy state-sync arbiter) --------
    // The daemon is the arbiter for each synced `state`. A mutation is applied to
    // the TYPED source of truth (SessionMeta / order list); the patch carries the
    // state's DERIVED json value. No bespoke per-state wire — one Sync/SyncPatch.

    /// Auto-name a session from its first prompt, but ONLY while the title is
    /// still the creation-time default (`provider · cwd`). The agent never
    /// pushes a title over ACP, so cowboy derives one itself; gating on the
    /// default makes this fire once (a later prompt sees a non-default title)
    /// and never clobber a manual rename. Check + write under one lock so a
    /// concurrent rename can't race it.
    pub fn auto_title(&self, session_id: &str, title: String) {
        {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return;
            };
            let default = format!("{} · {}", s.meta.provider, s.meta.cwd);
            if s.meta.title != default {
                return; // manually renamed or already auto-titled
            }
            if self.actor_renames(session_id, &title, Some(default)) {
                return;
            }
            s.meta.title.clone_from(&title);
        }
        if let Some(tx) = self.inner.store_tx.as_ref() {
            let _ = tx.send(StoreWrite::UpdateTitle {
                session_id: session_id.to_owned(),
                title,
            });
        }
        self.broadcast_session(session_id);
    }

    /// Retarget a Cowboy session to a replacement checkout while preserving its
    /// transcript, queue, Cowboy id, and native agent session id. A creation-time
    /// default title follows the cwd; user-authored and auto-derived titles do not.
    pub fn update_session_cwd(&self, session_id: &str, cwd: String) -> Result<(), String> {
        let title = {
            let mut sessions = self.inner.sessions.lock();
            let session = sessions
                .get_mut(session_id)
                .ok_or_else(|| format!("unknown session {session_id:?}"))?;
            if session.meta.cwd == cwd {
                return Ok(());
            }
            if session.meta.execution_binding.is_some() {
                return Err(
                    "bound execution environment requires an atomic workspace change".into(),
                );
            }
            let default_title = format!("{} · {}", session.meta.provider, session.meta.cwd);
            let title = (session.meta.title == default_title)
                .then(|| format!("{} · {cwd}", session.meta.provider))
                .filter(|title| !self.actor_renames(session_id, title, Some(default_title)));
            session.meta.cwd.clone_from(&cwd);
            session.code_incarnation = code_scope::CodeIncarnation::default();
            if let Some(title) = &title {
                session.meta.title.clone_from(title);
            }
            title
        };
        if let Some(tx) = self.inner.store_tx.as_ref() {
            let _ = tx.send(StoreWrite::UpdateCwd {
                session_id: session_id.to_owned(),
                cwd,
                title,
            });
        }
        self.broadcast_session(session_id);
        Ok(())
    }

    /// Publish a prepared binding only after its compare-and-set has committed
    /// to storage. No intermediate runtime-local metadata is ever observable.
    pub fn accept_execution_binding(
        &self,
        session_id: &str,
        expected: &crate::execution_environment::ExecutionBinding,
        prepared: crate::execution_environment::ExecutionBinding,
        resolved_source: Option<&str>,
    ) -> Result<(), String> {
        {
            let mut sessions = self.inner.sessions.lock();
            let session = sessions
                .get_mut(session_id)
                .ok_or("session no longer exists")?;
            if session.meta.execution_binding.as_ref() != Some(expected) {
                return Err("execution preparation changed".into());
            }
            let binding = prepared.for_runtime(&session.meta.machine_id, &session.meta.cwd)?;
            if !expected.preparation().is_some_and(|mut intent| {
                if intent.validate().is_err() {
                    return false;
                }
                // Only the owning Machine's discovery reply may provide
                // this physical source. The durable intent remains the
                // exact CAS identity and every other field stays fenced.
                if let Some(source) = resolved_source {
                    intent.source_path = source.to_owned();
                }
                intent.accepts(&binding)
            }) {
                return Err("prepared execution environment does not match the session".into());
            }
            let mut candidate = session.meta.clone();
            candidate.execution_binding = Some(prepared);
            candidate.require_runtime_launch()?;
            session.meta = candidate;
            session.code_incarnation = code_scope::CodeIncarnation::default();
        }
        self.broadcast_session(session_id);
        Ok(())
    }

    /// Publish a storage-CASed maintenance transition without changing the
    /// native conversation, prompts, Provider, authentication or workspace.
    pub fn accept_execution_recovery(
        &self,
        session_id: &str,
        expected: &crate::execution_environment::ExecutionBinding,
        next: crate::execution_environment::ExecutionBinding,
    ) -> Result<(), String> {
        {
            let mut sessions = self.inner.sessions.lock();
            let session = sessions
                .get_mut(session_id)
                .ok_or("session no longer exists")?;
            if session.meta.execution_binding.as_ref() != Some(expected) {
                return Err("execution recovery changed".into());
            }
            let valid = match (
                expected.decode(),
                next.recovery(),
                expected.recovery(),
                next.decode(),
            ) {
                (Ok(previous), Some(intent), _, _) => intent.previous == previous,
                (_, _, Some(intent), Ok(binding)) => intent.accepts(&binding),
                _ => false,
            };
            if !valid {
                return Err("invalid execution recovery transition".into());
            }
            session.meta.execution_binding = Some(next);
            session.code_incarnation = code_scope::CodeIncarnation::default();
        }
        self.broadcast_session(session_id);
        Ok(())
    }

    /// Prepare a session for a fresh-context worker replacement.
    ///
    /// Forget the resumable agent id so the next spawn uses `session/new`, and
    /// release the old worker's in-flight guard. A prompt still owned by the
    /// dispatcher has not reached that worker: retain its guard across reset so
    /// a newer queued prompt cannot overtake asynchronous preflight. Once handed
    /// to a runtime, its normal completion releases the guard.
    ///
    /// Context usage and background work describe the discarded agent context.
    /// A fresh agent reports usage only after its first model turn, and a
    /// dormant session has no worker snapshot to re-seed it, so leaving them
    /// here would keep the old context ring and Usage panel after Clear.
    pub fn prepare_context_reset(&self, session_id: &str) {
        self.reset_context(session_id, true);
    }

    /// [`Self::prepare_context_reset`]; `persist: false` when a user Clear has
    /// already committed the native id's removal with its transcript. Returns
    /// the fence it recorded in memory.
    fn reset_context(&self, session_id: &str, persist: bool) -> (String, serde_json::Value) {
        // Clearing a fork, even before its first launch, discards the copy.
        self.discard_native_fork(session_id);
        let guard = self.runtime_projection_exclusive();
        let mut discarded = None;
        let usage_changed = {
            let mut sessions = self.inner.sessions.lock();
            sessions.get_mut(session_id).is_some_and(|s| {
                discarded = s.meta.agent_session_id.take();
                s.runtime_epochs.advance();
                self.discard_flight(session_id, s);
                let background_changed = s.reset_worker_background(false);
                let changed = s.meta.context_used != 0
                    || s.meta.context_size != 0
                    || s.meta.usage.is_some()
                    || background_changed;
                s.meta.context_used = 0;
                s.meta.context_size = 0;
                s.meta.usage = None;
                s.usage_evidence = None;
                s.compaction_usage = context_rollover::CompactionUsage::Idle;
                // Queued under the session lock, ordered with usage writes.
                if changed && let Some(tx) = self.inner.store_tx.as_ref() {
                    let _ = tx.send(StoreWrite::UpdateSessionUsage {
                        session_id: session_id.to_owned(),
                        usage: None,
                    });
                }
                changed
            })
        };
        let cleared_native_id = discarded.is_some();
        let (fence_key, fence) = self.record_cleared_native(session_id, discarded);
        if persist && let Some(tx) = self.inner.store_tx.as_ref() {
            let _ = tx.send(StoreWrite::ClearAgentSession {
                session_id: session_id.to_owned(),
                fence_key: fence_key.clone(),
                fence: fence.clone(),
            });
        }
        drop(guard);
        if usage_changed || cleared_native_id {
            self.broadcast_session(session_id);
        }
        (fence_key, fence)
    }

    /// Destructively clear one session's transcript while keeping its sequence
    /// watermark monotonic, so delayed clients cannot collide with old seq ids.
    pub fn clear_transcript(&self, session_id: &str) {
        let turn_lost = self.owner_turn_lost(session_id);
        self.apply_owner_turn_lost(turn_lost.clone());
        self.clear_transcript_memory(session_id);
        if let Some(tx) = self.inner.store_tx.as_ref() {
            // One transaction with the native id's removal and its fence: a
            // failed write keeps both the transcript and the old context.
            let _ = tx.send(StoreWrite::ClearEvents {
                session_id: session_id.to_owned(),
                calls_before_ms: chrono::Utc::now().timestamp_millis(),
                fence: Some(self.cleared_fence(session_id)),
                ack_id: None,
                turn_lost,
                cleared_worker: None,
            });
        }
    }

    fn clear_transcript_memory(&self, session_id: &str) {
        {
            let mut sessions = self.inner.sessions.lock();
            let Some(session) = sessions.get_mut(session_id) else {
                return;
            };
            self.restart_history_cleared(session_id, session);
            session.clear_transcript_tail();
            self.inner.history_reducer.lock().clear_session(session_id);
            // Under the lock, so that it stands exactly between the rows before
            // the Clear and those after it.
            self.end_ledger_clear(session_id, session, true);
        }
        if let Some(ledger) = self.inner.background.lock().get_mut(session_id) {
            ledger.marks.clear();
            ledger.latest.clear();
        }
    }

    /// Drop a `context_cleared` marker into a session's timeline so every client
    /// renders a "conversation cleared" divider. Pushed as a normal ACP-shaped
    /// `update` (the frontend's `derive` maps `sessionUpdate: "context_cleared"`
    /// to a divider item); `at` is unix-ms for the divider's timestamp.
    pub fn mark_context_cleared(&self, session_id: &str) {
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        self.push(
            session_id,
            Event::Update {
                update: serde_json::json!({
                    "sessionUpdate": crate::context_rollover::CLEAR_UPDATE,
                    "at": at,
                }),
            },
        );
    }

    /// Update a session's status, emit a `Lifecycle` event, refresh the list.
    pub fn set_status(&self, session_id: &str, status: Status, detail: Option<String>) {
        let _ = self.set_status_if_revision(session_id, None, status, detail);
    }

    /// Return the status plus the monotonic identity of its current lifecycle
    /// edge. A force-cancel watchdog captures this before sending Cancel.
    #[must_use]
    pub fn status_revision(&self, session_id: &str) -> Option<(Status, u64)> {
        self.inner
            .sessions
            .lock()
            .get(session_id)
            .map(|session| (session.meta.status, session.lifecycle_epoch))
    }

    /// Update a session only if both its status and lifecycle identity still
    /// match `expected`. Passing `None` accepts any current revision.
    pub fn set_status_if_revision(
        &self,
        session_id: &str,
        expected: Option<(Status, u64)>,
        mut status: Status,
        mut detail: Option<String>,
    ) -> bool {
        let settled_update = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return false;
            };
            if s.cold_tail.is_some() {
                tracing::error!(session_id, "lifecycle ingress requires resident admission");
                return false;
            }
            let was = s.meta.status;
            if expected.is_some_and(|expected| expected != (was, s.lifecycle_epoch)) {
                return false;
            }
            if hub_events::idle_sandbox_loss(was, s.in_flight, status, detail.as_deref()) {
                (status, detail) = (Status::Exited, None);
            }
            let Some(stop) = Self::stop_after(s, was, status, detail.as_deref()) else {
                let changed = Self::stopped_after_failure(s);
                let report = Self::status_report(s, was, status, detail.as_deref());
                self.tell_actor(session_id, report);
                if !s.in_flight {
                    self.tell_actor_over(session_id, s.in_flight_epoch);
                }
                drop(sessions);
                if changed {
                    self.broadcast_session(session_id);
                }
                return true;
            };
            let (from, to) = (rule_status(was), rule_status(status));
            // Before `s` changes: a report says what the status became.
            let report = Self::status_report(s, was, status, detail.as_deref());
            let over = Self::settle_flight(s, flight::Command::StatusChanged { from, to });
            // Such a repeat comes with every step of a turn, and changes nothing
            // unless a prompt waits.
            let steady = from == to
                && (status == Status::Busy
                    || (status == Status::Running && self.waiting(s).queued == 0));
            if !steady {
                self.tell_actor(session_id, report);
            }
            if over.is_some_and(|over| over.freed) {
                self.tell_actor_over(session_id, s.in_flight_epoch);
            }
            self.advance_restart_epoch(session_id, s, status, detail.as_deref());
            // Background work belongs to one live worker. A recoverable Crashed
            // hold keeps that worker, so only a restart or exit clears it.
            s.sync_worker_background_for_status(status);
            let settled_update = (status != Status::Starting)
                .then(|| s.meta.provider_update.take())
                .flatten()
                .map(|update| {
                    (
                        update,
                        s.meta.machine_id.clone(),
                        s.meta.provider.clone(),
                        s.meta.provider_generation_digest.clone(),
                    )
                });
            let auto_revive_exit = self.settle_stop(session_id, s, stop);
            s.meta.recoverable_live_worker = false;
            self.observe_provider_auth_recovery_transition(s, was, status);
            s.meta.status = status;
            s.startup_history_only &= !startup_failure::turn_status(status);
            let ended = self.reload_ended_by(session_id, status);
            (settled_update, auto_revive_exit, was != status, ended)
        };
        let (settled_update, auto_revive_exit, changed, ended_reload) = settled_update;
        self.end_reload(session_id, status, ended_reload);
        if let Some((update, machine, provider, digest)) = settled_update {
            let elapsed_ms = now_ms().saturating_sub(update.started_at_ms);
            if status == Status::Crashed {
                tracing::warn!(
                    session = %session_id, %machine, from = %update.from, to = %update.to,
                    automatic = update.automatic, elapsed_ms,
                    detail = detail.as_deref().unwrap_or_default(),
                    "Provider update left the session crashed"
                );
                if update.automatic {
                    self.record_automatic_update_failure(session_id, &machine, &provider, &digest);
                }
            } else {
                tracing::info!(
                    session = %session_id, %machine, from = %update.from, to = %update.to,
                    automatic = update.automatic, elapsed_ms, ?status,
                    "Provider update finished"
                );
                self.inner
                    .automatic_update_failed_sessions
                    .lock()
                    .remove(session_id);
            }
        }
        if let Some(tx) = self.inner.store_tx.as_ref() {
            let _ = tx.send(StoreWrite::UpdateStatus {
                session_id: session_id.to_owned(),
                status,
            });
        }
        self.push(session_id, Event::Lifecycle { status, detail });
        self.broadcast_session(session_id);
        if changed {
            self.session_changed_for_notices(session_id);
        }
        self.drain_head(session_id, auto_revive_exit, false, None);
        true
    }

    /// Record a notification occurrence a non-event producer observed.
    pub fn record_occurrence(&self, occurrence: crate::task_notifications::Occurrence) {
        if let Some(tx) = self.inner.store_tx.as_ref() {
            let _ = tx.send(StoreWrite::RecordOccurrence(occurrence));
        }
    }

    /// Whether the permission request at `seq` still waits. A log that no longer
    /// holds it cannot say otherwise: delivery then relies on expiry.
    #[must_use]
    pub fn permission_pending(&self, session_id: &str, seq: u64) -> bool {
        let sessions = self.inner.sessions.lock();
        let Some(session) = sessions.get(session_id) else {
            return false;
        };
        let mut request = None;
        for entry in &session.log {
            match (&entry.event, request) {
                (Event::PermissionRequest { request_id, .. }, None) if entry.seq == seq => {
                    request = Some(request_id);
                }
                (Event::PermissionResolved { request_id, .. }, Some(asked))
                    if request_id == asked =>
                {
                    return false;
                }
                _ => {}
            }
        }
        true
    }

    fn record_subagent_observation(
        &self,
        session_id: &str,
        child: String,
        anchor_seq: u64,
        update: serde_json::Value,
    ) {
        let mut background = self.inner.background.lock();
        let ledger = background.entry(session_id.to_owned()).or_default();
        ledger.latest.insert(child, (anchor_seq, update));
        if ledger.latest.len() > BACKGROUND_LATEST_PER_SESSION {
            // Forget the oldest terminal observation first: the store keeps it.
            let victim = ledger
                .latest
                .iter()
                .min_by_key(|(_, (_, update))| {
                    (
                        !crate::transcript_anchors::subagent_terminal(update),
                        crate::transcript_anchors::snapshot_order(update),
                    )
                })
                .map(|(child, _)| child.clone());
            if let Some(victim) = victim {
                ledger.latest.remove(&victim);
            }
        }
    }

    /// The Machine worker epoch that produced a session's latest events. A
    /// change is a load boundary: cached child state and grants are invalid
    /// until the new worker reports again (docs/background-tasks.md I3).
    pub fn note_worker_incarnation(&self, session_id: &str, incarnation: &str) {
        let mut background = self.inner.background.lock();
        let ledger = background.entry(session_id.to_owned()).or_default();
        if ledger.incarnation.as_deref() == Some(incarnation) {
            return;
        }
        if ledger.incarnation.is_some() {
            crate::transcript_anchors::METRICS
                .epoch_changes
                .fetch_add(1, Ordering::Relaxed);
        }
        ledger.incarnation = Some(incarnation.to_owned());
    }

    /// This Controller process's bootstrap epoch.
    #[must_use]
    pub fn boot_epoch(&self) -> &str {
        &self.inner.boot_epoch
    }

    /// Adopt durable transcript anchors before any new event is reduced, so a
    /// restarted Hub replaces the original subagent or Call row.
    pub fn warm_transcript_anchors(&self, anchors: Vec<crate::transcript_anchors::AnchorWrite>) {
        let mut reducer = self.inner.history_reducer.lock();
        // Newest first from the store: adopt oldest first so the newest stay
        // most recently used in the bounded index.
        for anchor in anchors.into_iter().rev() {
            reducer.adopt_anchor(&anchor.session_id, &anchor.key, anchor.seq);
        }
    }

    /// Restore the identity of each child's durable snapshot, so a replay after
    /// a restart is fenced like one in the same process (I4). The process's own
    /// marks always win.
    pub fn warm_subagent_marks(
        &self,
        snapshots: Vec<(String, crate::store::transcript_anchors::AnchoredRow)>,
    ) {
        let mut background = self.inner.background.lock();
        for (session_id, row) in snapshots {
            let Some(child) = row
                .key
                .strip_prefix(crate::transcript_anchors::SUBAGENT_PREFIX)
            else {
                continue;
            };
            background
                .entry(session_id)
                .or_default()
                .marks
                .entry(child.to_owned())
                .or_insert_with(|| crate::transcript_anchors::mark_of(&row.update));
        }
    }

    /// The Hub's subagent observations for a session's bootstrap, or `None`
    /// for an unknown session.
    #[must_use]
    pub fn subagent_observations(&self, session_id: &str) -> Option<SubagentObservations> {
        let watermark_seq = {
            let sessions = self.inner.sessions.lock();
            sessions.get(session_id)?.next_seq.saturating_sub(1)
        };
        let background = self.inner.background.lock();
        let ledger = background.get(session_id);
        Some(SubagentObservations {
            items: ledger
                .map(|ledger| ledger.latest.values().cloned().collect())
                .unwrap_or_default(),
            watermark_seq,
            incarnation: ledger.and_then(|ledger| ledger.incarnation.clone()),
            memory_only: self.inner.store_tx.is_none(),
        })
    }

    /// Record a session-scoped failure without changing the transcript or
    /// emitting another client notification. Some ACP agents report failures
    /// as ordinary message chunks, so their original transcript event remains
    /// visible while this durable incident feeds the diagnostic log.
    pub fn record_session_error(&self, session_id: &str, message: &str) {
        let occurred_at_ms = now_ms();
        let suffix = self.inner.next_error_id.fetch_add(1, Ordering::Relaxed);
        let incident_id = format!("session-error:{session_id}:{occurred_at_ms}:{suffix}");
        let mut message_end = message.len().min(4 * 1024);
        while !message.is_char_boundary(message_end) {
            message_end = message_end.saturating_sub(1);
        }
        let persisted_message = message[..message_end].to_owned();
        if let Some(tx) = self.inner.store_tx.as_ref() {
            let _ = tx.send(StoreWrite::RecordSessionError {
                id: incident_id.clone(),
                session_id: session_id.to_owned(),
                occurred_at_ms,
                message: persisted_message,
            });
        }
        tracing::error!(incident_id, session = %session_id, error = %message, "session error recorded");
    }

    /// Surface a command failure to every connected client so the UI can show
    /// a toast. Replaces the previous behaviour of silently logging to
    /// `tracing::warn` — that left the user staring at an unchanged page
    /// wondering why nothing happened.
    pub fn broadcast_error(&self, session_id: Option<String>, message: String) {
        if let Some(session_id) = session_id.as_ref() {
            self.record_session_error(session_id, &message);
        }
        self.fanout(Outbound::Error {
            session_id,
            message,
        });
    }

    /// Publish an addressed refusal for one client-authored command. Only the
    /// device that owns `cmid` acts on it; no session error is recorded because
    /// nothing went wrong with the agent.
    pub fn command_result(
        &self,
        session_id: &str,
        cmid: &str,
        outcome: CommandOutcome,
        message: &str,
    ) {
        self.fanout(Outbound::CommandResult {
            session_id: session_id.to_owned(),
            cmid: cmid.to_owned(),
            outcome,
            message: message.to_owned(),
        });
    }

    // --- Queue + drafts (server-authoritative, synced to every terminal) ------

    /// Current status of a session, if it exists. Lets the server decide
    /// busy-vs-idle for the force-push path without reaching into `Session`.
    #[must_use]
    pub fn status(&self, session_id: &str) -> Option<Status> {
        self.inner
            .sessions
            .lock()
            .get(session_id)
            .map(|s| s.meta.status)
    }

    /// Latest explanatory crash detail for the current dead edge. Status-only
    /// worker snapshots may append a detail-less duplicate after the worker's
    /// richer ACP lifecycle event, so skip empty crash records while walking
    /// back, but never cross a non-crash lifecycle boundary.
    #[must_use]
    pub fn latest_crash_detail(&self, session_id: &str) -> Option<String> {
        let sessions = self.inner.sessions.lock();
        let session = sessions.get(session_id)?;
        latest_crash_detail_for_session(session).map(str::to_owned)
    }

    /// Newest crash detail which has not been superseded by a clean turn end.
    /// Unlike [`Self::latest_crash_detail`], this survives an idle worker
    /// snapshot projecting the session back to `Running` after the failure.
    #[must_use]
    pub fn unresolved_crash_detail(&self, session_id: &str) -> Option<String> {
        let sessions = self.inner.sessions.lock();
        let session = sessions.get(session_id)?;
        unresolved_crash_detail_for_session(session).map(str::to_owned)
    }
}

/// Project a global title map or order array down to `visible` ids only.
#[must_use]
pub fn project_sync_value(
    state: &str,
    value: serde_json::Value,
    visible: &HashSet<String>,
) -> serde_json::Value {
    match state {
        "title" => {
            let Some(map) = value.as_object() else {
                return value;
            };
            serde_json::Value::Object(
                map.iter()
                    .filter(|(id, _)| visible.contains(id.as_str()))
                    .map(|(id, title)| (id.clone(), title.clone()))
                    .collect(),
            )
        }
        "order" => {
            let Some(list) = value.as_array() else {
                return value;
            };
            serde_json::Value::Array(
                list.iter()
                    .filter(|id| {
                        id.as_str()
                            .is_some_and(|session_id| visible.contains(session_id))
                    })
                    .cloned()
                    .collect(),
            )
        }
        _ => value,
    }
}

/// Stable reorder of `items` to match `order` (by each item's id). Items whose
/// id isn't in `order` sort to the end keeping their prior relative order, so a
/// partial / stale order never drops or duplicates anything.
fn sort_by_id_order<T>(items: &mut [T], order: &[String], id_of: impl Fn(&T) -> &str) {
    items.sort_by_key(|item| {
        order
            .iter()
            .position(|o| o == id_of(item))
            .unwrap_or(usize::MAX)
    });
}

impl Default for Hub {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod managed_call_tests;

#[cfg(test)]
mod session_owner_tests;

#[cfg(test)]
mod session_order_merge_tests;

#[cfg(test)]
mod config_preference_tests;

#[cfg(test)]
mod hub_wakeup_tests;

#[cfg(test)]
mod runtime_reconciliation_tests;

#[cfg(test)]
mod core_tests;

#[cfg(test)]
mod compaction_usage_tests;

#[cfg(all(test, feature = "full"))]
mod session_meta_wire_tests;

pub(crate) use runtime_reconciliation::normal_turn_completion;
pub use runtime_reconciliation::{ABSENT_WORKER_DETAIL, BusySession, REPEAT_LIMIT, RESTART_DETAIL};
#[cfg(test)]
pub(crate) use {dispatch_wait::*, runtime_reconciliation::BEFORE_THE_ROW};

#[cfg(test)]
#[test]
fn resumed_agent_switch_preserves_the_native_context() {
    let hub = Hub::new();
    hub.restore_reconciling_runtime(vec![runtime_reconciliation_tests::restored_busy(
        "switched",
    )]);
    hub.push("switched",Event::Update {update:serde_json::json!({"sessionUpdate":crate::context_rollover::AGENT_SWITCH_UPDATE,"resumesNative":true})});
    assert!(hub.context_has_user_message("switched"));
}
