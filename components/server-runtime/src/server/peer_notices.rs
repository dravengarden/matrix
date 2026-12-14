//! Session completion notices (docs/agent-api.md, "Session completion
//! notices"). A session that queues a prompt into another session with
//! `notify:true`, or creates one with an `initial_prompt` and `notify:true`,
//! gets one Matrix notice when that prompt's own turn ends (or its delegated
//! native goal settles), so it can end its turn instead of polling. While the turn runs, a watch also sends at most
//! [`MAX_REMINDERS`] no-activity reminders to the sender. Human requests and
//! Machine outages alert the owner; they never end the watch.
//!
//! A restart recovers saved watches from the Store's small restart record.
//! `GET /api/sessions/{id}/prompts/{prompt}` remains the authority on a prompt.

use std::sync::LazyLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::sol_delegation::gate;
use super::*;
use crate::core::PromptProgress;
use crate::store::agent_api_operations::peer_watches::{PeerWatch, PeerWatchAdmission};
use crate::store::agent_api_operations::prompt_evidence::DurablePromptBoundary;

mod advisories;
#[cfg(test)]
mod cutover_tests;
pub(in crate::server) mod durable;
pub(super) mod goal_creation;
mod inline;
pub(in crate::server) mod pending;
mod recovery;
mod registry;
#[cfg(test)]
mod startup_failure_tests;
mod wave;

pub use inline::{Wait, reply_handed_off};
pub use recovery::recover;
use recovery::{SavedReminder, Terminal, initial_startup_failure_revision};
pub(super) use recovery::{
    begin_confirmed_notice, recoverable_codex_watches, wake_confirmed_notice,
    write_confirmed_notice,
};
use tokio::time::Instant as DeadlineClock;

pub(super) use advisories::machine_offline;
pub(super) use registry::Registry;
use registry::{Attention, Observation, WatchState};

const POLL: Duration = Duration::from_secs(2);
/// A watch older than this stops silently; the sender can still read state.
const MAX_WATCH: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_WATCHES: usize = 256;
const EXCERPT_CHARS: usize = 1200;
/// A pending approval or in-session question older than this is reported.
const ATTENTION_REMINDER_AFTER: Duration = Duration::from_secs(2 * 60);
/// A busy turn with no activity for this long is reported once.
const IDLE_REMINDER_AFTER: Duration = Duration::from_secs(30 * 60);
/// Do not start a planner turn merely to report a stalled peer after this
/// much parent inactivity.
const IDLE_PARENT_ALERT_AFTER: Duration = Duration::from_mins(5);
const MAX_REMINDERS: usize = 3;
/// How long a created session's first prompt may stay unobserved before the
/// watch treats it as withdrawn (both creation paths queue it synchronously).
const CREATED_PROMPT_GRACE: Duration = Duration::from_secs(60);
/// A prompt still queued in a session that stayed crashed this long is
/// reported as stopped (the prompt stays queued for manual recovery).
const CRASHED_QUEUED_AFTER: Duration = Duration::from_secs(60);
/// Longest server-side wait of one progress request, below the CLI's 60 s
/// HTTP timeout so `cowboy api` can carry it.
const MAX_LONG_POLL_MS: u64 = 50_000;

static WATCHES: AtomicUsize = AtomicUsize::new(0);
/// This Controller process. Older receipts consult the persisted watch.
static GENERATION: LazyLock<String> = LazyLock::new(|| uuid::Uuid::new_v4().to_string());

/// One admitted watch slot, released when its watch ends or is never started.
pub struct Slot(());

impl Drop for Slot {
    fn drop(&mut self) {
        WATCHES.fetch_sub(1, Ordering::AcqRel);
    }
}

fn rejected(code: &str, next: &str) -> Value {
    json!({"status": "rejected", "error": code, "next": next})
}

/// Admit an Agent API command's `notify` option. `Err` is a definite refusal
/// receipt: nothing was submitted, and the same operation cannot run later.
pub fn admit(
    hub: &crate::core::Hub,
    name: &str,
    input: &mut Value,
    sender: &str,
) -> Result<Option<Slot>, Value> {
    let target = input["session_id"].as_str().unwrap_or_default().to_owned();
    if name != "queue.submit" && name != "sessions.create" {
        return Ok(None);
    }
    if let Some(wait) = input
        .as_object_mut()
        .and_then(|map| map.remove("wait_ms_before_async"))
        && (wait.as_u64().is_none() || input["notify"] != true)
    {
        return Err(rejected(
            "invalid_argument",
            "wait_ms_before_async requires a non-negative integer and notify:true.",
        ));
    }
    let Some(notify) = input.as_object_mut().and_then(|map| map.remove("notify")) else {
        return Ok(None);
    };
    let Some(notify) = notify.as_bool() else {
        return Err(rejected("invalid_argument", "notify is a boolean."));
    };
    if !notify {
        return Ok(None);
    }
    if name == "sessions.create" {
        let prompt = input["body"]["initial_prompt"].as_str();
        if prompt.is_none_or(|text| text.trim().is_empty()) {
            return Err(rejected(
                "notify_requires_initial_prompt",
                "Give body.initial_prompt to be notified when its turn ends.",
            ));
        }
        return reserve();
    }
    if target == sender {
        return Err(rejected(
            "notify_requires_another_session",
            "A prompt to this session runs after you end this turn.",
        ));
    }
    if input["force"] == true || input["delivery"].as_str().is_some_and(|d| d != "next_turn") {
        return Err(rejected(
            "notify_requires_next_turn",
            "Send with next_turn delivery to be notified.",
        ));
    }
    let empty = input["text"].as_str().is_none_or(|t| t.trim().is_empty())
        && input["content"].as_array().is_none_or(Vec::is_empty);
    if empty || hub.is_managed_child(&target) || hub.is_orchestrated_child(&target) {
        return Err(rejected(
            "notify_unavailable",
            "This prompt cannot run as its own turn of that session.",
        ));
    }
    reserve()
}

/// Take one of the process's [`MAX_WATCHES`] watch slots.
fn reserve() -> Result<Option<Slot>, Value> {
    if WATCHES.fetch_add(1, Ordering::AcqRel) >= MAX_WATCHES {
        WATCHES.fetch_sub(1, Ordering::AcqRel);
        return Err(rejected(
            "capacity",
            "Too many pending notices; retry with a new operation later.",
        ));
    }
    Ok(Some(Slot(())))
}

/// After an accepted `queue.submit`, start watching `prompt` (its queue id)
/// and name it in the receipt with the next step.
pub async fn after_command(
    state: &Arc<AppState>,
    slot: Option<Slot>,
    (sender, name, input): (&str, &str, &Value),
    prompt: &str,
    mut receipt: Value,
    wait: &mut Wait,
) -> Value {
    let Some(target) = input["session_id"].as_str() else {
        return receipt;
    };
    if name != "queue.submit" || receipt["status"] != "accepted" {
        return receipt;
    }
    receipt["prompt"] = json!(prompt);
    receipt["target"] = json!(target);
    receipt["next"] = json!(next_step(
        slot.is_some(),
        target == sender,
        &wait_command(target, prompt)
    ));
    if let Some(slot) = slot {
        receipt["notify"] = json!(true);
        receipt["watch"] = json!(*GENERATION);
        let owner = state
            .hub
            .session_info(sender)
            .and_then(|info| info.meta.owner_user_id);
        let watch = Watch::new(
            sender.to_owned(),
            owner,
            target.to_owned(),
            prompt.to_owned(),
            false,
        );
        return start_new_watch(state, slot, watch, wait, receipt).await;
    }
    receipt
}

/// After a `sessions.create` write, watch the created session's first prompt
/// when `notify` was admitted. A creation that failed releases the slot; a
/// created session without a first prompt cannot happen (admission requires
/// one). The receipt names the watched prompt like a `queue.submit` receipt,
/// so a replay reports its recovery state the same way.
pub async fn after_create(
    state: &Arc<AppState>,
    slot: Option<Slot>,
    sender: &str,
    mut receipt: Value,
    wait: &mut Wait,
) -> Value {
    let created = receipt["http_status"]
        .as_u64()
        .is_some_and(|status| (200..300).contains(&status));
    let Some(target) = receipt["result"]["session_id"]
        .as_str()
        .filter(|_| created)
        .map(str::to_owned)
    else {
        return receipt;
    };
    if state.hub.note_superseded_startup_failures(sender, &target) {
        session_trash::reap_startup_failures(state, Some(sender)).await;
    }
    let Some(slot) = slot else {
        return receipt;
    };
    // The creation handler names the exact id it gave the first prompt; the
    // probe only covers a handler that predates `initial_prompt_id`.
    let prompt = receipt["result"]["initial_prompt_id"]
        .as_str()
        .map_or_else(|| initial_prompt_cmid(&state.hub, &target), str::to_owned);
    receipt["prompt"] = json!(prompt);
    receipt["target"] = json!(target);
    receipt["notify"] = json!(true);
    receipt["watch"] = json!(*GENERATION);
    receipt["next"] = json!(next_step(true, false, ""));
    let owner = state
        .hub
        .session_info(sender)
        .and_then(|info| info.meta.owner_user_id);
    let watch = Watch::new(sender.to_owned(), owner, target, prompt, true);
    start_new_watch(state, slot, watch, wait, receipt).await
}

/// The id the creation path gave the session's first prompt: the execution
/// path queues `execution-initial:<id>`, the same-Machine and local paths
/// `initial:<id>`.
fn initial_prompt_cmid(hub: &crate::core::Hub, session: &str) -> String {
    let execution = format!("execution-initial:{session}");
    if hub.prompt_progress(session, &execution) == PromptProgress::Unknown {
        format!("initial:{session}")
    } else {
        execution
    }
}

/// A replayed operation, or pending when its outcome was never recorded.
pub async fn replayed(
    store: Option<&Store>,
    sender: &str,
    receipt: Option<Value>,
    domain_operation: &str,
) -> Result<Value, &'static str> {
    let Some(mut receipt) = receipt else {
        return Ok(
            json!({"status":"pending","outcome":"unknown","domain_operation":domain_operation}),
        );
    };
    let generation = receipt["watch"].as_str();
    if receipt["notify"] != true || generation == Some(GENERATION.as_str()) {
        return Ok(receipt);
    }
    let target = receipt["target"].as_str();
    let prompt = receipt["prompt"].as_str();
    let recovering = if let (Some(store), Some(target), Some(prompt), Some(generation)) =
        (store, target, prompt, generation)
    {
        store
            .peer_watch_exists(sender, target, prompt, generation)
            .await
            .map_err(|_| "unavailable")?
    } else {
        false
    };
    let tracking = if recovering {
        "restart tracking remains"
    } else {
        "no restart tracking remains"
    };
    let next = if let (Some(target), Some(prompt)) = (target, prompt) {
        format!(
            "Matrix restarted; {tracking}. Check with: {}",
            wait_command(target, prompt)
        )
    } else {
        format!("Matrix restarted; {tracking}. Read the session.")
    };
    receipt["notify"] = json!(if recovering { "recovering" } else { "lost" });
    receipt["next"] = json!(next);
    Ok(receipt)
}

