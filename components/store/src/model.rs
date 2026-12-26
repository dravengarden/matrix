//! Plain session model: the persisted session record, its transcript
//! envelope, queued messages and the hot-tail and history budgets. It names
//! no Hub, store or supervisor state, so the store and other layers can share
//! these types without depending on `core` (plan slice 5.3, before the
//! `cowboy-model` crate exists).

pub mod settings_keys;

/// The reason of the pause of a session that a person settled: its prompts may
/// already have been sent. See `settings_keys::SESSION_PAUSE_REASON_PREFIX`.
pub const PAUSE_MAY_HAVE_BEEN_SENT: &str = "may_have_been_sent";

pub mod short_id;

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::agent_model::{Event, Status};

/// Soft serialized-byte budget for one cursor history response. Event count
/// alone is not a useful bound: screenshots and large tool results can make a
/// 200-event page tens of megabytes and terminate an iOS WebContent process.
/// One oversized event is still returned so the cursor always advances.
pub const HISTORY_MAX_BYTES: usize = 512 * 1024;

/// Maximum persisted-history tail retained in the Hub. Older events stay in
/// Postgres and are fetched by `/api/history`.
pub const HOT_TAIL: usize = 1_000;

pub const HOT_TAIL_TRIM_BATCH: usize = 200;

/// Soft heap budget for one persisted session's canonical hot tail. A count
/// limit alone is ineffective for screenshots and multi-megabyte tool results.
/// Keep at least the newest event so the cursor always advances.
pub const HOT_TAIL_MAX_BYTES: usize = 1024 * 1024;

pub fn estimated_json_bytes(value: &serde_json::Value) -> usize {
    match value {
        serde_json::Value::Null => 4,
        serde_json::Value::Bool(_) => 5,
        serde_json::Value::Number(_) => 24,
        serde_json::Value::String(value) => value.len().saturating_add(2),
        serde_json::Value::Array(values) => values.iter().fold(2usize, |size, value| {
            size.saturating_add(estimated_json_bytes(value))
                .saturating_add(1)
        }),
        serde_json::Value::Object(values) => values.iter().fold(2usize, |size, (key, value)| {
            size.saturating_add(key.len())
                .saturating_add(estimated_json_bytes(value))
                .saturating_add(4)
        }),
    }
}

/// A cheap soft estimate used only for retention. Walking a JSON string is O(1)
/// (`String::len`), unlike serializing the ever-growing text on every token.
pub fn estimated_envelope_bytes(envelope: &Envelope) -> usize {
    let base = envelope
        .session_id
        .len()
        .saturating_add(envelope.cmid.as_deref().map_or(0, str::len))
        .saturating_add(64);
    match &envelope.event {
        Event::Update { update } => base.saturating_add(estimated_json_bytes(update)),
        _ => base
            .saturating_add(serde_json::to_vec(&envelope.event).map_or(256, |bytes| bytes.len())),
    }
}

pub fn trim_hot_log(
    log: &mut Vec<Envelope>,
    log_bytes: &mut usize,
    trim_count_batch: bool,
    max_bytes: usize,
) -> bool {
    let mut drop_count = if trim_count_batch && log.len() > HOT_TAIL + HOT_TAIL_TRIM_BATCH {
        HOT_TAIL_TRIM_BATCH.min(log.len().saturating_sub(1))
    } else {
        0
    };
    let mut retained_bytes = *log_bytes;
    for envelope in &log[..drop_count] {
        retained_bytes = retained_bytes.saturating_sub(estimated_envelope_bytes(envelope));
    }
    while retained_bytes > max_bytes && drop_count + 1 < log.len() {
        retained_bytes = retained_bytes.saturating_sub(estimated_envelope_bytes(&log[drop_count]));
        drop_count += 1;
    }
    if drop_count == 0 {
        return false;
    }
    log.drain(..drop_count);
    *log_bytes = retained_bytes;
    true
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct QuestionPageSummary {
    pub id: u64,
    pub title: String,
    pub ordinal: u64,
}

pub fn question_summary_title(text: &str, ordinal: u64) -> String {
    let compact = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = compact.trim_matches(|character: char| {
        matches!(
            character,
            '#' | '>' | '*' | '+' | '-' | '.' | '`' | ' ' | '\t'
        ) || character.is_ascii_digit()
    });
    if trimmed.is_empty() {
        return format!("Page {ordinal}");
    }
    let mut chars = trimmed.chars();
    let title = chars.by_ref().take(72).collect::<String>();
    if chars.next().is_some() {
        format!("{}…", title.trim_end())
    } else {
        title
    }
}

pub fn bound_history_page(mut events: Vec<Envelope>) -> Vec<Envelope> {
    let mut start = events.len();
    let mut serialized_bytes = 0usize;
    for index in (0..events.len()).rev() {
        let event_bytes = serde_json::to_vec(&events[index]).map_or(0, |event| event.len());
        if serialized_bytes > 0 && serialized_bytes.saturating_add(event_bytes) > HISTORY_MAX_BYTES
        {
            break;
        }
        start = index;
        serialized_bytes = serialized_bytes.saturating_add(event_bytes);
    }
    if start > 0 {
        events.drain(..start);
    }
    events
}

/// Who opened a session. Used by the UI to render an `origin` badge and
/// (eventually) to decide which sessions belong to which client surface.
/// `Web` = a browser/phone clicked "New session" on cowboy's own UI.
/// `Api` = a direct `POST /api/sessions` with no `origin` field (curl, tests,
/// future scripted callers).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum SessionOrigin {
    #[default]
    Api,
    Web,
}

/// One event stamped with its session + monotonic `seq`. This is the unit
/// stored in the log and streamed to clients.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Envelope {
    pub session_id: String,
    pub seq: u64,
    #[serde(flatten)]
    pub event: Event,
    /// LIVE-only echo of the originating client's cmid on the `user_message_chunk`
    /// it dispatched, so that client reconciles its optimistic chat bubble by id.
    /// Not persisted (transient reconcile tag) and None for everything else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cmid: Option<String>,
}

/// An in-progress switch to another installed Provider release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderUpdate {
    pub from: String,
    pub to: String,
    /// Started by the idle auto-update policy rather than an explicit Reload.
    pub automatic: bool,
    /// Controller clock when the reload began. Clients estimate progress from
    /// it because a worker start reports no intermediate phases.
    pub started_at_ms: i64,
}

/// A newer, native-session-compatible Provider release installed on the
/// session's Device. Clients use it to offer the update; nothing changes
/// until the user or an idle policy applies it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderUpdateAvailable {
    pub version: String,
    pub digest: String,
    /// The user asked to update as soon as the current work finishes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub when_idle: bool,
    /// Estimated Controller epoch ms at which the idle policy updates this
    /// session unattended. Absent when no automatic policy applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automatic_at_ms: Option<i64>,
    /// The idle policy no longer restarts this long-unused session for new
    /// releases; it adopts the installed one when next opened.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub on_open: bool,
}

/// What a session's queue waits for, where it is not a hold of the account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceWaitKind {
    /// Another session of the account started just now; this one is next in
    /// turn. The account is fine.
    StartTurn,
    /// A Machine, memory, a workspace or a record being written.
    Transient,
    /// The session was stopped: a person has to send the message. The only
    /// kind that does not end by itself.
    Stopped,
}

/// What a person can do about a wait that no kind describes.
///
/// A released client reads neither a new kind nor a new action: with one value
/// it does not know, `acp_bridge` loses the whole session list. So a new way out
/// comes in a field of its own, and this one is read as none if it is unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceWaitAction {
    /// The Machine refused to start a worker beside an earlier one: reload the
    /// session.
    Reload,
}

/// `None` for a value from a later release.
fn known_or_none<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value.and_then(|value| serde_json::from_value(value).ok()))
}

/// Controller-held offer behind [`SessionMeta::provider_update_available`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderUpdateOffer {
    pub version: String,
    pub digest: String,
    pub when_idle: bool,
    /// Idle period after which a policy updates the session unattended.
    pub automatic_after: Option<std::time::Duration>,
    /// See [`ProviderUpdateAvailable::on_open`].
    pub on_open: bool,
}

/// Metadata for an externally triggered session run (product-neutral).
/// Persisted under `session_trigger:<session_id>` and projected onto
/// `SessionMeta::trigger`. Absent for ordinary interactive sessions, or once a
/// human promotes/takes over a triggered run into their workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriggerSessionMeta {
    pub kind: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_key: Option<String>,
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_trash_at_ms: Option<i64>,
}

/// Session metadata for the list view (no event log).
/// Live projection of the Controller's open peer watches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionAwaiting {
    pub delegations: usize,
    pub oldest_started_at_ms: u64,
    pub needs_owner: bool,
    /// Distinct owner prompts pending in the watched delegated executors.
    #[serde(default)]
    pub inputs: u32,
}