/// A blocking wait that works with any installed `cowboy` CLI: each request
/// waits up to 50 s on the Controller, and the loop stops once the prompt's
/// state is no longer queued or running.
fn wait_command(target: &str, prompt: &str) -> String {
    format!(
        "for i in $(seq 11); do r=$(cowboy api GET '/api/sessions/{target}/prompts/{prompt}?wait_ms=50000') || break; \
         case \"$r\" in *'\"state\":\"queued\"'*|*'\"state\":\"running\"'*) ;; *) break;; esac; done; echo \"$r\""
    )
}

/// What the sender should do next.
fn next_step(notify: bool, own: bool, wait: &str) -> String {
    if own {
        return "This prompt runs after you end this turn.".into();
    }
    if notify {
        "End your turn; Matrix posts a notice into this session when that turn ends.".into()
    } else {
        format!("To act on its result, send with notify:true and end your turn, or run: {wait}")
    }
}

struct Watch {
    record: PeerWatch,
    /// A never-observed first prompt is still expected during this grace.
    grace: Option<Instant>,
}

impl Watch {
    fn new(
        sender: String,
        owner: Option<String>,
        target: String,
        prompt: String,
        create: bool,
    ) -> Self {
        Self {
            record: PeerWatch {
                sender,
                owner,
                target,
                prompt,
                kind: if create { "create" } else { "submit" }.into(),
                started_at_ms: chrono::Utc::now().timestamp_millis(),
                generation: GENERATION.clone(),
                sender_created_at_ms: None,
                target_created_at_ms: None,
                terminal: None,
                reminders: "[]".into(),
            },
            grace: create.then(|| Instant::now() + CREATED_PROMPT_GRACE),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    Finished {
        stop_reason: String,
        echo_seq: u64,
    },
    Stopped(Status),
    /// It ran, but its result left the bounded hot window.
    Ended,
    Withdrawn,
    Gone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TurnSummary {
    final_text: String,
    tool_calls: u32,
    usage: Option<crate::agent_model::TurnUsage>,
}

struct Settlement {
    terminal: Terminal,
    deferrable: bool,
}

impl From<Terminal> for Settlement {
    fn from(terminal: Terminal) -> Self {
        Self {
            terminal,
            deferrable: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ResolvedProgress {
    progress: PromptProgress,
    summary: Option<TurnSummary>,
}

impl From<PromptProgress> for ResolvedProgress {
    fn from(progress: PromptProgress) -> Self {
        Self {
            progress,
            summary: None,
        }
    }
}

/// A cold read must cross the write-behind fence, including events already
/// taken from the queue but not yet committed by the writer. Fence the
/// target Session and its dependencies, not unrelated Session writes.
async fn flush_prompt_evidence(hub: &Hub, target: &str) -> anyhow::Result<()> {
    if !hub.has_store_writer() {
        return Ok(());
    }
    let barrier = hub
        .session_store_barrier(target)
        .ok_or_else(|| anyhow::anyhow!("prompt evidence barrier unavailable"))?;
    match tokio::time::timeout(Duration::from_secs(5), barrier).await {
        Ok(Ok(Ok(true))) => Ok(()),
        _ => anyhow::bail!("prompt evidence barrier was not acknowledged"),
    }
}

/// Shared by live watches, recovered watches and the prompt-progress route.
/// A failed durable read is not evidence of a withdrawn or ended turn.
async fn resolve_prompt_progress(
    state: &AppState,
    target: &str,
    prompt: &str,
) -> anyhow::Result<ResolvedProgress> {
    resolve_prompt_progress_from(&state.hub, state.store.as_ref(), target, prompt).await
}

fn hot_progress(hub: &Hub, target: &str, prompt: &str) -> Option<ResolvedProgress> {
    match hub.prompt_progress(target, prompt) {
        PromptProgress::Unknown => None,
        PromptProgress::Finished { echo_seq, .. } => {
            // The echo may leave the hot tail between the two Hub reads.
            let turn = hub.hot_turn_summary(target, echo_seq)?;
            Some(ResolvedProgress {
                progress: PromptProgress::Finished {
                    stop_reason: turn.stop_reason,
                    echo_seq,
                },
                summary: Some(TurnSummary {
                    final_text: turn.final_text,
                    tool_calls: turn.tool_calls,
                    usage: turn.usage,
                }),
            })
        }
        progress => Some(progress.into()),
    }
}

async fn resolve_prompt_progress_from(
    hub: &Hub,
    store: Option<&Store>,
    target: &str,
    prompt: &str,
) -> anyhow::Result<ResolvedProgress> {
    // A live turn can finish after the durable snapshot was taken. Retry
    // that observation, not an unavailable Store or failed write barrier.
    for _ in 0..3 {
        match read_prompt_progress(hub, store, target, prompt).await {
            Ok(resolved) => return Ok(resolved),
            Err(ProgressReadError::SequenceChanged) => {}
            Err(ProgressReadError::Unavailable(error)) => return Err(error),
        }
    }
    anyhow::bail!("prompt evidence changed during durable read after three attempts")
}

enum ProgressReadError {
    SequenceChanged,
    Unavailable(anyhow::Error),
}

impl From<anyhow::Error> for ProgressReadError {
    fn from(error: anyhow::Error) -> Self {
        Self::Unavailable(error)
    }
}

async fn read_prompt_progress(
    hub: &Hub,
    store: Option<&Store>,
    target: &str,
    prompt: &str,
) -> Result<ResolvedProgress, ProgressReadError> {
    if let Some(hot) = hot_progress(hub, target, prompt) {
        return Ok(hot);
    }
    let Some(store) = store else {
        return Ok(PromptProgress::Unknown.into());
    };
    let through = hub.last_event_seq(target);
    flush_prompt_evidence(hub, target).await?;
    let evidence = store.prompt_turn_evidence(target, prompt).await?;
    let open = if let Some(evidence) = evidence {
        match evidence.boundary {
            DurablePromptBoundary::Finished {
                stop_reason,
                final_text,
                tool_calls,
                usage,
                ..
            } => {
                return Ok(ResolvedProgress {
                    progress: PromptProgress::Finished {
                        stop_reason,
                        echo_seq: evidence.echo_seq,
                    },
                    summary: Some(TurnSummary {
                        final_text,
                        tool_calls,
                        usage,
                    }),
                });
            }
            DurablePromptBoundary::Interrupted => {
                return Ok(PromptProgress::Stopped(Status::Interrupted).into());
            }
            DurablePromptBoundary::Open => true,
        }
    } else {
        false
    };
    let Some(status) = hub.status(target) else {
        return Ok(PromptProgress::Gone.into());
    };
    let busy = hub.session_has_in_flight_prompt(target)
        || matches!(status, Status::Busy | Status::Starting);
    if open {
        if busy {
            return Ok(PromptProgress::Running.into());
        }
        // A TurnEnd could have arrived after the read snapshot was taken.
        // Retry rather than reporting an interruption for that completed turn.
        if hub.last_event_seq(target) != through {
            return Err(ProgressReadError::SequenceChanged);
        }
        return Ok(PromptProgress::Stopped(status).into());
    }
    if busy && store.has_unretired_prompt_dispatch(target, prompt).await? {
        return Ok(PromptProgress::Running.into());
    }
    // Likewise, do not mistake a newly persisted echo for a withdrawal.
    if hub.last_event_seq(target) != through {
        return Err(ProgressReadError::SequenceChanged);
    }
    Ok(hot_progress(hub, target, prompt).unwrap_or_else(|| PromptProgress::Unknown.into()))
}

async fn start_new_watch(
    state: &Arc<AppState>,
    slot: Slot,
    watch: Watch,
    wait: &mut Wait,
    mut receipt: Value,
) -> Value {
    let deadline = DeadlineClock::now() + MAX_WATCH;
    // Admit under the `[sender, target]` session locks first: a watch is
    // never started for a sender or target that Trash already took.
    if let Some(store) = &state.store {
        let refusal = match recovery::persist(store, &watch.record).await {
            Some(PeerWatchAdmission::SenderUnavailable) => Some("sender_unavailable"),
            Some(PeerWatchAdmission::TargetUnavailable) => Some("target_unavailable"),
            Some(PeerWatchAdmission::Admitted) | None => None,
        };
        if let Some(code) = refusal {
            if let Some(object) = receipt.as_object_mut() {
                object.remove("watch");
            }
            receipt["notify"] = json!("unavailable");
            receipt["notify_refusal"] = json!(code);
            receipt["next"] = json!(format!(
                "The prompt was queued but no completion notice will arrive ({code}). Check with: {}",
                wait_command(&watch.record.target, &watch.record.prompt)
            ));
            drop(slot);
            return receipt;
        }
    }
    let registration = gate::register(
        state,
        &watch.record,
        wait.take_delegation_reservation(),
        || registry::Registration::new(Arc::clone(state), slot, &watch),
    );
    let inline = wait.start(&mut receipt);
    spawn_watch(state, registration, watch, deadline, false, inline);
    receipt
}

fn spawn_watch(
    state: &Arc<AppState>,
    registration: registry::Registration,
    watch: Watch,
    deadline: DeadlineClock,
    ran: bool,
    mut inline: Option<inline::Window>,
) {
    let state = Arc::clone(state);
    tokio::spawn(async move {
        let settled = tokio::select! {
            settled = watch_prompt(&state, &registration, &watch, deadline, ran, &mut inline) => settled,
            () = registration.refresh_attention() => return,
        };
        recovery::finish_live(&state, &registration, &watch.record, settled).await;
    });
}

async fn watch_prompt(
    state: &AppState,
    registration: &registry::Registration,
    watch: &Watch,
    deadline: DeadlineClock,
    mut ran: bool,
    inline: &mut Option<inline::Window>,
) -> Settlement {
    // Whether the prompt was ever observed (queued, running or echoed). Only
    // a never-observed first prompt of a created session gets the grace.
    let mut seen = false;
    let mut crashed_since: Option<Instant> = None;
    let mut saved: Vec<SavedReminder> =
        serde_json::from_str(&watch.record.reminders).unwrap_or_default();
    let mut reminders = Reminders::from_saved(&saved);
    let mut offline = advisories::Offline::default();
    let mut goal = pending::GoalWatch::new(state, &watch.record);
    while inline::poll(deadline, inline).await {
        if state.hub.status(&watch.record.sender).is_none() {
            return Terminal::Discard.into();
        }
        let now = Instant::now();
        let resolved = match goal.resolve(state, &watch.record).await {
            Ok(resolved) => resolved,
            Err(error) => {
                tracing::warn!(target = %watch.record.target, prompt = %watch.record.prompt, %error,
                    "peer watch prompt evidence unavailable; polling will retry");
                continue;
            }
        };
        let progress = resolved.progress;
        seen |= matches!(
            progress,
            PromptProgress::Queued | PromptProgress::Running | PromptProgress::Finished { .. }
        );
        if progress == PromptProgress::Unknown
            && !seen
            && watch.grace.is_some_and(|until| now < until)
        {
            continue;
        }
        let machine_offline = offline.observe(state, &watch.record, now).await;
        let status = state.hub.status(&watch.record.target);
        // A session that crashed (for example a failed workspace preparation)
        // keeps its prompt queued for manual recovery: report it once the
        // crash has lasted, instead of holding the watch for a day.
        crashed_since = (progress == PromptProgress::Queued && status == Some(Status::Crashed))
            .then(|| crashed_since.unwrap_or(now));
        let outcome = if initial_startup_failure_revision(&state.hub, &watch.record).is_some()
            && (progress == PromptProgress::Unknown
                || state.hub.session_is_trashed(&watch.record.target))
        {
            // A superseded launch in Trash cannot run its retained queue.
            // Still deliver the original failure, not a withdrawal or silence.
            Ok(Outcome::Stopped(Status::Crashed))
        } else {
            match crashed_since {
                Some(since) if now.duration_since(since) >= CRASHED_QUEUED_AFTER => {
                    Ok(Outcome::Stopped(Status::Crashed))
                }
                _ => settle(progress.clone(), ran, status),
            }
        };
        match outcome {
            Ok(outcome) => {
                reminders
                    .withdraw_all(&state.hub, state.store.as_ref(), &watch.record.sender)
                    .await;
                return finish_watch(
                    state,
                    registration,
                    watch,
                    &outcome,
                    resolved.summary.as_ref(),
                    inline,
                )
                .await;
            }
            Err(now_ran) => ran = now_ran,
        }
        let mut observed = observe_executor(state, &watch.record.target, goal.pending());
        if machine_offline || progress != PromptProgress::Running {
            observed.idle = None;
        }
        cache_metrics_api::heartbeat::peer_progress(state, &watch.record, &progress);
        reminders
            .withdraw_resolved(
                &state.hub,
                state.store.as_ref(),
                &watch.record.sender,
                &observed,
            )
            .await;
        let last_reminder = match reminders.next(&observed, now) {
            Some((kind @ (Reminder::Approval | Reminder::Question), ids)) => {
                state.peer_watches.flush_for_sender(&watch.record.sender);
                let mut notified = false;
                if watch.record.owner.is_some() {
                    for id in ids {
                        if advisories::request(state, &watch.record, &id).await {
                            notified = true;
                        } else {
                            reminders.reminded.remove(&id);
                        }
                    }
                }
                notified.then_some(kind)
            }
            Some((kind @ Reminder::Idle, ids)) => {
                if let Some(window) = inline.as_mut() {
                    if let Some(title) = deliverable_title(&state.hub, &watch.record) {
                        window.remind(reminder_text(
                            &watch.record.target,
                            &title,
                            &watch.record.prompt,
                            kind,
                        ));
                    }
                    continue;
                }
                match send_idle_advisory(state, watch, &mut reminders, &mut saved, ids).await {
                    Ok(reminder) => reminder,
                    Err(()) => return Terminal::Discard.into(),
                }
            }
            None => None,
        };
        registration.observe(
            observed.into_watch(
                if ran {
                    WatchState::Running
                } else {
                    WatchState::Queued
                },
                machine_offline,
            ),
            last_reminder,
        );
    }
    reminders
        .withdraw_all(&state.hub, state.store.as_ref(), &watch.record.sender)
        .await;
    Terminal::Discard.into()
}

async fn finish_watch(
    state: &AppState,
    registration: &registry::Registration,
    watch: &Watch,
    outcome: &Outcome,
    summary: Option<&TurnSummary>,
    inline: &mut Option<inline::Window>,
) -> Settlement {
    let (terminal, result) = loop {
        match completion(state, watch, outcome, summary).await {
            Ok(completed) => break completed,
            Err(error) => {
                // Refusal recording must be durable before either delivery
                // route can expose this outcome. Leave the watch recoverable
                // if the Controller stops before its write succeeds.
                tracing::warn!(%error, "executor outcome settlement will retry");
                if *state.shutdown.borrow() {
                    return Terminal::Discard.into();
                }
                tokio::time::sleep(POLL).await;
            }
        }
    };
    let deferrable = wave::is_wave_deferrable(outcome, &terminal, summary);
    match (inline.take(), result) {
        (Some(window), Some(result)) => {
            let mut offered = false;
            let terminal = window
                .finish(
                    inline::Delivery {
                        hub: &state.hub,
                        store: state.store.as_ref(),
                        registry: &state.peer_watches,
                        shutdown: &state.shutdown,
                    },
                    watch,
                    terminal,
                    result,
                    || {
                        // Do not hold the executor's open slot while the
                        // planner consumes an offered inline result.
                        registration.hide();
                        offered = true;
                    },
                )
                .await;
            // A result which may have been delivered inline has its own
            // immediate fallback. A window that never offered a result
            // participates in the asynchronous barrier normally.
            Settlement {
                terminal,
                deferrable: deferrable && !offered,
            }
        }
        _ => Settlement {
            terminal,
            deferrable,
        },
    }
}

fn observe_executor(state: &AppState, target: &str, pending_goal: bool) -> Observed {
    observe_executor_live(&state.hub, target, pending_goal, |meta| {
        call_approval_input(state, meta)
    })
}

fn observe_executor_live(
    hub: &Hub,
    target: &str,
    pending_goal: bool,
    approval_for: impl Fn(&crate::core::SessionMeta) -> Option<Value>,
) -> Observed {
    hub.session_info(target)
        .map(|info| {
            let delegated = hub.is_delegated_executor(target);
            let mut inputs = if delegated {
                hub.pending_attention_inputs(target)
            } else {
                Vec::new()
            };
            let (approvals, questions) = if delegated {
                let ids = |kind| {
                    inputs
                        .iter()
                        .filter(|input| input["kind"] == kind)
                        .filter_map(|input| input["request_id"].as_str().map(str::to_owned))
                        .collect()
                };
                (ids("permission"), ids("question"))
            } else {
                hub.pending_attention_ids(target).unwrap_or_default()
            };
            let idle = hub
                .session_last_activity(target)
                .map_or(Duration::ZERO, |at| at.elapsed());
            let mut observed = Observed::of(&info.meta, approvals, questions, idle);
            // A live native goal also owns the idle gap between its turns.
            if pending_goal
                && info.meta.status == Status::Running
                && !info.meta.paused
                && info.meta.resource_wait.is_none()
                && observed.approvals.is_empty()
                && observed.questions.is_empty()
            {
                observed.idle = Some(idle);
            }
            if delegated {
                if let Some(approval) = approval_for(&info.meta) {
                    // The call's own occurrence already notifies the owner.
                    // It holds the idle clock but needs no native reminder.
                    inputs.push(approval);
                    observed.idle = None;
                }
                observed.inputs = inputs;
            }
            observed
        })
        .unwrap_or_default()
}

/// One managed-call approval is an aggregate prompt, exactly as it is in
/// the child's overlay. The first presented approval id identifies that
/// row; all request ids (not just those with visible items) bind the answer.
pub(super) fn call_approval_input(
    state: &AppState,
    meta: &crate::core::SessionMeta,
) -> Option<Value> {
    if matches!(
        meta.status,
        Status::Exited | Status::Crashed | Status::Interrupted
    ) {
        return None;
    }
    let approval = state
        .managed_calls
        .approvals
        .view(&meta.id, &meta.provider)?;
    project_call_approval(&meta.id, &approval)
}

fn project_call_approval(child: &str, approval: &Value) -> Option<Value> {
    let request_id = approval["request_ids"].as_array()?.first()?.as_str()?;
    // ttl_ms decreases on every read; it is not part of an observation's
    // identity. Approvals::view prunes expired requests before projecting.
    Some(json!({
        "kind": "call_approval",
        "child": child,
        "request_id": request_id,
        "title": "Agent call approval",
        "summary": "Review the pending agent calls.",
        "request_ids": approval["request_ids"],
        "prompt_revision": approval["prompt_revision"],
        "reason": approval["reason"],
        "items": approval["items"],
    }))
}

async fn send_advisory(
    state: &AppState,
    watch: &Watch,
    reminders: &mut Reminders,
    saved: &mut Vec<SavedReminder>,
    kind: Reminder,
    ids: Vec<String>,
) -> Result<Option<Reminder>, ()> {
    let Some(title) = deliverable_title(&state.hub, &watch.record) else {
        return Ok(None);
    };
    let key = format!(
        "{}:{}:r{}",
        watch.record.target, watch.record.prompt, reminders.sent
    );
    let text = reminder_text(&watch.record.target, &title, &watch.record.prompt, kind);
    let entry = SavedReminder::new(&key, kind, ids);
    let cmid = entry.cmid.clone();
    let ids = entry.ids.clone();
    saved.push(entry);
    if !recovery::save_reminders(state, &watch.record, saved).await {
        return Ok(None);
    }
    if let Some(store) = &state.store {
        match recovery::same_recovered_sessions(store, &state.hub, &watch.record).await {
            Ok(true) => {}
            Ok(false) => return Err(()),
            Err(error) => {
                tracing::warn!(sender = %watch.record.sender, %error, "peer reminder identity check unavailable");
                return Ok(None);
            }
        }
    }
    // Ownership may have changed while the durable write was pending.
    if deliverable_title(&state.hub, &watch.record).is_none() {
        return Ok(None);
    }
    cache_metrics_api::heartbeat::reminder(state, &watch.record, &cmid);
    let admitted = match &state.store {
        Some(store) => {
            let spec = durable::Spec {
                sender: &watch.record.sender,
                owner: watch.record.owner.as_deref(),
                cmid: &cmid,
                kind: crate::store::PeerNoticeKind::Reminder,
                member_keys: vec![durable::member_key(&watch.record)],
                startup_failure_json: None,
                text: &text,
                watches: Vec::new(),
            };
            match durable::commit(state, store, &watch.record, spec).await {
                Ok(()) => true,
                Err(error) => {
                    tracing::warn!(sender = %watch.record.sender, %error, "peer reminder was not durably queued");
                    false
                }
            }
        }
        None => state
            .hub
            .submit_peer_notice(&watch.record.sender, &key, text),
    };
    reminders.track(kind, ids, Some(cmid));
    Ok(admitted.then_some(kind))
}

async fn send_idle_advisory(
    state: &AppState,
    watch: &Watch,
    reminders: &mut Reminders,
    saved: &mut Vec<SavedReminder>,
    ids: Vec<String>,
) -> Result<Option<Reminder>, ()> {
    let sender = &watch.record.sender;
    let status = state.hub.status(sender);
    let cold_parent = status == Some(Status::Exited)
        || (status != Some(Status::Busy)
            && state
                .hub
                .session_idle_for(sender)
                .is_some_and(|idle| idle >= IDLE_PARENT_ALERT_AFTER));
    if !cold_parent {
        return send_advisory(state, watch, reminders, saved, Reminder::Idle, ids).await;
    }
    if !advisories::idle(state, &watch.record).await {
        // A transient Store failure must not spend the only idle alert.
        if watch.record.owner.is_some()
            && state.store.is_some()
            && deliverable_title(&state.hub, &watch.record).is_some()
        {
            reminders.idle_sent = false;
            reminders.sent = reminders.sent.saturating_sub(1);
        }
        return Ok(None);
    }
    // Keep the spent reminder across restart too. Its id never enters the
    // parent's queue; recovering/withdrawing it is therefore a no-op.
    let key = format!(
        "{}:{}:r{}",
        watch.record.target, watch.record.prompt, reminders.sent
    );
    saved.push(SavedReminder::new(&key, Reminder::Idle, ids));
    recovery::save_reminders(state, &watch.record, saved).await;
    Ok(Some(Reminder::Idle))
}

async fn poll_before(deadline: DeadlineClock) -> bool {
    let wake = (DeadlineClock::now() + POLL).min(deadline);
    tokio::time::sleep_until(wake).await;
    DeadlineClock::now() < deadline
}

/// What one observation of a running watched turn shows. Not running is the
/// default: nothing pending and no idle clock.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Observed {
    /// Pending tool approvals (and requests whose kind is unknown) by id.
    approvals: Vec<String>,
    /// Pending in-session questions for the human by id.
    questions: Vec<String>,
    /// Time since the turn's last activity; `None` while held (paused,
    /// waiting on a resource or on the human) or not busy.
    idle: Option<Duration>,
    /// Owner-facing projection for delegated executors only.
    inputs: Vec<Value>,
}

impl Observed {
    fn of(
        meta: &crate::core::SessionMeta,
        approvals: Vec<String>,
        questions: Vec<String>,
        idle: Duration,
    ) -> Self {
        let held = meta.paused
            || meta.resource_wait.is_some()
            || !approvals.is_empty()
            || !questions.is_empty();
        Self {
            approvals,
            questions,
            idle: (meta.status == Status::Busy && !held).then_some(idle),
            inputs: Vec::new(),
        }
    }

    fn into_watch(self, state: WatchState, offline: bool) -> Observation {
        let attention = if offline {
            Some(Attention::Offline)
        } else if !self.approvals.is_empty()
            || self
                .inputs
                .iter()
                .any(|input| input["kind"] == "call_approval")
        {
            Some(Attention::Approval)
        } else if !self.questions.is_empty() {
            Some(Attention::Question)
        } else {
            None
        };
        Observation {
            state,
            attention,
            inputs: self.inputs,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum Reminder {
    Approval,
    Question,
    Idle,
}

/// Bounded reminder state of one watch. Each pending request is reminded
/// once, timed from when the watch first saw that request id; the idle
/// reminder counts only unheld time and is sent once per watch; never more
/// than [`MAX_REMINDERS`]. A reminder still queued in the sender when its
/// condition clears (or the watch ends) is withdrawn, so a stale reminder
/// never starts a sender turn.
#[derive(Debug, Default)]
struct Reminders {
    sent: usize,
    first_seen: std::collections::HashMap<String, Instant>,
    reminded: std::collections::HashSet<String>,
    unheld_since: Option<Instant>,
    idle_sent: bool,
    /// Reminders that may still sit in the sender's queue.
    outstanding: Vec<(Reminder, Vec<String>, String)>,
}

impl Reminders {
    fn from_saved(saved: &[SavedReminder]) -> Self {
        Self {
            sent: saved
                .iter()
                .filter_map(SavedReminder::index)
                .max()
                .unwrap_or(0),
            reminded: saved
                .iter()
                .flat_map(|entry| entry.ids.iter().cloned())
                .collect(),
            idle_sent: saved.iter().any(|entry| entry.kind == Reminder::Idle),
            ..Self::default()
        }
    }

    fn next(&mut self, seen: &Observed, now: Instant) -> Option<(Reminder, Vec<String>)> {
        let pending: std::collections::HashSet<&String> =
            seen.approvals.iter().chain(&seen.questions).collect();
        self.first_seen.retain(|id, _| pending.contains(id));
        for id in &pending {
            self.first_seen.entry((*id).clone()).or_insert(now);
        }
        self.unheld_since = seen.idle.map(|_| self.unheld_since.unwrap_or(now));
        let due = |ids: &[String], this: &Self| -> Vec<String> {
            ids.iter()
                .filter(|id| !this.reminded.contains(*id))
                .filter(|id| {
                    this.first_seen
                        .get(*id)
                        .is_some_and(|at| now.duration_since(*at) >= ATTENTION_REMINDER_AFTER)
                })
                .cloned()
                .collect()
        };
        let (reminder, ids) = {
            let approvals = due(&seen.approvals, self);
            let questions = due(&seen.questions, self);
            if !approvals.is_empty() {
                (Reminder::Approval, approvals)
            } else if !questions.is_empty() {
                (Reminder::Question, questions)
            } else {
                // Idle counts only the current unheld stretch.
                let unheld = self.unheld_since.map(|at| now.duration_since(at));
                let idle = seen.idle.zip(unheld).map(|(idle, unheld)| idle.min(unheld));
                if self.sent >= MAX_REMINDERS
                    || self.idle_sent
                    || idle.is_none_or(|idle| idle < IDLE_REMINDER_AFTER)
                {
                    return None;
                }
                self.idle_sent = true;
                (Reminder::Idle, Vec::new())
            }
        };
        self.reminded.extend(ids.iter().cloned());
        self.sent += usize::from(reminder == Reminder::Idle);
        Some((reminder, ids))
    }

    fn track(&mut self, reminder: Reminder, ids: Vec<String>, cmid: Option<String>) {
        if let Some(cmid) = cmid {
            self.outstanding.push((reminder, ids, cmid));
        }
    }

    /// Withdraw queued reminders whose condition no longer holds: every
    /// request they named was answered, or the idle turn showed activity.
    /// An unclaimed reminder retires its ledger row atomically with its
    /// queue copy; a claimed or echoed one is left to reconciliation.
    async fn withdraw_resolved(
        &mut self,
        hub: &crate::core::Hub,
        store: Option<&Store>,
        sender: &str,
        seen: &Observed,
    ) {
        let mut kept = Vec::new();
        for (reminder, ids, cmid) in std::mem::take(&mut self.outstanding) {
            let holds = match reminder {
                Reminder::Approval => ids.iter().any(|id| seen.approvals.contains(id)),
                Reminder::Question => ids.iter().any(|id| seen.questions.contains(id)),
                Reminder::Idle => seen.idle.is_some_and(|idle| idle >= IDLE_REMINDER_AFTER),
            };
            if holds {
                kept.push((reminder, ids, cmid));
            } else {
                durable::withdraw_reminder(hub, store, sender, &cmid).await;
            }
        }
        self.outstanding = kept;
    }

    async fn withdraw_all(&mut self, hub: &crate::core::Hub, store: Option<&Store>, sender: &str) {
        for (_, _, cmid) in std::mem::take(&mut self.outstanding) {
            durable::withdraw_reminder(hub, store, sender, &cmid).await;
        }
    }
}

fn reminder_text(target: &str, title: &str, prompt: &str, reminder: Reminder) -> String {
    let what = match reminder {
        Reminder::Approval => {
            "has been waiting over 2 minutes for a tool approval. Only the human can \
             approve it, in that session; tell them if they should"
        }
        Reminder::Question => {
            "has been waiting over 2 minutes for an answer to a question it asked the \
             human in that session. Only the human can answer it there"
        }
        Reminder::Idle => {
            "has shown no activity for 30 minutes while busy. It may be stuck; Matrix \
             does not stop it"
        }
    };
    format!(
        "[Matrix] Reminder: session {target}{title}, running your message {prompt}, {what}. \
         This is not the end of its turn: your completion notice still follows. Inspect it \
         with matrix_read: matrix.sessions.history(\"{target}\",{{limit:6,chars:2000}})."
    )
}

/// The watch's decision for one observation: an outcome, or keep waiting
/// (carrying whether the current dispatch attempt reached the worker). A
/// requeue starts a new attempt.
fn settle(progress: PromptProgress, ran: bool, status: Option<Status>) -> Result<Outcome, bool> {
    match progress {
        PromptProgress::Gone => Ok(Outcome::Gone),
        PromptProgress::Queued => Err(false),
        PromptProgress::Running => Err(true),
        PromptProgress::Finished {
            stop_reason,
            echo_seq,
        } => Ok(Outcome::Finished {
            stop_reason,
            echo_seq,
        }),
        PromptProgress::Stopped(status) => Ok(Outcome::Stopped(status)),
        // It ran, and its evidence left the hot window during a long turn:
        // the turn ends when the session stops being busy.
        PromptProgress::Unknown if ran => match status {
            Some(Status::Busy | Status::Starting) => Err(true),
            Some(_) => Ok(Outcome::Ended),
            None => Ok(Outcome::Gone),
        },
        // The watch saw it queued (it starts right after admission), so it
        // left the queue without reaching the worker.
        PromptProgress::Unknown => Ok(Outcome::Withdrawn),
    }
}

/// Capture the outcome before retrying notice delivery. Both inline and
/// asynchronous paths use this same full-text classification, as does recovery.
async fn completion(
    state: &AppState,
    watch: &Watch,
    outcome: &Outcome,
    summary: Option<&TurnSummary>,
) -> anyhow::Result<(Terminal, Option<Value>)> {
    let Some(title) = deliverable_title(&state.hub, &watch.record) else {
        return Ok((Terminal::Discard, None));
    };
    let record = &watch.record;
    let delegated = gate::delegation(
        &state.hub,
        &record.sender,
        record.owner.as_deref(),
        &record.target,
    );
    let detail = summary
        .filter(|_| matches!(outcome, Outcome::Finished { .. }))
        .and_then(|turn| managed_calls::provider_refusal(&turn.final_text));
    let paused_until = if detail.is_some()
        && delegated
            .as_ref()
            .is_some_and(|(provider, _)| provider == "codex")
    {
        gate::record_refusal(
            state,
            &record.sender,
            record.owner.as_deref(),
            &record.target,
            &record.prompt,
        )
        .await?
    } else {
        None
    };
    // A refusal prefix can be entirely outside the returned tail.
    let reply = summary.map(|turn| tail(&turn.final_text));
    let guidance = detail.map(|_| refusal_guidance(paused_until));
    let mut text = if let (Some(detail), Some(guidance)) = (detail, guidance.as_deref()) {
        format!(
            "[Matrix] Session {}{title} refused your message {}: {detail}. {guidance} {}",
            record.target,
            record.prompt,
            read_hint(&record.target)
        )
    } else {
        notice_text(
            &record.target,
            &title,
            &record.prompt,
            outcome,
            reply.as_deref(),
        )
    };
    let (pending_work, pending_reviews) = if matches!(outcome, Outcome::Finished { .. }) {
        pending::lines(state, &record.target).await
    } else {
        (None, None)
    };
    for line in [&pending_work, &pending_reviews].into_iter().flatten() {
        text.push('\n');
        text.push_str(line);
    }
    let key = format!("{}:{}", record.target, record.prompt);
    let (code, reason) = match outcome {
        Outcome::Finished { stop_reason, .. } => ("finished", Some(stop_reason.as_str())),
        Outcome::Stopped(status) => ("stopped", Some(status_code(*status))),
        Outcome::Ended => ("ended", None),
        Outcome::Withdrawn => ("withdrawn", None),
        Outcome::Gone => ("gone", None),
    };
    let code = if detail.is_some() { "refused" } else { code };
    let read = (!matches!(outcome, Outcome::Gone)).then(|| read_hint(&record.target));
    let mut result = json!({
        "outcome": code, "stop_reason": reason, "reply_tail": reply, "read": read, "pending_work": pending_work,
    });
    if let Some(reviews) = &pending_reviews {
        result["pending_reviews"] = json!(reviews);
    }
    if let Some(detail) = detail {
        result["detail"] = json!(detail);
        result["next"] = json!(guidance);
        if let Some(until) = paused_until {
            result["paused_until_ms"] = json!(until);
        }
    }
    if matches!(outcome, Outcome::Finished { .. })
        && state.hub.is_delegated_executor(&record.target)
        && let Some(turn) = summary
    {
        text.push_str(&format!("\nTurn facts: {} tool calls.", turn.tool_calls));
        result["turn_facts"] = json!({"tool_calls": turn.tool_calls});
    }
    if let Some((provider, setting)) = delegated {
        managed_calls::record_executor(
            &state.hub,
            record,
            &provider,
            setting["preset"].as_str(),
            code,
            detail,
            summary.and_then(|turn| turn.usage),
        );
    }
    let terminal = if let Some(detail) = detail {
        Terminal::refused(key, text, detail)
    } else {
        Terminal::notice(key, text).with_startup_failure(
            matches!(outcome, Outcome::Stopped(Status::Crashed))
                .then(|| initial_startup_failure_revision(&state.hub, record))
                .flatten(),
        )
    };
    Ok((terminal, Some(result)))
}

fn refusal_guidance(paused_until: Option<i64>) -> String {
    let mut next = "Take back this task; respect the provider refusal and do not resend the refused task to Sol.".to_owned();
    if let Some(until) = paused_until {
        let until = chrono::DateTime::from_timestamp_millis(until)
            .map_or_else(|| until.to_string(), |time| time.to_rfc3339());
        next.push_str(&format!(" Repeated refusals paused policy delegation for this parent until {until} (24 hours from the latest refusal)."));
    }
    next
}

/// The target's title for a notice, or `None` when the notice must not be
/// delivered: the sender is gone, closing or no longer owned by the owner that
/// asked, or the target now belongs to another owner.
fn deliverable_title(hub: &Hub, record: &PeerWatch) -> Option<String> {
    let sender = hub.session_info(&record.sender)?;
    if sender.meta.closing || sender.meta.owner_user_id != record.owner {
        return None;
    }
    let target = hub.session_info(&record.target);
    if target
        .as_ref()
        .is_some_and(|info| info.meta.owner_user_id != record.owner)
    {
        return None;
    }
    Some(
        target
            .map(|info| format!(" ({})", info.meta.title.replace(['\n', '\r'], " ")))
            .unwrap_or_default(),
    )
}

fn read_hint(target: &str) -> String {
    format!(
        "Read it with matrix_read: matrix.sessions.history(\"{target}\",{{limit:6,chars:2000}})."
    )
}

fn notice_text(
    target: &str,
    title: &str,
    prompt: &str,
    outcome: &Outcome,
    reply: Option<&str>,
) -> String {
    let read = read_hint(target);
    match outcome {
        Outcome::Finished { stop_reason, .. } => {
            let excerpt = reply
                .filter(|text| !text.is_empty())
                .map(|text| format!(" Its last reply ends:\n\n{text}\n\n"))
                .unwrap_or_else(|| " ".to_owned());
            format!(
                "[Matrix] Session {target}{title} finished the turn for your message {prompt}: \
                 {stop_reason}.{excerpt}{read}"
            )
        }
        Outcome::Stopped(status) => format!(
            "[Matrix] Session {target}{title} stopped before finishing your message {prompt}: \
             {}. {read}",
            status_code(*status)
        ),
        Outcome::Ended => format!(
            "[Matrix] Session {target}{title} ended the turn for your message {prompt}; its \
             result is no longer in memory. {read}"
        ),
        Outcome::Withdrawn => format!(
            "[Matrix] Your message {prompt} to session {target}{title} left its queue without \
             running (removed or moved to drafts). {read}"
        ),
        Outcome::Gone => format!(
            "[Matrix] Session {target}{title} was deleted before your message {prompt} finished."
        ),
    }
}

fn status_code(status: Status) -> &'static str {
    match status {
        Status::Starting => "starting",
        Status::Running => "idle",
        Status::Busy => "busy",
        Status::Exited => "exited",
        Status::Crashed => "crashed",
        Status::Interrupted => "interrupted",
    }
}

/// The last `EXCERPT_CHARS` characters, whole characters only.
fn tail(text: &str) -> String {
    let text = text.trim();
    let count = text.chars().count();
    if count <= EXCERPT_CHARS {
        return text.to_owned();
    }
    let tail: String = text.chars().skip(count - EXCERPT_CHARS).collect();
    format!("…{tail}")
}

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/sessions/{id}/prompts/{prompt}", get(progress))
        .route("/api/sessions/{id}/watches", get(registry::read))
}

#[derive(serde::Deserialize)]
struct ProgressQuery {
    #[serde(default)]
    wait_ms: u64,
}

/// `GET /api/sessions/{id}/prompts/{prompt}[?wait_ms=N]`: where one queued
/// prompt stands, bound to its own turn. With `wait_ms` (at most 50 s) it
/// answers as soon as the prompt is no longer queued or running. Read-only;
/// it never wakes a worker.
async fn progress(
    State(state): State<Arc<AppState>>,
    Path((session_id, prompt)): Path<(String, String)>,
    Query(query): Query<ProgressQuery>,
) -> Response {
    let deadline = Instant::now() + Duration::from_millis(query.wait_ms.min(MAX_LONG_POLL_MS));
    let mut goal = pending::GoalWatch::for_prompt(&state, &session_id, &prompt);
    let resolved = loop {
        let resolved = match goal.resolve_prompt(&state, &session_id, &prompt).await {
            Ok(resolved) => resolved,
            Err(error) => {
                tracing::warn!(session = %session_id, %error, "prompt progress evidence unavailable");
                return (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "prompt evidence unavailable",
                )
                    .into_response();
            }
        };
        if !resolved.progress.pending() || Instant::now() + POLL / 2 >= deadline {
            break resolved;
        }
        tokio::time::sleep(POLL / 2).await;
    };
    let progress = resolved.progress;
    if progress == PromptProgress::Gone {
        return (StatusCode::NOT_FOUND, "unknown session").into_response();
    }
    let status = state.hub.status(&session_id).map(status_code);
    let mut body = json!({"session_id": session_id, "prompt": prompt,
        "state": progress.code(), "status": status});
    match progress {
        PromptProgress::Finished { stop_reason, .. } => {
            body["stop_reason"] = json!(stop_reason);
            if let Some(turn) = resolved.summary {
                body["reply_tail"] = json!(tail(&turn.final_text));
            }
        }
        PromptProgress::Stopped(status) => body["stopped"] = json!(status_code(status)),
        _ => {}
    }
    Json(body).into_response()
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::core::{Envelope, Event, RestoredSession};
    use crate::server::capability_exposure::test_support::{Fixture, OWNER_ID};
    use crate::store::LoadedSession;

    pub(in crate::server) struct UnusedAgentApi;

    impl crate::server::agent_api_bridge::AgentApiBridge for UnusedAgentApi {
        fn status(
            &self,
            _: &Arc<AppState>,
            _: &crate::core::SessionMeta,
            _: &crate::managed_calls::protocol::Grant,
        ) -> Value {
            panic!("Agent API is not part of this fixture")
        }

        fn invoke<'a>(
            &'a self,
            _: &'a Arc<AppState>,
            _: &'a crate::core::SessionMeta,
            _: &'a crate::managed_calls::service::Ledger,
            _: &'a str,
            _: Value,
            _: Option<&'a str>,
            _: crate::server::agent_api_bridge::Invocation,
        ) -> std::pin::Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
            panic!("Agent API is not part of this fixture")
        }

        fn read<'a>(
            &'a self,
            _: &'a Arc<AppState>,
            _: &'a crate::machine_control::ConnectionToken,
            _: &'a crate::managed_calls::protocol::Grant,
            _: &'a crate::core::SessionMeta,
            _: &'a crate::managed_calls::service::Ledger,
            _: crate::server::agent_api_bridge::AgentApiProgram,
        ) -> std::pin::Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
            panic!("Agent API is not part of this fixture")
        }

        fn recover_decisions<'a>(
            &'a self,
            _: &'a Arc<AppState>,
        ) -> std::pin::Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
            panic!("Agent API is not part of this fixture")
        }
    }

    pub(in crate::server) async fn fixture() -> Fixture {
        Fixture::new(Arc::new(UnusedAgentApi)).await
    }

    pub(in crate::server) async fn pinned_fixture() -> Fixture {
        Fixture::with_pins(
            Arc::new(UnusedAgentApi),
            Hub::new(),
            "capability-test",
            None,
            None,
            &["claude-code=hawk".into(), "antigravity=hawk".into()],
        )
        .await
    }

    pub(in crate::server) async fn document_fixture() -> Fixture {
        Fixture::with_hub(Arc::new(UnusedAgentApi), Hub::new(), "service-test").await
    }

    pub(in crate::server) async fn document_fixture_with_hub(hub: Hub) -> Fixture {
        Fixture::with_hub(Arc::new(UnusedAgentApi), hub, "service-test").await
    }

    pub(in crate::server) async fn document_fixture_with_hub_url(
        hub: Hub,
        url: Option<&str>,
    ) -> Fixture {
        Fixture::with_hub_url(Arc::new(UnusedAgentApi), hub, "service-test", url, None).await
    }

    pub(in crate::server) fn restore_loaded(hub: &Hub, loaded: LoadedSession) {
        hub.restore_reconciling_runtime(vec![RestoredSession {
            meta: loaded.meta,
            log: loaded.events,
            event_count: loaded.event_count,
            reached_start: loaded.reached_start,
            next_seq: loaded.next_seq,
            queue: loaded.queue,
            drafts: loaded.drafts,
            config_options: loaded.config_options,
            config_preferences: loaded.config_preferences,
            mobile_review_state: loaded.mobile_review_state,
            folder_id: loaded.folder_id,
            last_event_at_ms: loaded.last_event_at_ms,
        }]);
    }