/// The creating agent's relationship to an ordinary sidebar child. Native
/// and linked forks continue to use `forked_from`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionParentRelation {
    Delegation,
    Spawned,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionMeta {
    #[serde(
        default = "legacy_agent_no",
        skip_serializing_if = "is_legacy_agent_no"
    )]
    pub active_agent_no: u32,
    /// Durable number of session agents, including retired agents.
    #[serde(
        default = "legacy_agent_no",
        skip_serializing_if = "is_legacy_agent_no"
    )]
    pub agent_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub awaiting: Option<SessionAwaiting>,
    #[serde(default, skip_serializing_if = "SessionAttention::is_empty")]
    pub attention: SessionAttention,
    pub id: String,
    /// Creation time (epoch ms), independent of the opaque session ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at_ms: Option<i64>,
    pub provider: String,
    /// The session this one continues as a new agent. Persisted as the
    /// `session_continued_from:` setting and restored onto the projection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continued_from: Option<String>,
    /// This session was handed off, and the user chose to keep working in it
    /// too. Persisted as the `session_handoff_resumed:` setting.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub handoff_resumed: bool,
    /// The session this one forks natively. Persisted in the `session_fork:`
    /// setting and restored onto the projection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked_from: Option<String>,
    /// Original sidebar relationship from delegation/creator settings; not
    /// authorization ancestry or a managed-call parent. Presentation readers
    /// use `sidebar_parent_id` when a hidden source has a live continuation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    /// Presentation-only override of parent_session_id (or forked_from) for
    /// a hidden parent continued by Replace. Never used for creator grants.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar_parent_id: Option<String>,
    /// The explicit session Trash root that carried this row into Trash.
    /// Absent for independent Trash moves and cleared on Restore.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trashed_with: Option<String>,
    /// After a restore from backups only one side had it in the Trash. Nothing
    /// deletes it until its user has restored it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub trash_kept: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_relation: Option<SessionParentRelation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegation_task_id: Option<String>,
    /// A delegated/spawned session crashed without ever starting a turn.
    /// Controller-derived from lifetime history, not the current queue length.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub startup_failed: bool,
    /// Why nothing happens in this session: its stored history cannot be read
    /// now. Derived by the Controller, never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_unavailable: Option<String>,
    /// Owner's sidebar preference, persisted as `session_sidebar_detached:`.
    /// Detaching never changes the underlying lineage or delegation contract.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sidebar_detached: bool,
    /// Product-neutral external Trigger run metadata, absent for ordinary sessions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<TriggerSessionMeta>,
    /// Resolved once at creation; independent of runtime Machine and auth generation.
    #[serde(default)]
    pub provider_account_id: crate::provider_account::ProviderAccountId,
    /// Exact Agent Plugin release, changed only by an explicit idle reload.
    #[serde(default)]
    pub provider_version: String,
    #[serde(default)]
    pub provider_generation_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_auth_generation: Option<u64>,
    /// Signed host-integration interface selected by this exact Provider
    /// generation. `None` is reserved for package-less legacy sessions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_behavior: Option<cowboy_provider_sdk::ProviderBehaviorContract>,
    /// Stable machine placement. A session never silently migrates to another
    /// machine because its provider credentials, cwd, and native thread all
    /// belong to the selected host.
    #[serde(default = "local_machine_id")]
    pub machine_id: String,
    /// Stable advertised Machine workspace identity selected at creation.
    /// Kept separately because `cwd` is replaced with an isolated worktree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_source_path: Option<String>,
    /// Independent target identity. Absence preserves legacy runtime-local
    /// execution; an unknown or invalid record must never fall back to it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::execution_environment::deserialize_optional_binding"
    )]
    pub execution_binding: Option<crate::execution_environment::ExecutionBinding>,
    pub cwd: String,
    pub title: String,
    pub status: Status,
    /// Who opened the session (UI surface that called `new_session`).
    #[serde(default)]
    pub origin: SessionOrigin,
    /// The downstream agent's OWN session id (the ACP id it returns from
    /// `session/new`). Captured on first start; used by the supervisor to
    /// resume the prior conversation via `session/load` when reviving a
    /// session whose agent process is gone (design §7). `None` until the
    /// agent assigns one, and for providers that don't support resume.
    #[serde(default)]
    pub agent_session_id: Option<String>,
    /// User-set MANUAL PAUSE of the queue drain (the ⏸ toggle). While true the
    /// auto-drain is HELD — queued messages don't advance even after the current
    /// turn ends — but the running turn is NOT interrupted (it finishes). The
    /// user toggles it (`SetPaused`) and releases it to resume. A MANUAL send
    /// still overrides it. Persisted as a UI-owned setting; `serde(default)`
    /// covers older clients and sessions with no explicit pause.
    #[serde(default)]
    pub paused: bool,
    /// True while an accepted deletion waits for the session's execution
    /// environment to confirm it stopped. Clients treat it as the deletion
    /// acknowledgement; the row disappears on confirmation or returns with a
    /// Crashed detail when the stop stays unconfirmed. Transient.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub closing: bool,
    /// Epoch ms when the session was moved to Trash, `None` while it is live.
    /// A trashed session keeps its transcript, worktree and native thread but
    /// accepts no work and never launches a worker until it is restored; the
    /// Controller deletes it permanently once the owner's retention elapses
    /// (`docs/sessions-folders.md#trash`). Persisted as `sessions.trashed_at_ms`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trashed_at_ms: Option<i64>,
    /// True for a machine-driven system session: visible and watchable in the
    /// UI but view-only. The composer is hidden and user turns are rejected;
    /// only the backend wake endpoint drives it. Persisted for compatibility.
    #[serde(default)]
    pub system: bool,
    /// Parent session ID when this session is a durable Tier B subagent child
    /// (`system: false` so OVH reclaim can hibernate it when idle; sidebar hides
    /// sessions with `subagent_parent_id.is_some()`). Persisted via
    /// `session_subagent_parent:<id>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent_parent_id: Option<String>,
    /// Controller-internal trusted launch policy for a durable Tier B subagent.
    /// Persisted via `session_subagent_policy:<id>` and stripped in `for_client()`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent_policy: Option<crate::runtime_wire::SubagentLaunchPolicy>,
    /// Stage 3 Cowboy-hosted Swarm worker identity fields (workers ONLY;
    /// Coordinator sessions NEVER carry these fields). Persisted via
    /// `session_swarm_identity:<id>` so sidebar filtering and fail-closed launch
    /// checks survive Controller restarts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swarm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swarm_coordinator_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swarm_member_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swarm_member_name: Option<String>,
    /// Controller-internal trusted launch policy for a Stage 3 Swarm worker.
    /// Persisted via `session_swarm_policy:<id>` and stripped in `for_client()`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swarm_policy: Option<crate::runtime_wire::SwarmLaunchPolicy>,
    /// Stage 4 Target-hosted workflow child agent identity fields (workflow child
    /// sessions ONLY; parent sessions NEVER carry these fields). Persisted via
    /// `session_workflow_agent_identity:<id>` so sidebar filtering and fail-closed
    /// launch checks survive Controller restarts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_agent_id: Option<String>,
    /// Controller-internal trusted launch policy for a Stage 4 workflow child agent.
    /// Persisted via `session_workflow_agent_policy:<id>` and stripped in `for_client()`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_agent_policy: Option<crate::runtime_wire::WorkflowAgentLaunchPolicy>,
    /// Context-window usage the agent reports over ACP `usage_update`:
    /// `context_used` tokens of a `context_size`-token window (so the UI shows a
    /// "context X% full" ring — see the composer). `0`/`0` = not yet reported.
    /// Intercepted onto the meta rather than bloating the timeline with a copy
    /// per turn — see acp.rs. The latest reading is persisted
    /// (`sessions.last_usage`) and restored, so a dormant session keeps showing
    /// it until a live worker reports again; `usage.observed_at_ms` says when it
    /// was recorded. Clear resets it. After a completed compaction with no
    /// fresh report it is only history ([`Self::context_usage_stale`]).
    #[serde(default)]
    pub context_used: u64,
    #[serde(default)]
    pub context_size: u64,
    /// Full latest ACP usage update, including optional cost and provider `_meta`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<crate::agent_model::SessionUsage>,
    /// Active background tasks, including passive long-lived daemons. Never
    /// holds the queue, because a background server may never finish.
    /// Transient live state projected from worker snapshots and the task ledger.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub background_tasks: u32,
    /// Subset of background tasks explicitly observed as passive daemons.
    /// Unobserved worker counts are not assumed passive. Transient.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub passive_background_tasks: u32,
    /// True while this session has a live worker whose task pin count is not
    /// known to be zero (`has_live_worker && worker_pins != Some(0)`). Moving
    /// such a session to Trash is refused until it clears; clients offer
    /// permanent deletion instead. Transient; never persisted.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub worker_pinned: bool,
    /// Live worker observation. Storage restores this as false until the
    /// owning runtime reports its capabilities again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub supports_current_turn: bool,
    /// Live verified P2 Antigravity wrap-up steering capability. Transient.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wrap_up_steering: bool,
    /// Negotiated for this live worker only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub btw: Option<crate::runtime_wire::BtwCapabilities>,
    /// True only while this session sits in a Controller-projected `Crashed`
    /// hold for a recoverable turn failure whose native worker is still alive
    /// and reusable for the next prompt. Transient; never persisted.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recoverable_live_worker: bool,
    /// Provider release switch in progress while `status` is `Starting`.
    /// Lets clients present an unattended idle update as background
    /// maintenance instead of a cold start. Cleared on the next status change.
    /// Transient; never persisted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_update: Option<ProviderUpdate>,
    /// Newer installed Provider release this session can adopt. Derived from
    /// the Controller's update offers in `session_list`. Transient.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_update_available: Option<ProviderUpdateAvailable>,
    /// Why an explicitly sent message remains in the durable queue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_wait: Option<String>,
    /// What that wait is for. `None` with a reason: it may be a hold of the
    /// account that needs a person. Derived from the reason; transient.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "known_or_none"
    )]
    pub resource_wait_kind: Option<ResourceWaitKind>,
    /// What helps, where only a person can. Derived with the reason; transient.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "known_or_none"
    )]
    pub resource_wait_action: Option<ResourceWaitAction>,
    /// Which holds keep the automatic prompts in its queue for the owner, as one number.
    /// Another number says that they changed. Transient.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompts_held_mark: Option<i64>,
    /// Soonest fire time (epoch ms) across this session's SCHEDULED DRAFTS, or
    /// `None` if none are scheduled. Derived from the drafts in `session_list`
    /// (not stored on the struct proper) so the session-row clock badge can show
    /// "next fires at …" without shipping every draft to the list. Transient.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_schedule_ms: Option<i64>,
    /// Product account that created this session. `None` is the pre-auth shared
    /// pool (legacy rows and unauthenticated creates).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_user_id: Option<String>,
    /// Display username for `owner_user_id`. Not a column; stamped at create and
    /// joined from `users` on restore.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_username: Option<String>,
}