    pub(in crate::server) fn worker(id: &str, status: &str) -> crate::runtime_wire::WorkerSnapshot {
        serde_json::from_value(json!({
            "session_id": id, "worker_epoch": "test-epoch", "generation": "test-generation",
            "state": status, "agent_session_id": "native-session"
        }))
        .unwrap()
    }

    pub(in crate::server) fn open_watch(state: &Arc<AppState>, target: &str) -> impl Drop {
        let watch = Watch::new(
            "planner".into(),
            Some(OWNER_ID.into()),
            target.into(),
            "brief".into(),
            false,
        );
        registry::Registration::new(state.clone(), reserve().unwrap().unwrap(), &watch)
    }

    /// Give the fixture the real pending queue and Store acknowledgement path
    /// (a Hub with a store sink plus its writer), as a running Controller has.
    pub(in crate::server) fn attach_store_hub(
        fixture: &mut Fixture,
    ) -> (
        tokio::sync::watch::Sender<bool>,
        tokio::task::JoinHandle<()>,
    ) {
        use crate::core::{PersistenceHealth, StoreSink};
        let state = Arc::get_mut(&mut fixture.state).unwrap();
        let health = Arc::new(PersistenceHealth::default());
        let (sink, writes) = StoreSink::channel(1024, health.clone());
        let hub = Hub::with_store(Some(sink));
        for meta in state.hub.session_list() {
            assert!(hub.project_persisted_session(meta));
        }
        let (stop, shutdown) = tokio::sync::watch::channel(false);
        state.hub = hub.clone();
        state.shutdown = shutdown.clone();
        let writer = tokio::spawn(crate::server::background_jobs::run_store_writer_with_acks(
            state.store.as_ref().unwrap().clone(),
            writes,
            health,
            shutdown,
            Some(hub.store_ack_sink()),
        ));
        (stop, writer)
    }

    /// Record the authoritative Cowboy dispatch a real notice delivery leaves,
    /// which the S3 echo rule requires before an echo proves a handoff.
    pub(in crate::server) async fn trust_notice_dispatch(
        store: &Store,
        session: &str,
        cmid: &str,
        origin: crate::prompt_origin::DeliveryOrigin,
    ) {
        store
            .record_prompt_dispatch(&crate::prompt_origin::PromptDispatchRecord {
                session_id: session.into(),
                cmid: cmid.into(),
                origin: origin.clone(),
                trigger: origin,
                dispatched_at_ms: 1,
                undelivered_retired: false,
                dispatch_seq: 0,
            })
            .await
            .unwrap();
    }

    pub(super) const LONG_TOOL_COUNT: usize =
        cowboy::model::HOT_TAIL + cowboy::model::HOT_TAIL_TRIM_BATCH + 64;

    async fn persisted_dispatch(
        store: &Store,
        target: &str,
    ) -> crate::prompt_origin::PromptDispatchRecord {
        use crate::prompt_origin::{DeliveryOrigin, PromptDispatchRecord};
        let origin = DeliveryOrigin::peer("planner");
        store
            .record_prompt_dispatch(&PromptDispatchRecord {
                session_id: target.into(),
                cmid: "brief".into(),
                origin: origin.clone(),
                trigger: origin,
                dispatched_at_ms: 100,
                undelivered_retired: false,
                dispatch_seq: 0,
            })
            .await
            .unwrap();
        store
            .prompt_dispatch(target, "brief")
            .await
            .unwrap()
            .unwrap()
    }