/// One staged message — either a QUEUED prompt (waiting for the current turn to
/// end) or a parked DRAFT. Server-authoritative so every connected terminal sees
/// the same queue/drafts (design follow-up: these used to be client-local
/// localStorage, which never synced across devices). `content` is the already-
/// built ACP content-block array exactly as a `Prompt` would carry it (empty for
/// a plain-text message); `text` is kept alongside for display / re-editing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueuedMessage {
    pub id: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub content: Vec<serde_json::Value>,
    /// Client-generated message id (uuid), round-tripped UNCHANGED so the
    /// ORIGINATING client can reconcile its optimistic row and dedupe a retry.
    /// Purely a per-client tag — never used for cross-terminal sync, and absent
    /// for bridge/API sends. Lives inside the jsonb queue/drafts blob, so it
    /// needs no schema column.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cmid: Option<String>,
    /// Present only on a DRAFT that's been given a future fire time — the
    /// server-side scheduler auto-activates it then (see `Hub::schedule_draft`).
    /// `None` for a plain draft / any queued message. Rides the same jsonb
    /// drafts blob (no schema column), so it persists and survives a restart
    /// (the startup re-arm scans drafts for it). Queue items never carry one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<DraftSchedule>,
    /// Authoritative origin of this message's last content writer (C-auth).
    /// `None` on legacy rows persisted before C-auth (treated as non-owner).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<crate::delivery_origin::DeliveryOrigin>,
    /// Authoritative trigger that queued/activated this row for sending.
    /// `None` on parked drafts and legacy rows persisted before C-auth.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initiator: Option<crate::delivery_origin::DeliveryOrigin>,
    /// An explicit send a transient wait keeps at the queue head: maintenance
    /// delivers it as that send (through Pause, reviving a crashed session)
    /// once the wait clears. Persisted with the row, so the queue order and
    /// the intent always commit together. Only the head row carries one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explicit: Option<ExplicitSend>,
}

/// The explicit send intent a queue row carries (see [`QueuedMessage::explicit`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExplicitSend {
    /// Client command id of the held Send now that recorded it. A client that
    /// lost the "waiting" reply replays that command; it must find the wait.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

/// A draft's future auto-send instruction. Server-controlled (fires even with
/// every client offline). One-shot — cleared when it fires.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DraftSchedule {
    /// Absolute epoch-ms fire time. Computed on the client at commit (so it can
    /// mean "9am tomorrow" without a delay clamp) and armed verbatim — unlike the
    /// agent's `ScheduleWakeup`, this is NOT clamped to the [60s,1h] wakeup band.
    pub fire_at_ms: i64,
    /// Where the prompt lands in the send-queue at fire time: tail (default) or
    /// head. BOTH always respect a paused queue (a fired draft never bypasses the
    /// ⏸ hold) and never interrupt a running turn.
    #[serde(default)]
    pub delivery: Delivery,
    /// Who authorized this schedule, tracked separately from `QueuedMessage.origin`
    /// (who authored the draft text) so non-owner callers scheduling an existing
    /// owner-authored draft cannot trigger owner-only context renewal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_by: Option<crate::delivery_origin::DeliveryOrigin>,
}

/// Fire-time queue position for a scheduled draft. The two modes differ ONLY in
/// where the fired prompt lands; both wait for any in-flight turn to finish and
/// both honour a paused queue (fire → enqueue-and-hold, never bypass).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    /// Append to the TAIL of the send-queue (default): runs after everything
    /// already queued. `queue` alias keeps drafts persisted by the first cut
    /// (which had a queue/now split) deserializing.
    #[default]
    #[serde(alias = "queue")]
    Back,
    /// Insert at the HEAD of the send-queue: runs before other queued prompts,
    /// but still lets a live turn finish and still respects the pause. `now` alias
    /// maps the retired bypass-pause mode onto plain front-insert.
    #[serde(alias = "now")]
    Front,
}

/// ACP updates a worker emits on its own whenever it starts or reconnects.
/// They, like lifecycle edges, say nothing about whether anyone used the
/// session, so they do not reset its idle clock.
pub const NON_ACTIVITY_SESSION_UPDATES: [&str; 5] = [
    "available_commands_update",
    "current_mode_update",
    "config_option_update",
    "usage_update",
    "session_info_update",
];