    pub(super) fn long_turn(target: &str, finished: bool) -> Vec<Envelope> {
        let update = |seq, cmid: Option<&str>, update| Envelope {
            session_id: target.to_owned(),
            seq,
            cmid: cmid.map(str::to_owned),
            event: Event::Update { update },
        };
        let mut rows = vec![update(
            0,
            Some("brief"),
            json!({"sessionUpdate":"user_message_chunk", "content":{"type":"text","text":"brief"}}),
        )];
        rows.extend((1..=LONG_TOOL_COUNT as u64).map(|seq| update(
            seq,
            None,
            json!({"sessionUpdate":"tool_call", "toolCallId":format!("tool-{seq}"), "status":"completed"}),
        )));
        if finished {
            rows.push(update(LONG_TOOL_COUNT as u64 + 1, None,
                json!({"sessionUpdate":"agent_message_chunk", "content":{"type":"text","text":"durable final reply"}})));
            rows.push(Envelope {
                session_id: target.into(),
                seq: LONG_TOOL_COUNT as u64 + 2,
                cmid: None,
                event: Event::TurnEnd {
                    stop_reason: "end_turn".into(),
                    usage: None,
                },
            });
        }
        rows
    }

    pub(super) async fn store_long_turn(fixture: &Fixture, target: &str, finished: bool) {
        fixture.add(target, "codex", false).await;
        let store = fixture.state.store.as_ref().unwrap();
        let dispatch = persisted_dispatch(store, target).await;
        let rows = long_turn(target, finished);
        store
            .upsert_event_batch(
                &rows,
                &[(target.to_owned(), rows.last().unwrap().seq + 1)].into(),
            )
            .await
            .unwrap();
        store
            .update_status(
                target,
                if finished {
                    Status::Running
                } else {
                    Status::Busy
                },
            )
            .await
            .unwrap();
        let loaded = store
            .load_all()
            .await
            .unwrap()
            .into_iter()
            .find(|row| row.meta.id == target)
            .unwrap();
        assert!(!loaded.reached_start);
        restore_loaded(&fixture.state.hub, loaded);
        fixture.state.hub.hydrate_prompt_dispatches(vec![dispatch]);
        if !finished {
            assert!(
                fixture
                    .state
                    .hub
                    .accept_runtime_snapshot(&worker(target, "busy"))
            );
        }
        assert_eq!(
            fixture.state.hub.prompt_progress(target, "brief"),
            PromptProgress::Unknown
        );
    }

    /// Durable single notices and reminders: committed atomically with their
    /// queue copy, unclaimed reminders retired and claimed ones kept by
    /// startup restore, and the notice delivered exactly once across restarts.
    #[tokio::test]
    async fn peer_notice_and_reminders_are_delivered_once_after_restart() {
        super::cutover_tests::delivered_once_after_restart().await;
    }

    /// Atomic waves (including a partially tagged S1 batch), legacy S1
    /// queue adoption behind the trusted-provenance gate, signal digests and
    /// delivery-cmid rebinding. The S3 -> S1 -> S3 roll-forward windows are
    /// exercised by the recovery sweep tests in
    /// `managed_calls/notice_delivery/tests.rs`
    /// (`peer_s3_s1_s3_roll_forward_covers_every_rollback_window`).
    #[tokio::test]
    async fn peer_wave_legacy_signal_digest_and_rollback_cutover() {
        super::cutover_tests::wave_legacy_digest_and_collisions().await;
    }

    #[tokio::test]
    async fn peer_watch_live_long_turn_waits_for_durable_reply_and_tools() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::connect("sqlite::memory:", directory.path().to_owned())
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let meta = crate::store::fixtures::session("peer");
        store.insert_session(&meta).await.unwrap();
        store
            .insert_session(&crate::store::fixtures::session("blocked"))
            .await
            .unwrap();
        // Keep an unrelated write lane durably unavailable until *after* the
        // watch resolves. A global barrier would refuse to acknowledge this
        // otherwise complete target turn.
        store
            .execute_sql_for_test(
                "CREATE TRIGGER peer_unrelated_write_fault BEFORE INSERT ON events
             WHEN NEW.session_id = 'blocked'
             BEGIN SELECT RAISE(ABORT, 'unrelated session unavailable'); END;",
            )
            .await
            .unwrap();
        let health = Arc::new(crate::core::PersistenceHealth::default());
        let (sink, writes) = crate::core::StoreSink::channel(LONG_TOOL_COUNT * 2, health.clone());
        assert!(sink.send(crate::core::StoreWrite::AppendEvent(Envelope {
            session_id: "blocked".into(),
            seq: 1,
            cmid: None,
            event: Event::TurnEnd {
                stop_reason: "end_turn".into(),
                usage: None
            },
        })));
        let hub = Hub::with_store(Some(sink));
        assert!(hub.project_persisted_session(meta));
        hub.hydrate_prompt_dispatches(vec![persisted_dispatch(&store, "peer").await]);
        hub.set_status("peer", Status::Busy, None);
        let rows = long_turn("peer", true);
        for (index, row) in rows.into_iter().enumerate() {
            hub.push_tagged("peer", row.event, row.cmid);
            if index == 0 {
                assert_eq!(
                    hub.prompt_progress("peer", "brief"),
                    PromptProgress::Running
                );
            }
        }
        // Even a later busy turn must not mask this turn's durable ending.
        hub.push_tagged(
            "peer",
            Event::Update {
                update: json!({
                    "sessionUpdate":"user_message_chunk", "content":{"type":"text","text":"later"}
                }),
            },
            Some("later".into()),
        );
        assert_eq!(hub.status("peer"), Some(Status::Busy));
        assert_eq!(
            hub.prompt_progress("peer", "brief"),
            PromptProgress::Unknown
        );
        // No writer was running yet, so even the echo is still uncommitted.
        // Its barrier must flush through TurnEnd, not read a stale snapshot.
        assert!(
            store
                .prompt_turn_evidence("peer", "brief")
                .await
                .unwrap()
                .is_none()
        );
        let (stop, shutdown) = tokio::sync::watch::channel(false);
        let writer = tokio::spawn(crate::server::background_jobs::run_store_writer_with_acks(
            store.clone(),
            writes,
            health,
            shutdown,
            Some(hub.store_ack_sink()),
        ));
        let resolved = resolve_prompt_progress_from(&hub, Some(&store), "peer", "brief")
            .await
            .unwrap();
        assert!(matches!(
            settle(resolved.progress, true, Some(Status::Busy)),
            Ok(Outcome::Finished { .. })
        ));
        assert_eq!(
            resolved.summary,
            Some(TurnSummary {
                final_text: "durable final reply".into(),
                tool_calls: LONG_TOOL_COUNT as u32,
                usage: None,
            })
        );
        // The failed peer was not discarded or acknowledged by this read.
        assert!(
            hub.session_store_barrier("blocked")
                .unwrap()
                .await
                .unwrap()
                .is_err()
        );
        store
            .execute_sql_for_test("DROP TRIGGER peer_unrelated_write_fault")
            .await
            .unwrap();
        assert_eq!(
            hub.session_store_barrier("blocked").unwrap().await.unwrap(),
            Ok(true)
        );
        stop.send(true).unwrap();
        writer.await.unwrap();
        assert!(
            store.load_all().await.unwrap().into_iter().any(
                |row| row.meta.id == "blocked" && row.events.iter().any(|event| event.seq == 1)
            )
        );
    }

    #[tokio::test]
    async fn peer_notice_prompt_progress_reads_a_finished_reply_after_restore() {
        let fixture = fixture().await;
        store_long_turn(&fixture, "executor", true).await;
        let response = progress(
            State(fixture.state.clone()),
            Path(("executor".into(), "brief".into())),
            Query(ProgressQuery { wait_ms: 0 }),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["state"], "finished");
        assert_eq!(body["stop_reason"], "end_turn");
        assert_eq!(body["reply_tail"], "durable final reply");
    }

    #[tokio::test]
    async fn peer_notice_prompt_progress_retries_a_turn_end_racing_the_durable_read() {
        use crate::core::StoreWrite;

        let directory = tempfile::tempdir().unwrap();
        let store = Store::connect("sqlite::memory:", directory.path().to_owned())
            .await
            .unwrap();
        store.migrate().await.unwrap();
        store
            .insert_session(&crate::store::fixtures::session("peer"))
            .await
            .unwrap();
        let rows = long_turn("peer", false);
        store
            .upsert_event_batch(
                &rows,
                &[("peer".to_owned(), rows.last().unwrap().seq + 1)].into(),
            )
            .await
            .unwrap();
        store.update_status("peer", Status::Busy).await.unwrap();
        let loaded = store.load_all().await.unwrap().pop().unwrap();
        assert!(!loaded.reached_start);
        let (sink, mut writes) = crate::core::StoreSink::channel(
            64,
            Arc::new(crate::core::PersistenceHealth::default()),
        );
        let hub = Hub::with_store(Some(sink));
        restore_loaded(&hub, loaded);
        assert!(hub.accept_runtime_snapshot(&worker("peer", "busy")));
        assert_eq!(
            hub.prompt_progress("peer", "brief"),
            PromptProgress::Unknown
        );

        let writer = tokio::spawn({
            let hub = hub.clone();
            let store = store.clone();
            async move {
                let mut pending = Vec::new();
                let mut barriers = 0;
                while let Some(write) = writes.recv().await {
                    match write {
                        StoreWrite::AppendEvent(event) => pending.push(event),
                        StoreWrite::Barrier {
                            session_id: Some(session_id),
                            ack_id: Some(id),
                        } => {
                            assert_eq!(session_id, "peer");
                            if !pending.is_empty() {
                                store
                                    .upsert_event_batch(&pending, &std::collections::HashMap::new())
                                    .await
                                    .unwrap();
                                pending.clear();
                            }
                            barriers += 1;
                            if barriers == 1 {
                                // These events arrived after the first barrier
                                // was queued. Its snapshot is still Open, but
                                // the Hub now shows the turn ended.
                                hub.push("peer", Event::Update { update: json!({
                                    "sessionUpdate":"agent_message_chunk", "content":{"type":"text","text":"raced reply"}
                                }) });
                                hub.push(
                                    "peer",
                                    Event::TurnEnd {
                                        stop_reason: "end_turn".into(),
                                        usage: None,
                                    },
                                );
                                hub.set_status("peer", Status::Running, None);
                            }
                            hub.store_ack_sink().complete(id, Ok(true));
                            if barriers == 2 {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                barriers
            }
        });
        let resolved = resolve_prompt_progress_from(&hub, Some(&store), "peer", "brief")
            .await
            .expect("a sequence race must not become a 503");
        assert!(matches!(resolved.progress, PromptProgress::Finished { .. }));
        assert_eq!(
            resolved.summary,
            Some(TurnSummary {
                final_text: "raced reply".into(),
                tool_calls: LONG_TOOL_COUNT as u32,
                usage: None,
            })
        );
        assert_eq!(
            writer.await.unwrap(),
            2,
            "the second read crossed a new barrier"
        );
    }

    #[tokio::test]
    async fn prompt_progress_uses_durable_dispatch_if_the_hot_history_has_no_echo() {
        let fixture = fixture().await;
        fixture.add("executor", "codex", false).await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        state.hub.set_status("executor", Status::Busy, None);
        persisted_dispatch(store, "executor").await;
        assert_eq!(
            state.hub.prompt_progress("executor", "brief"),
            PromptProgress::Unknown
        );
        assert_eq!(
            resolve_prompt_progress(state, "executor", "brief")
                .await
                .unwrap()
                .progress,
            PromptProgress::Running
        );
        store
            .update_pending_with_notice_ops("executor", &[], &[], &[], &[], &["brief".into()])
            .await
            .unwrap();
        assert_eq!(
            resolve_prompt_progress(state, "executor", "brief")
                .await
                .unwrap()
                .progress,
            PromptProgress::Unknown
        );

        // A retained echo is conclusive without consulting the Store.
        state.hub.push_tagged(
            "executor",
            Event::Update {
                update: json!({
                    "sessionUpdate":"user_message_chunk", "content":{"type":"text","text":"next"}
                }),
            },
            Some("next".into()),
        );
        store
            .execute_for_test("ALTER TABLE events RENAME TO unavailable_events")
            .await
            .unwrap();
        assert_eq!(
            resolve_prompt_progress(state, "executor", "next")
                .await
                .unwrap()
                .progress,
            PromptProgress::Running
        );
    }

    #[tokio::test]
    async fn peer_notice_turn_facts_are_only_for_delegated_finished_turns() {
        let fixture = fixture().await;
        let state = &fixture.state;
        fixture.add("planner", "codex", false).await;
        fixture.add("peer", "codex", false).await;
        let key = format!("{}peer", crate::core::settings_keys::DELEGATION_TASK_PREFIX);
        state.hub.set_status("peer", Status::Busy, None);
        state.hub.push_tagged(
            "peer",
            Event::Update {
                update: json!({
                    "sessionUpdate":"user_message_chunk", "content":{"text":"brief"}
                }),
            },
            Some("brief".into()),
        );
        for (cmid, count) in [("brief", 0), ("second", 2)] {
            let watch = Watch::new(
                "planner".into(),
                Some(OWNER_ID.into()),
                "peer".into(),
                cmid.into(),
                false,
            );
            if count != 0 {
                state.hub.push_tagged(
                    "peer",
                    Event::Update {
                        update: json!({
                            "sessionUpdate":"user_message_chunk", "content":{"text":"next"}
                        }),
                    },
                    Some(cmid.into()),
                );
                for id in ["first", "second"] {
                    state.hub.push(
                        "peer",
                        Event::Update {
                            update: json!({
                                "sessionUpdate":"tool_call", "toolCallId":id
                            }),
                        },
                    );
                }
            }
            state.hub.push(
                "peer",
                Event::TurnEnd {
                    stop_reason: "end_turn".into(),
                    usage: None,
                },
            );
            let resolved = resolve_prompt_progress(state, "peer", cmid).await.unwrap();
            let outcome = settle(resolved.progress, true, Some(Status::Running)).unwrap();
            for delegated in [false, true] {
                state.hub.set_setting(
                    key.clone(),
                    if delegated {
                        json!({"task_id":"t"})
                    } else {
                        Value::Null
                    },
                );
                let (terminal, receipt) =
                    completion(state, &watch, &outcome, resolved.summary.as_ref())
                        .await
                        .unwrap();
                let Terminal::Notice { text, .. } = terminal else {
                    panic!("missing notice")
                };
                let receipt = receipt.unwrap();
                assert_eq!(
                    text.contains(&format!("Turn facts: {count} tool calls.")),
                    delegated
                );
                assert_eq!(
                    receipt.get("turn_facts").cloned(),
                    delegated.then(|| json!({"tool_calls":count}))
                );
            }
        }
    }

    pub(super) fn hub() -> crate::core::Hub {
        let hub = crate::core::Hub::new();
        for (id, provider) in [("me", "codex"), ("peer", "codex"), ("agy", "antigravity")] {
            hub.create_local_session(
                id.to_owned(),
                provider.to_owned(),
                "/tmp".to_owned(),
                "t".to_owned(),
                crate::core::SessionOrigin::Web,
                false,
            );
        }
        hub
    }

    #[test]
    fn peer_watch_wait_requires_notify_and_an_integer() {
        let hub = hub();
        for name in ["queue.submit", "sessions.create"] {
            for mut input in [
                json!({"wait_ms_before_async":20}),
                json!({"notify":false,"wait_ms_before_async":20}),
                json!({"notify":true,"wait_ms_before_async":-1}),
                json!({"notify":true,"wait_ms_before_async":"20"}),
            ] {
                assert_eq!(
                    admit(&hub, name, &mut input, "me").err().unwrap()["error"],
                    "invalid_argument"
                );
            }
        }
    }

    #[test]
    fn notify_is_admitted_only_for_a_next_turn_prompt_to_another_session() {
        let hub = hub();
        let take = |name: &str, input: Value| {
            let mut input = input;
            admit(&hub, name, &mut input, "me")
                .map(|slot| (slot.is_some(), input))
                .map_err(|refusal| refusal["error"].as_str().unwrap().to_owned())
        };
        let (watched, input) = take(
            "queue.submit",
            json!({"session_id":"peer","text":"x","notify":true}),
        )
        .unwrap();
        assert!(watched);
        assert!(
            input.get("notify").is_none(),
            "the command never sees notify"
        );
        let plain = json!({"session_id":"peer","text":"x","notify":false});
        assert!(!take("queue.submit", plain).unwrap().0);
        assert!(
            !take("queue.submit", json!({"session_id":"peer","text":"x"}))
                .unwrap()
                .0
        );
        let refused = |name: &str, input: Value| take(name, input).err().unwrap();
        assert_eq!(
            refused(
                "queue.submit",
                json!({"session_id":"me","text":"x","notify":true})
            ),
            "notify_requires_another_session"
        );
        for input in [
            json!({"session_id":"peer","text":"x","notify":true,"force":true}),
            json!({"session_id":"peer","text":"x","notify":true,"delivery":"interrupt"}),
            json!({"session_id":"peer","text":"x","notify":true,"delivery":"current_turn"}),
        ] {
            assert_eq!(refused("queue.submit", input), "notify_requires_next_turn");
        }
        assert_eq!(
            refused(
                "queue.submit",
                json!({"session_id":"peer","text":" ","notify":true})
            ),
            "notify_unavailable"
        );
        assert_eq!(
            refused(
                "queue.submit",
                json!({"session_id":"peer","text":"x","notify":"yes"})
            ),
            "invalid_argument"
        );
        assert!(
            !take("drafts.add", json!({"session_id":"peer","notify":true}))
                .unwrap()
                .0
        );
    }

    #[test]
    fn a_created_session_is_watched_only_with_a_first_prompt() {
        let hub = hub();
        let mut input = json!({"body":{"provider":"codex","initial_prompt":"plan"},"notify":true});
        assert!(
            admit(&hub, "sessions.create", &mut input, "me")
                .unwrap()
                .is_some()
        );
        assert!(
            input.get("notify").is_none(),
            "the handler never sees notify"
        );
        for body in [json!({"provider":"codex"}), json!({"initial_prompt":"  "})] {
            let mut input = json!({"body": body, "notify": true});
            let refusal = admit(&hub, "sessions.create", &mut input, "me")
                .err()
                .unwrap();
            assert_eq!(refusal["error"], "notify_requires_initial_prompt");
        }
        let mut plain = json!({"body":{"initial_prompt":"plan"}});
        assert!(
            admit(&hub, "sessions.create", &mut plain, "me")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn the_first_prompt_id_follows_the_creation_path() {
        let hub = hub();
        assert_eq!(initial_prompt_cmid(&hub, "peer"), "initial:peer");
        hub.set_status("peer", Status::Busy, None);
        hub.submit(
            "peer",
            "brief".into(),
            vec![],
            Some("execution-initial:peer".into()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        assert_eq!(initial_prompt_cmid(&hub, "peer"), "execution-initial:peer");
    }

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|id| (*id).to_owned()).collect()
    }

    #[tokio::test(start_paused = true)]
    async fn peer_watch_does_not_poll_at_or_after_its_deadline() {
        assert!(poll_before(DeadlineClock::now() + POLL * 2).await);
        assert!(!poll_before(DeadlineClock::now() + POLL / 2).await);
    }

    #[test]
    fn peer_watch_resume_preserves_spent_reminders_but_drops_stale_queue_tracking() {
        let saved = vec![
            SavedReminder::new("peer:brief:r1", Reminder::Idle, vec![]),
            SavedReminder::new("peer:brief:r2", Reminder::Approval, ids(&["p1"])),
        ];
        let reminders = Reminders::from_saved(&saved);
        assert_eq!(reminders.sent, 2);
        assert!(reminders.idle_sent);
        assert!(reminders.reminded.contains("p1"));
        assert!(reminders.outstanding.is_empty());
    }

    #[test]
    fn each_request_is_reminded_once_from_when_it_appeared() {
        let start = Instant::now();
        let at = |secs: u64| start + Duration::from_secs(secs);
        let approval = |list: &[&str]| Observed {
            approvals: ids(list),
            ..Observed::default()
        };
        let mut r = Reminders::default();
        assert_eq!(
            r.next(&approval(&["p1"]), at(0)),
            None,
            "not yet two minutes"
        );
        assert_eq!(r.next(&approval(&["p1"]), at(119)), None);
        assert_eq!(
            r.next(&approval(&["p1"]), at(120)),
            Some((Reminder::Approval, ids(&["p1"])))
        );
        assert_eq!(
            r.next(&approval(&["p1"]), at(600)),
            None,
            "once per request"
        );
        // p1 is answered and p2 replaces it between polls: p2 gets its own
        // two minutes instead of inheriting p1's clock or its reminder.
        assert_eq!(r.next(&approval(&["p2"]), at(601)), None);
        assert_eq!(r.next(&approval(&["p2"]), at(700)), None);
        assert_eq!(
            r.next(&approval(&["p2"]), at(721)),
            Some((Reminder::Approval, ids(&["p2"])))
        );
        let question = Observed {
            questions: ids(&["q1"]),
            ..Observed::default()
        };
        assert_eq!(r.next(&question, at(800)), None);
        assert_eq!(
            r.next(&question, at(920)),
            Some((Reminder::Question, ids(&["q1"])))
        );
        assert_eq!(r.sent, 0);
        assert_eq!(r.next(&approval(&["p3"]), at(1000)), None);
        assert_eq!(
            r.next(&approval(&["p3"]), at(1200)),
            Some((Reminder::Approval, ids(&["p3"])))
        );
    }

    #[test]
    fn idle_counts_only_unheld_time_and_fires_once() {
        let start = Instant::now();
        let at = |secs: u64| start + Duration::from_secs(secs);
        let quiet = |secs: u64| Observed {
            idle: Some(Duration::from_secs(secs)),
            ..Observed::default()
        };
        let held = Observed::default();
        let mut r = Reminders::default();
        // Quiet for 40 minutes, but paused until minute 35: the unheld
        // stretch is what counts.
        assert_eq!(r.next(&held, at(0)), None);
        assert_eq!(r.next(&quiet(35 * 60), at(35 * 60)), None);
        assert_eq!(r.next(&quiet(40 * 60), at(40 * 60)), None);
        assert_eq!(
            r.next(&quiet(65 * 60), at(65 * 60)),
            Some((Reminder::Idle, Vec::new()))
        );
        assert_eq!(r.next(&quiet(90 * 60), at(90 * 60)), None, "once per watch");
    }

    #[tokio::test]
    async fn a_reminder_is_withdrawn_once_its_condition_clears() {
        let hub = hub();
        hub.set_status("me", Status::Busy, None);
        let mut r = Reminders::default();
        hub.submit_peer_notice("me", "peer:op:r1", "approve".into());
        r.track(
            Reminder::Approval,
            ids(&["p1"]),
            Some("session-notice:peer:op:r1".into()),
        );
        let still = Observed {
            approvals: ids(&["p1"]),
            ..Observed::default()
        };
        r.withdraw_resolved(&hub, None, "me", &still).await;
        assert_eq!(hub.queue_and_drafts("me", |_| true).unwrap().0.len(), 1);
        r.withdraw_resolved(&hub, None, "me", &Observed::default())
            .await;
        assert!(hub.queue_and_drafts("me", |_| true).unwrap().0.is_empty());
        assert!(r.outstanding.is_empty());
    }

    #[test]
    fn a_held_turn_is_not_idle() {
        let hub = hub();
        hub.set_status("peer", Status::Busy, None);
        let mut meta = hub.session_info("peer").unwrap().meta;
        let busy = Observed::of(&meta, vec![], vec![], IDLE_REMINDER_AFTER);
        assert_eq!(busy.idle, Some(IDLE_REMINDER_AFTER));
        meta.paused = true;
        assert_eq!(
            Observed::of(&meta, vec![], vec![], IDLE_REMINDER_AFTER).idle,
            None
        );
        meta.paused = false;
        let waiting = Observed::of(&meta, ids(&["p1"]), vec![], IDLE_REMINDER_AFTER);
        assert_eq!(waiting.idle, None, "waiting on the human is not a stall");
    }

    #[test]
    fn a_reminder_says_it_is_not_the_end_of_the_turn() {
        let text = reminder_text("sess-2", " (Land it)", "op-1", Reminder::Approval);
        assert!(
            text.starts_with(
                "[Matrix] Reminder: session sess-2 (Land it), running your message op-1"
            )
        );
        assert!(text.contains("Only the human can approve it"));
        assert!(text.contains("your completion notice still follows"));
    }

    #[test]
    fn the_next_step_fits_the_sender() {
        let wait = wait_command("sess-2", "op-1");
        assert!(wait.contains("cowboy api GET '/api/sessions/sess-2/prompts/op-1?wait_ms=50000'"));
        assert!(next_step(true, false, &wait).starts_with("End your turn"));
        assert!(next_step(false, false, &wait).contains(&wait));
        assert!(next_step(false, true, &wait).contains("after you end this turn"));
    }

    #[test]
    fn an_agent_dispatches_into_an_antigravity_session_like_any_other() {
        let hub = hub();
        for name in [
            "queue.submit",
            "queue.send",
            "drafts.activate",
            "sessions.retry",
        ] {
            let mut input = json!({"session_id":"agy","text":"x","id":"d"});
            assert!(admit(&hub, name, &mut input, "me").is_ok(), "{name}");
        }
    }

    #[tokio::test]
    async fn an_old_receipt_recovers_only_while_its_scoped_watch_exists() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::connect("sqlite::memory:", directory.path().to_owned())
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let mut record = Watch::new(
            "me".into(),
            Some("owner".into()),
            "sess-9".into(),
            "execution-initial:sess-9".into(),
            true,
        )
        .record;
        record.generation = "old".into();
        let receipt = json!({"status":"accepted","notify":true,"watch":"old",
            "target":record.target,"prompt":record.prompt,"result":{"session_id":"sess-9"}});
        for id in [&record.sender, &record.target] {
            store
                .insert_session(&crate::store::fixtures::session(id))
                .await
                .unwrap();
        }
        store.insert_peer_watch(&record).await.unwrap();
        let recovering = replayed(Some(&store), "me", Some(receipt.clone()), "op")
            .await
            .unwrap();
        assert_eq!(recovering["notify"], "recovering");
        assert_eq!(
            recovering["next"],
            format!(
                "Matrix restarted; restart tracking remains. Check with: {}",
                wait_command(&record.target, &record.prompt)
            )
        );
        let other = replayed(Some(&store), "other", Some(receipt.clone()), "op")
            .await
            .unwrap();
        assert_eq!(other["notify"], "lost");
        store.delete_peer_watch(&record).await.unwrap();
        let retired = replayed(Some(&store), "me", Some(receipt), "op")
            .await
            .unwrap();
        assert_eq!(retired["notify"], "lost");
        assert!(
            retired["next"]
                .as_str()
                .unwrap()
                .contains("prompts/execution-initial:sess-9")
        );
    }

    #[tokio::test]
    async fn a_current_or_pending_receipt_needs_no_watch_lookup() {
        let current = json!({"status":"accepted","notify":true,"watch":*GENERATION});
        assert_eq!(
            replayed(None, "me", Some(current.clone()), "d")
                .await
                .unwrap(),
            current
        );
        assert_eq!(
            replayed(None, "me", None, "d").await.unwrap()["status"],
            "pending"
        );
    }

    #[test]
    fn a_watch_follows_one_dispatch_attempt_and_its_own_turn() {
        use PromptProgress as P;
        let finished = || P::Finished {
            stop_reason: "end_turn".into(),
            echo_seq: 4,
        };
        assert_eq!(
            settle(P::Queued, true, Some(Status::Busy)),
            Err(false),
            "a requeue resets"
        );
        assert_eq!(settle(P::Running, false, Some(Status::Busy)), Err(true));
        assert_eq!(
            settle(finished(), true, Some(Status::Crashed)),
            Ok(Outcome::Finished {
                stop_reason: "end_turn".into(),
                echo_seq: 4
            })
        );
        assert_eq!(
            settle(P::Stopped(Status::Crashed), true, Some(Status::Crashed)),
            Ok(Outcome::Stopped(Status::Crashed))
        );
        assert_eq!(settle(P::Unknown, true, Some(Status::Busy)), Err(true));
        assert_eq!(
            settle(P::Unknown, true, Some(Status::Running)),
            Ok(Outcome::Ended)
        );
        assert_eq!(
            settle(P::Unknown, false, Some(Status::Running)),
            Ok(Outcome::Withdrawn)
        );
        assert_eq!(settle(P::Gone, true, None), Ok(Outcome::Gone));
    }

    #[test]
    fn the_notice_names_the_session_the_prompt_and_how_to_read_it() {
        let reply = tail(&"x".repeat(EXCERPT_CHARS + 10));
        let outcome = Outcome::Finished {
            stop_reason: "end_turn".into(),
            echo_seq: 3,
        };
        let text = notice_text("sess-2", " (Land it)", "op-1", &outcome, Some(&reply));
        assert!(text.starts_with(
            "[Matrix] Session sess-2 (Land it) finished the turn for your message op-1: end_turn."
        ));
        assert!(text.contains(&format!("…{}", "x".repeat(EXCERPT_CHARS))));
        assert!(text.ends_with("matrix.sessions.history(\"sess-2\",{limit:6,chars:2000})."));
        let crashed = notice_text(
            "sess-2",
            "",
            "op-1",
            &Outcome::Stopped(Status::Crashed),
            None,
        );
        assert!(crashed.contains("stopped before finishing your message op-1: crashed"));
    }
}