/// [`NON_ACTIVITY_SESSION_UPDATES`] as a SQL list for the restore queries.
pub const NON_ACTIVITY_SESSION_UPDATES_SQL: &str = "'available_commands_update', \
'current_mode_update', 'config_option_update', 'usage_update', 'session_info_update'";

/// Whether an event shows the session being used: prompts, agent output,
/// tool calls and permissions. Lifecycle edges and worker metadata replayed
/// by a restart or reconnect are not.
pub fn counts_as_activity(event: &Event) -> bool {
    match event {
        Event::Lifecycle { .. } => false,
        Event::Update { update } => !update
            .get("sessionUpdate")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|kind| NON_ACTIVITY_SESSION_UPDATES.contains(&kind)),
        _ => true,
    }
}

/// Merge a submitted session-id permutation into the global order.
///
/// Every id already in `existing` survives. `submitted` only permutes the
/// names it actually includes; omitted visible ids stay in place with hidden
/// ones. Brand-new ids (in `submitted` but not `existing`) are appended.
#[must_use]
pub fn merge_session_order(existing: &[String], submitted: &[String]) -> Vec<String> {
    let mut seen_submitted = HashSet::new();
    let submitted: Vec<String> = submitted
        .iter()
        .filter(|id| seen_submitted.insert((*id).as_str()))
        .cloned()
        .collect();
    let existing_set: HashSet<&str> = existing.iter().map(String::as_str).collect();
    let named: Vec<String> = submitted
        .iter()
        .filter(|id| existing_set.contains(id.as_str()))
        .cloned()
        .collect();
    let named_set: HashSet<String> = named.iter().cloned().collect();
    let mut named_iter = named.into_iter();
    let mut merged: Vec<String> = existing
        .iter()
        .map(|id| {
            if named_set.contains(id) {
                named_iter
                    .next()
                    .expect("named ids are drawn from existing")
            } else {
                id.clone()
            }
        })
        .collect();
    merged.extend(
        submitted
            .into_iter()
            .filter(|id| !existing_set.contains(id.as_str())),
    );
    merged
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionAttention {
    pub approvals: usize,
    pub questions: usize,
    /// Native recovery knows the request is live but its description left the hot tail.
    #[serde(default)]
    pub other: usize,
}

impl SessionAttention {
    pub fn is_empty(&self) -> bool {
        self.approvals == 0 && self.questions == 0 && self.other == 0
    }
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde skip_serializing_if passes a reference.
pub const fn is_zero_u32(value: &u32) -> bool {
    *value == 0
}

pub fn local_machine_id() -> String {
    "local".to_owned()
}

impl SessionMeta {
    /// Where a session's tools run. `machine_id` is only the runtime Machine: a
    /// Claude runtime on OVH executes on Hawk through its binding. `None` for a
    /// binding this Controller cannot read, which never widens authority.
    #[must_use]
    pub fn execution_machine(&self) -> Option<String> {
        match &self.execution_binding {
            Some(binding) if binding.is_colocated() => {
                let colocated = binding.colocated()?;
                (colocated.accepts_launch(
                    &self.provider,
                    &self.id,
                    &self.provider_account_id,
                    &self.cwd,
                ) && colocated.pending.machine_id == self.machine_id)
                    .then_some(colocated.pending.machine_id)
            }
            Some(binding) => binding
                .decode()
                .ok()
                .map(|binding| binding.environment.machine_id),
            None => Some(self.machine_id.clone()),
        }
    }

    /// Strip Controller-internal Provider behavior metadata before sending
    /// session metadata to product clients. Product clients never read this
    /// contract, while shipping it on every session inflates wire payloads.
    #[must_use]
    pub fn for_client(mut self) -> Self {
        if !matches!(self.status, Status::Running | Status::Busy)
            || self.system
            || self.closing
            || self.is_orchestrated_child()
        {
            self.btw = None;
        }
        self.provider_behavior = None;
        self.subagent_policy = None;
        self.swarm_policy = None;
        self.workflow_agent_policy = None;
        self
    }

    /// True when this session is an orchestrated child (Stage 2 durable Tier B
    /// subagent, Stage 3 Cowboy-hosted Swarm worker, or Stage 4 workflow child
    /// agent). Root/coordinator sessions NEVER carry these fields.
    #[must_use]
    pub fn is_orchestrated_child(&self) -> bool {
        self.subagent_parent_id.is_some()
            || self.swarm_member_id.is_some()
            || self.workflow_agent_id.is_some()
    }

    /// Whether the context reading predates a completed compaction: the
    /// compacted context's size is unknown until the agent reports again, so
    /// nothing may act on `context_used` as a current measurement.
    #[must_use]
    pub fn context_usage_stale(&self) -> bool {
        self.usage
            .as_ref()
            .is_some_and(crate::agent_model::SessionUsage::stale_after_compaction)
    }

    /// Web creation registers a remote session against the stable source root
    /// and only later publishes the Machine-prepared session worktree as its
    /// `cwd`. A non-Git root legitimately stays shared, so this structural
    /// check alone does not prove the workspace is unprepared.
    #[must_use]
    pub fn on_workspace_source_root(&self) -> bool {
        self.origin == SessionOrigin::Web
            && self.machine_id != "local"
            && self.execution_binding.is_none()
            && self.workspace_source_path.as_deref() == Some(self.cwd.as_str())
    }

    /// A session whose Machine workspace preparation is still pending, was
    /// interrupted (Controller restart, dropped Machine connection) or failed
    /// (for example a Git timeout): it is on its source root and no native
    /// agent thread ever started. Callers that can observe a live worker must
    /// also exclude one, which covers the first launch on a shared non-Git
    /// root. Its source checkout is never a valid worker cwd for a Git root,
    /// and re-running preparation is idempotent for both kinds.
    #[must_use]
    pub fn awaits_workspace_preparation(&self) -> bool {
        self.on_workspace_source_root()
            && !self
                .execution_binding
                .as_ref()
                .is_some_and(crate::execution_environment::ExecutionBinding::is_colocated)
            && self.agent_session_id.is_none()
            && matches!(
                self.status,
                crate::agent_model::Status::Starting | crate::agent_model::Status::Crashed
            )
    }

    /// Binding identity alone cannot authorize execution. The selected exact
    /// signed Provider must also accept this executor contract. This is a
    /// structural check only: named dispatch and projection require the fresh
    /// admission enforced by RemoteRuntime (a native login binding or a
    /// portable account's Service vault), never this cached metadata.
    pub fn require_runtime_launch(&self) -> Result<(), String> {
        if !self.provider_account_id.is_default()
            && (self.closing
                || self.machine_id.is_empty()
                || self.machine_id == "local"
                || self.owner_user_id.as_ref().is_none_or(String::is_empty)
                || self.provider_version.is_empty()
                || self.provider_generation_digest.is_empty()
                || self
                    .provider_auth_generation
                    .is_none_or(|generation| generation == 0)
                || self.provider_behavior.is_none())
        {
            return Err("Named account requires a complete enrolled native binding".into());
        }
        self.require_runtime_environment()
    }

    /// Bindings other than colocated worktrees retain the existing execution
    /// recovery path. A pending colocated record is still non-runnable.
    pub fn has_non_colocated_binding(&self) -> bool {
        self.execution_binding
            .as_ref()
            .is_some_and(|record| !record.is_colocated())
    }

    pub const COLOCATED_ADMISSION_UNAVAILABLE: &str = "colocated_admission_unavailable";

    pub fn require_colocated_admission(&self) -> Result<(), String> {
        let Some(record) = &self.execution_binding else {
            return Ok(());
        };
        if !record.is_colocated() {
            return Ok(());
        }
        if !record.colocated().is_some_and(|binding| {
            binding.accepts_launch(
                &self.provider,
                &self.id,
                &self.provider_account_id,
                &self.cwd,
            ) && binding.pending.machine_id == self.machine_id
                && self.workspace_id.as_deref() == Some(&binding.workspace.id)
                && self.workspace_source_path.as_deref() == Some(&binding.workspace.source_path)
                && !self.is_orchestrated_child()
                && self.subagent_policy.is_none()
                && self.swarm_policy.is_none()
                && self.workflow_agent_policy.is_none()
                && !self.system
        }) {
            return Err(Self::COLOCATED_ADMISSION_UNAVAILABLE.into());
        }
        Ok(())
    }

    /// Structural check only. The caller must separately hold current native
    /// account/session admission before dispatching this dormant declaration.
    pub fn require_native_readmission(
        &self,
        target: &crate::provider_account::NativeProfileReceipt,
    ) -> Result<(), String> {
        if self.provider_account_id.is_default()
            || self.closing
            || self.status != Status::Exited
            || self.owner_user_id.is_none()
            || self.discards_conversation_on_readmission()
            || self.provider_account_id != target.account_id
            || self.provider != target.provider_id
            || self.provider_version != target.provider_version
            || self.provider_generation_digest != target.generation_digest
            || self.provider_auth_generation != Some(target.generation)
            || target.generation == 0
        {
            return Err("native readmission does not match the dormant session".into());
        }
        self.require_runtime_environment()
    }

    fn require_runtime_environment(&self) -> Result<(), String> {
        let policy_count = usize::from(self.subagent_policy.is_some())
            + usize::from(self.swarm_policy.is_some())
            + usize::from(self.workflow_agent_policy.is_some());
        if policy_count > 1 {
            return Err(
                "session cannot carry more than one of subagent_policy, swarm_policy, and workflow_agent_policy".into(),
            );
        }
        let has_any_subagent = self.subagent_parent_id.is_some() || self.subagent_policy.is_some();
        let has_any_swarm_identity = self.swarm_id.is_some()
            || self.swarm_coordinator_id.is_some()
            || self.swarm_member_id.is_some()
            || self.swarm_member_name.is_some()
            || self.swarm_policy.is_some();
        let has_any_workflow_identity = self.workflow_id.is_some()
            || self.workflow_parent_id.is_some()
            || self.workflow_agent_id.is_some()
            || self.workflow_agent_policy.is_some();
        // A swarm worker is a durable subagent of its coordinator.
        let swarm_subagent = has_any_swarm_identity
            && self.subagent_policy.is_none()
            && self.subagent_parent_id == self.swarm_coordinator_id;
        let has_any_subagent = has_any_subagent && !swarm_subagent;
        let kind_count = usize::from(has_any_subagent)
            + usize::from(has_any_swarm_identity)
            + usize::from(has_any_workflow_identity);
        if kind_count > 1 {
            return Err(
                "session cannot mix subagent, swarm worker, and workflow agent identities".into(),
            );
        }
        if let Some(parent_id) = self.subagent_parent_id.as_ref().filter(|_| !swarm_subagent) {
            let valid = self
                .subagent_policy
                .as_ref()
                .is_some_and(|p| p.validate().is_ok() && p.parent_session_id == *parent_id);
            if !valid {
                return Err(
                    "durable subagent child session is missing a valid subagent_policy".into(),
                );
            }
        }
        if has_any_swarm_identity {
            let valid = match (
                &self.swarm_id,
                &self.swarm_coordinator_id,
                &self.swarm_member_id,
                &self.swarm_member_name,
                &self.swarm_policy,
            ) {
                (Some(sid), Some(cid), Some(mid), Some(mname), Some(p)) => {
                    p.validate().is_ok()
                        && p.swarm_id == *sid
                        && p.coordinator_session_id == *cid
                        && p.member_id == *mid
                        && p.member_name == *mname
                }
                _ => false,
            };
            if !valid {
                return Err(
                    "swarm worker session is missing a complete, valid swarm_policy".into(),
                );
            }
        }
        if has_any_workflow_identity {
            let valid = match (
                &self.workflow_id,
                &self.workflow_parent_id,
                &self.workflow_agent_id,
                &self.workflow_agent_policy,
            ) {
                (Some(wid), Some(pid), Some(aid), Some(p)) => {
                    p.validate().is_ok()
                        && p.workflow_id == *wid
                        && p.parent_session_id == *pid
                        && p.agent_id == *aid
                }
                _ => false,
            };
            if !valid {
                return Err(
                    "workflow child session is missing a complete, valid workflow_agent_policy"
                        .into(),
                );
            }
        }
        if let Some(binding) = &self.execution_binding {
            if binding.is_colocated() {
                return self.require_colocated_admission();
            }
            if let Some(child) = binding.managed_child() {
                return if child.accepts(&self.id, &self.machine_id, &self.cwd)
                    && !self.provider_version.is_empty()
                    && !self.provider_generation_digest.is_empty()
                {
                    Ok(())
                } else {
                    Err("managed child does not match its pinned session".into())
                };
            }
            if let Some(auto_run) = binding.automation_run() {
                return if !self.is_orchestrated_child()
                    && self.subagent_policy.is_none()
                    && self.swarm_policy.is_none()
                    && auto_run.validate().is_ok()
                    && auto_run.accepts(&self.id, &self.machine_id, &self.cwd)
                    && !self.provider_version.is_empty()
                    && !self.provider_generation_digest.is_empty()
                    && auto_run.provider_generation_digest == self.provider_generation_digest
                    && !auto_run.target_executor_digest.is_empty()
                {
                    Ok(())
                } else {
                    Err(
                        "automation run binding does not match its pinned session and signed generation"
                            .into(),
                    )
                };
            }
            let binding = binding
                .for_runtime(&self.machine_id, &self.cwd)
                .map_err(str::to_owned)?;
            if self.provider_version.is_empty()
                || self.provider_generation_digest.is_empty()
                || !self
                    .provider_behavior
                    .as_ref()
                    .and_then(|value| value.execution.as_ref())
                    .is_some_and(|contract| {
                        contract.accepts(
                            binding.environment.protocol,
                            &binding.environment.executor_digest,
                        )
                    })
            {
                return Err(
                    "this Provider release does not support the bound execution environment".into(),
                );
            }
        }
        Ok(())
    }
}

fn legacy_agent_no() -> u32 {
    1
}
#[allow(clippy::trivially_copy_pass_by_ref)] // Serde passes a reference.
fn is_legacy_agent_no(agent_no: &u32) -> bool {
    *agent_no == 1
}
