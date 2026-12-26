//! Per-machine worker event sequence highwater tracking shared across
//! Machine WebSocket reconnects.
//!
//! When a Machine connection drops after the Controller has already projected
//! a worker event into `Hub` but before `Frame::Ack` reaches the Machine, the
//! replacement connection replays those unacknowledged `runtime_seq` values.
//! Keeping a bounded per-machine `(session_id, worker_epoch) -> highwater`
//! table on `RuntimeRouter` lets the replacement `RemoteRuntime` acknowledge
//! already-projected events without duplicating transcript rows or `turn_end`
//! projections.

use std::collections::HashMap;
use std::sync::atomic::Ordering;

use anyhow::Result;
use parking_lot::Mutex;
use tokio::io::AsyncWrite;

use super::pump_observation::WorkerStage;
use super::{
    Frame, RuntimeEvent, Shared, WorkerState, fail_config_startup, foreign_session,
    native_admission, notice_recovery, paused_output, pending_prompt_for, reject_foreign_frame,
    snapshot, sync_config_for_worker, turn_end, write_broker_frame,
};
use crate::runtime_trace::SpanRecord;
use crate::store::provider_accounts::portable::PortableCall;
use crate::transcript::position::SkipReason;
use crate::transcript::writer::Output;

const MAX_RETAINED_HIGHWATERS: usize = 4096;
/// Maximum consecutive cross-reconnect retryable-exhaustion cycles for a single
/// `(session_id, worker_epoch, runtime_seq)` before discarding the poisoned
/// event so one broken session can never trap an entire Machine in a reconnect
/// loop.
const MAX_CROSS_RECONNECT_RETRIES: u32 = 3;

#[derive(Default)]
struct HighwaterTable {
    entries: HashMap<(String, String), (u64, u64)>,
    retry_counts: HashMap<(String, String, u64), (u32, u64)>,
    tick: u64,
}

/// Bounded monotonic `(session_id, worker_epoch) -> runtime_seq` table shared
/// across consecutive `RemoteRuntime` connections for one Machine.
#[derive(Default)]
pub struct RuntimeHighwaters {
    inner: Mutex<HighwaterTable>,
}

impl RuntimeHighwaters {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, key: &(String, String)) -> Option<u64> {
        self.inner.lock().entries.get(key).map(|(seq, _)| *seq)
    }

    pub fn advance(&self, key: (String, String), runtime_seq: u64) {
        self.advance_with_cap(key, runtime_seq, MAX_RETAINED_HIGHWATERS);
    }

    fn advance_with_cap(&self, key: (String, String), runtime_seq: u64, cap: usize) {
        let mut table = self.inner.lock();
        table.retry_counts.retain(|(sid, epoch, seq), _| {
            !(sid == &key.0 && epoch == &key.1 && *seq <= runtime_seq)
        });
        table.tick = table.tick.saturating_add(1);
        let tick = table.tick;
        if let Some((seq, touched)) = table.entries.get_mut(&key) {
            *seq = (*seq).max(runtime_seq);
            *touched = tick;
            return;
        }
        if cap > 0
            && table.entries.len() >= cap
            && let Some(oldest_key) = table
                .entries
                .iter()
                .min_by_key(|(_, (_, touched))| *touched)
                .map(|(entry_key, _)| entry_key.clone())
        {
            table.entries.remove(&oldest_key);
        }
        table.entries.insert(key, (runtime_seq, tick));
    }

    fn record_retry_exhaustion(
        &self,
        session_id: &str,
        worker_epoch: &str,
        runtime_seq: u64,
    ) -> u32 {
        let mut table = self.inner.lock();
        table.tick = table.tick.saturating_add(1);
        let tick = table.tick;
        let key = (session_id.to_owned(), worker_epoch.to_owned(), runtime_seq);
        if let Some((count, touched)) = table.retry_counts.get_mut(&key) {
            *count = count.saturating_add(1);
            *touched = tick;
            return *count;
        }
        if table.retry_counts.len() >= MAX_RETAINED_HIGHWATERS
            && let Some(oldest_key) = table
                .retry_counts
                .iter()
                .min_by_key(|(_, (_, touched))| *touched)
                .map(|(entry_key, _)| entry_key.clone())
        {
            table.retry_counts.remove(&oldest_key);
        }
        table.retry_counts.insert(key, (1, tick));
        1
    }

    /// The last projected event of every worker of the session.
    fn of_session(&self, session_id: &str) -> Vec<(String, u64)> {
        let table = self.inner.lock();
        let entries = table.entries.iter().filter(|((id, _), _)| id == session_id);
        entries
            .map(|((_, epoch), (seq, _))| (epoch.clone(), *seq))
            .collect()
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.inner.lock().entries.is_empty()
    }
}

impl super::RemoteRuntime {
    /// The ledger has more events of moved sessions than were acknowledged.
    pub fn output_stored(&self) {
        let _ = self.shared.notify.send(());
    }

    /// The last event that was projected of each worker of the session, for a
    /// handover of its transcript. Hold the session's advance gate.
    ///
    /// # Errors
    /// With the reason why the session has to stay where it is for now.
    pub fn output_positions(&self, session_id: &str) -> Result<Vec<(String, u64)>, &'static str> {
        let shared = &self.shared;
        if shared.shutdown.load(Ordering::Acquire) {
            return Err("machine_not_connected");
        }
        let positions = shared.highwaters.lock().of_session(session_id);
        let worker = shared.workers.lock().get(session_id).cloned();
        let Some(worker) = worker else {
            return Ok(positions);
        };
        if worker.current_turn_id.is_some()
            || worker.pending_prompt_count > 0
            || !worker.pending_permissions.is_empty()
            || matches!(worker.state, WorkerState::Starting | WorkerState::Busy)
            || pending_prompt_for(shared, session_id)
        {
            return Err("busy");
        }
        if shared.hub.worker_pins(session_id) != Some(0) {
            return Err("background_work");
        }
        let epoch = &worker.worker_epoch;
        let key = (session_id.to_owned(), epoch.clone());
        if shared.unresolved_highwater_floors.lock().contains_key(&key) {
            return Err("output_unresolved");
        }
        // Its next event could be any, so a gap would not be seen.
        if !positions.iter().any(|(known, _)| known == epoch) {
            return Err("worker_position_unknown");
        }
        Ok(positions)
    }

    /// Whether the Machine still has to answer a command of any session.
    #[must_use]
    pub fn awaits_answer(&self) -> bool {
        !self.shared.pending.lock().is_empty()
    }

    /// The main Store has the events up to here, though this Controller did not
    /// project them. If the Machine repeats one, it is only acknowledged.
    pub fn adopt_positions(&self, session_id: &str, positions: Vec<(String, u64)>) {
        let highwaters = self.shared.highwaters.lock();
        for (epoch, seq) in positions {
            highwaters.advance((session_id.to_owned(), epoch), seq);
        }
    }

    /// Share a per-machine highwater table across consecutive connections for
    /// that Machine before installing the runtime in `RuntimeRouter`.
    pub fn attach_highwaters(&self, highwaters: std::sync::Arc<RuntimeHighwaters>) {
        *self.shared.highwaters.lock() = highwaters;
    }
}

pub(super) fn update_snapshot_from_event(
    shared: &Shared,
    session_id: &str,
    runtime_seq: u64,
    event: &RuntimeEvent,
) {
    let mut workers = shared.workers.lock();
    let Some(worker) = workers.get_mut(session_id) else {
        return;
    };
    worker.pending_prompt_count = super::retire_snapshot_prompt(
        worker.pending_prompt_count,
        worker.last_runtime_seq,
        runtime_seq,
        event,
    );
    worker.last_runtime_seq = worker.last_runtime_seq.max(runtime_seq);
    match event {
        RuntimeEvent::Ready { agent_session_id } => {
            worker.state = WorkerState::Running;
            if agent_session_id.is_some() {
                worker.agent_session_id.clone_from(agent_session_id);
            }
        }
        RuntimeEvent::Status { state, .. } => {
            worker.state = *state;
            if *state == WorkerState::Exited {
                worker.native_cycle_active = false;
            }
            if matches!(state, WorkerState::Exited | WorkerState::Crashed) {
                worker.native_cycle_id = None;
            }
        }
        RuntimeEvent::TurnStarted { turn_id, .. } => {
            worker.state = WorkerState::Busy;
            worker.current_turn_id = Some(turn_id.clone());
            worker.native_cycle_id = None;
        }
        RuntimeEvent::TurnEnded { turn_id, .. } => {
            if worker.current_turn_id.as_deref() == Some(turn_id) {
                worker.current_turn_id = None;
            }
        }
        RuntimeEvent::AgentSessionId {
            agent_session_id, ..
        } => {
            worker.agent_session_id = Some(agent_session_id.clone());
        }
        RuntimeEvent::PermissionRequest { request_id, .. } => {
            if !worker.pending_permissions.contains(request_id) {
                worker.pending_permissions.push(request_id.clone());
            }
        }
        RuntimeEvent::PermissionResolved { request_id, .. } => {
            worker.pending_permissions.retain(|id| id != request_id);
        }
        RuntimeEvent::ConfigOptions { options } => {
            worker.config_options = Some(options.clone());
        }
        RuntimeEvent::ContextUsage { used, size, .. } => {
            worker.context_used = Some(*used);
            worker.context_size = Some(*size);
        }
        RuntimeEvent::Update { update, .. }
            if crate::runtime_wire::current_turn_support(update).is_some() =>
        {
            worker.supports_current_turn =
                crate::runtime_wire::current_turn_support(update).unwrap_or(false);
            worker.delivery_controls.next_checkpoint = update
                .get("nextCheckpoint")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            // Project these observations with the cached worker version and
            // drain intent, not from the standalone event in apply_event.
            shared.apply_wrap_up_capability_update(session_id, update, worker);
        }
        RuntimeEvent::Update { update, .. }
            if crate::runtime_wire::background_tasks_count(update).is_some() =>
        {
            worker.apply_background_tasks_update(update);
        }
        RuntimeEvent::Update { update, .. }
            if crate::runtime_wire::native_cycle(update).is_some() =>
        {
            let cycle = crate::runtime_wire::native_cycle(update).flatten();
            worker.native_cycle_active = cycle.is_some();
            worker.native_cycle_id = cycle;
        }
        RuntimeEvent::Update { .. }
        | RuntimeEvent::ScheduleWakeup { .. }
        | RuntimeEvent::UndeliveredPrompt { .. }
        | RuntimeEvent::CommandRejected { .. }
        | RuntimeEvent::Error { .. } => {}
    }
    let exited_worker = matches!(
        event,
        RuntimeEvent::Status {
            state: WorkerState::Exited,
            ..
        }
    )
    .then(|| worker.clone());
    drop(workers);
    if let Some(exited_worker) = exited_worker {
        snapshot::observe_departing_cleanup_snapshot(shared, &exited_worker);
    }
}

// Pure event work must precede account admission, including the first
// SQLite attempt (which may retry under BEGIN IMMEDIATE). Nothing here
// authorizes projection or captures a mutable worker/session decision.
struct PreparedProjection {
    outcome: RuntimeEvent,
    suppressed: Option<notice_recovery::PendingUndelivered>,
    cache_attempt: Option<Box<crate::store::cache_events::Attempt>>,
}

impl PreparedProjection {
    fn new(key: &(String, String), seq: u64, event: &RuntimeEvent) -> Self {
        let cache_attempt = match event {
            RuntimeEvent::Update { update, .. } if super::cache_events::is_observation(update) => {
                use serde::Deserialize;
                crate::store::cache_events::Attempt::deserialize(&update["evidence"])
                    .ok()
                    .filter(|attempt| attempt.epoch == key.1)
                    .map(Box::new)
            }
            _ => None,
        };
        let prepared = Self {
            outcome: event.clone(),
            suppressed: notice_recovery::suppressed_undelivered(key, seq, event, true)
                .map(notice_recovery::PendingUndelivered::Notice),
            cache_attempt,
        };
        #[cfg(test)]
        let _ = PROJECTION_PREPARED.try_with(|ready| ready.notify_one());
        prepared
    }
}

#[cfg(test)]
tokio::task_local! {
    pub(super) static PROJECTION_PREPARED: std::sync::Arc<tokio::sync::Notify>;
}

fn commit_cache_observation(
    shared: &Shared,
    key: &(String, String),
    event: &RuntimeEvent,
    attempt: Option<Box<crate::store::cache_events::Attempt>>,
) {
    use crate::store::cache_events::{Binding, Capture, enqueue};
    if matches!(event, RuntimeEvent::Update { update, .. } if super::cache_events::is_observation(update))
    {
        // The attempt is immutable, but its target can change during admission.
        if let Some(attempt) = attempt
            && let Some(info) = shared.hub.session_info(&key.0)
            && info.meta.provider == "claude-code"
            && attempt.generation == info.meta.provider_generation_digest
            && attempt.account == info.meta.provider_account_id.as_str()
            && let Some(binding) = Binding::from_meta(info.meta)
        {
            enqueue(Capture::Request { binding, attempt });
        }
    } else {
        super::cache_events::observe(&shared.hub, &key.0, &key.1, event);
    }
}

// Release the worker mutex before consulting pending prompts or the Hub.
// Only configuration synchronization needs the complete updated snapshot.
fn reconcile_event_snapshot(shared: &Shared, session_id: &str, config: bool) -> Option<u64> {
    let (idle, snapshot) = {
        let workers = shared.workers.lock();
        let worker = workers.get(session_id)?;
        let idle = worker.current_turn_id.is_none()
            && worker.pending_prompt_count == 0
            && matches!(worker.state, WorkerState::Running | WorkerState::Draining);
        (idle, config.then(|| worker.clone()))
    };
    let guard = if idle && !pending_prompt_for(shared, session_id) {
        shared.hub.in_flight_prompt_epoch(session_id)
    } else {
        None
    };
    if let Some(worker) = snapshot {
        sync_config_for_worker(shared, &worker);
    }
    guard
}

fn project_admitted_worker_event(
    shared: &Shared,
    key: &(String, String),
    runtime_seq: u64,
    event: &RuntimeEvent,
    prepared: PreparedProjection,
    agent_no: Option<u32>,
    record_diagnostics: &mut bool,
) -> Option<notice_recovery::PendingUndelivered> {
    let (session_id, worker_epoch) = (&key.0, &key.1);
    let _projection = shared.hub.runtime_projection_guard();
    let _prepared_images = crate::core::Hub::enter_prepared_worker_images();
    if !shared.hub.matches_runtime_agent(session_id, agent_no) {
        return None;
    }
    let mut undelivered_ack = prepared.suppressed;
    // Account signals and uncertain effects of an admitted epoch are observed
    // even while its transcript is not projected (a reset). A turn ending
    // retires its own pending prompt by turn id, also when Clear fences the
    // epoch that ran it.
    turn_end::signal(shared, session_id, event);
    turn_end::ended(shared, session_id, event);
    snapshot::record_uncertain_effect(shared, session_id, worker_epoch, event);
    let resetting = shared.resetting.lock().contains(session_id);
    let stale_idle = matches!(
        event,
        RuntimeEvent::Status {
            state: WorkerState::Running | WorkerState::Draining,
            ..
        }
    ) && shared
        .workers
        .lock()
        .get(session_id)
        .is_some_and(|worker| worker.current_turn_id.is_some());
    if stale_idle {
        tracing::warn!(
            session = %session_id,
            runtime_seq,
            "ignoring stale idle status while a newer turn is active"
        );
    } else if !resetting && snapshot::admits_event(shared, session_id, worker_epoch, event) {
        *record_diagnostics = true;
        commit_cache_observation(shared, key, event, prepared.cache_attempt);
        let auto_permission = snapshot::codex_full_access_permission(shared, session_id, event);
        let is_config_options = matches!(event, RuntimeEvent::ConfigOptions { .. });
        notice_recovery::resolve_steering_update(shared, session_id, event);
        update_snapshot_from_event(shared, session_id, runtime_seq, event);
        if let RuntimeEvent::Status {
            state: WorkerState::Crashed | WorkerState::Exited,
            detail,
        } = event
        {
            super::prompt_tracking::worker_left(shared, session_id);
            fail_config_startup(
                shared,
                session_id,
                detail
                    .as_deref()
                    .unwrap_or("worker exited before configuration completed"),
            );
        }
        let idle_guard = reconcile_event_snapshot(shared, session_id, is_config_options);
        undelivered_ack = notice_recovery::project_worker_outcome(
            shared,
            key,
            session_id,
            runtime_seq,
            prepared.outcome,
            idle_guard,
            auto_permission,
        );
    }
    undelivered_ack
}

const RETRYABLE_EVENT_BACKOFF_MS: [u64; 3] = [25, 75, 150];

/// What is still to do with the event of a moved session.
#[derive(Clone, Copy, PartialEq)]
enum Unfinished {
    /// Nothing, also for every other session.
    No,
    /// Its position, once everything it needs is saved.
    Position,
    /// Its position only: the event is refused for good.
    Refused(SkipReason),
}

fn output_of(key: &(String, String), runtime_seq: u64, skipped: Option<SkipReason>) -> Output {
    Output {
        worker_epoch: key.1.clone(),
        runtime_seq,
        skipped,
    }
}

fn finish_output(shared: &Shared, key: &(String, String), runtime_seq: u64, left: Unfinished) {
    let skipped = match left {
        Unfinished::No => return,
        Unfinished::Position => None,
        Unfinished::Refused(reason) => Some(reason),
    };
    let output = output_of(key, runtime_seq, skipped);
    shared.hub.finish_output(&key.0, output);
}

/// Acknowledge what the ledger has of the workers that sent something on this
/// connection. It runs on the connection's own task, so never in the middle of
/// an event.
pub(super) async fn send_stored_acks<W: AsyncWrite + Unpin + Send>(
    shared: &Shared,
    writer: &mut W,
) -> Result<()> {
    let due: Vec<_> = {
        let highwaters = std::sync::Arc::clone(&shared.highwaters.lock());
        let mut sent = shared.stored_acks.lock();
        let due = sent.iter_mut().filter_map(|(key, sent)| {
            let durable = if shared.hub.output_is_in_ledger(&key.0) {
                shared.hub.durable_output(&key.0, &key.1)
            } else {
                // Back in the main Store, where a projected event counts.
                highwaters.get(key).unwrap_or(0)
            };
            (durable > *sent).then(|| {
                *sent = durable;
                (key.clone(), durable)
            })
        });
        due.collect()
    };
    for ((session_id, worker_epoch), runtime_seq) in due {
        if shared.shutdown.load(Ordering::Acquire) {
            return Ok(());
        }
        let ack = Frame::Ack {
            session_id,
            worker_epoch,
            runtime_seq,
        };
        write_broker_frame(writer, &ack).await?;
    }
    Ok(())
}

enum EventAttempt {
    Settled(Unfinished),
    Disconnected,
    Retryable { transient_store: bool },
}

enum CapOutcome {
    NotCapped,
    Disconnected,
    Discarded,
}

async fn try_cap_unadmitted_event(
    shared: &Shared,
    highwaters: &RuntimeHighwaters,
    key: &(String, String),
    runtime_seq: u64,
    event: &RuntimeEvent,
) -> Result<CapOutcome> {
    let _stage = shared
        .pump_observation
        .enter_worker(WorkerStage::Projection);
    let reconnect_failures = highwaters.record_retry_exhaustion(&key.0, &key.1, runtime_seq);
    if reconnect_failures <= MAX_CROSS_RECONNECT_RETRIES {
        return Ok(CapOutcome::NotCapped);
    }
    tracing::error!(
        session = %key.0,
        worker_epoch = %key.1,
        runtime_seq,
        reconnect_failures,
        "discarding persistently unadmitted runtime event after cross-reconnect retry cap to prevent Machine reconnect loop"
    );
    notice_recovery::settle_event_undelivered(shared, key, runtime_seq, event, false, None).await?;
    if !advance_fenced_highwater(shared, highwaters, key.clone(), runtime_seq) {
        return Ok(CapOutcome::Disconnected);
    }
    clear_unresolved_floor_if_settled(shared, key, runtime_seq);
    Ok(CapOutcome::Discarded)
}

pub(super) fn record_unresolved_floor(shared: &Shared, key: (String, String), runtime_seq: u64) {
    shared
        .unresolved_highwater_floors
        .lock()
        .entry(key)
        .and_modify(|floor| *floor = (*floor).min(runtime_seq))
        .or_insert(runtime_seq);
}

fn has_unresolved_floor_below(shared: &Shared, key: &(String, String), runtime_seq: u64) -> bool {
    shared
        .unresolved_highwater_floors
        .lock()
        .get(key)
        .is_some_and(|floor| *floor < runtime_seq)
}

fn has_unresolved_floor_at_or_below(
    shared: &Shared,
    key: &(String, String),
    runtime_seq: u64,
) -> bool {
    shared
        .unresolved_highwater_floors
        .lock()
        .get(key)
        .is_some_and(|floor| *floor <= runtime_seq)
}

fn clear_unresolved_floor_if_settled(shared: &Shared, key: &(String, String), runtime_seq: u64) {
    let mut floors = shared.unresolved_highwater_floors.lock();
    if floors.get(key).is_some_and(|floor| *floor <= runtime_seq) {
        floors.remove(key);
    }
}

fn advance_fenced_highwater(
    shared: &Shared,
    highwaters: &RuntimeHighwaters,
    key: (String, String),
    runtime_seq: u64,
) -> bool {
    let fenced = shared.projection_fence.lock();
    if *fenced || shared.shutdown.load(Ordering::Acquire) {
        return false;
    }
    highwaters.advance(key, runtime_seq);
    true
}

async fn record_before_projection(
    shared: &Shared,
    highwaters: &RuntimeHighwaters,
    key: &(String, String),
    runtime_seq: u64,
    event: &RuntimeEvent,
) -> Result<bool> {
    let observes_task = super::worker_tasks::records_observation(event);
    let records_delivery = super::subagent_delivery::records_delivery(shared, &key.0, event);
    // A task report has no transcript or delivery effect. Project its
    // idempotent worker metadata under one admission, then persist the
    // report before advancing the highwater. Replaying a failed write is
    // safe because the task store fences on epoch and sequence.
    let task_report = matches!(event,RuntimeEvent::Update{update,..}
        if update["sessionUpdate"]==crate::runtime_wire::worker_task::WORKER_TASK_REPORT_UPDATE);
    // Only events with a separate durable write and a visible projection
    // need an earlier check.
    // That write awaits outside the account lock and can race revocation,
    // so its admission cannot authorize the subsequent live projection.
    if !task_report && (observes_task || records_delivery) && shared.native_store.lock().is_some() {
        let _stage = shared
            .pump_observation
            .enter_worker(WorkerStage::TaskDelivery);
        if native_admission::event(
            shared,
            &key.0,
            &key.1,
            PortableCall::EventObservation,
            || {},
        )
        .await
            == native_admission::EventAdmission::Admitted
            && highwaters.get(key).is_none_or(|seen| runtime_seq > seen)
        {
            if observes_task {
                super::worker_tasks::record_event(shared, &key.0, &key.1, runtime_seq, event)
                    .await?;
            }
            if records_delivery {
                super::subagent_delivery::record_event(shared, &key.0, &key.1, event).await?;
            }
        }
    }
    Ok(task_report)
}

/// Whether an event may be settled after the save of its returned prompt. A
/// moved session is paused instead of failing the connection, and the Machine
/// sends the event again. So is that of an actor, which may be the only one that
/// fails. Its output should be in the ledger; if not, only its own events stay
/// with the Machine, until the next connection.
fn returned_prompt_saved(
    shared: &Shared,
    key: &(String, String),
    runtime_seq: u64,
    settled: Result<()>,
) -> Result<bool> {
    let Err(error) = settled else {
        return Ok(true);
    };
    if !shared.hub.output_is_in_ledger(&key.0) {
        if !shared.hub.is_actor_session(&key.0) {
            return Err(error);
        }
        tracing::warn!(session = %key.0, error = %format!("{error:#}"), "a returned prompt is not saved");
        record_unresolved_floor(shared, key.clone(), runtime_seq);
        return Ok(false);
    }
    // The ledger may be the reason, and a new connection would stop every
    // other session of this Machine for it.
    tracing::warn!(session = %key.0, error = %format!("{error:#}"), "a returned prompt is not saved");
    shared.hub.pause_output(&key.0, &key.1, runtime_seq);
    Ok(false)
}

async fn try_handle_new_worker_event(
    shared: &Shared,
    highwaters: &RuntimeHighwaters,
    key: &(String, String),
    runtime_seq: u64,
    event: &mut RuntimeEvent,
    diagnostics: &[SpanRecord],
    agent_no: Option<u32>,
) -> Result<EventAttempt> {
    super::account_gate::record_event(shared, &key.0, &key.1, event).await?;
    let task_report = record_before_projection(shared, highwaters, key, runtime_seq, event).await?;
    if let Some(early) = prepare_admitted_worker_images(shared, key, event).await? {
        return Ok(early);
    }
    let _stage = shared
        .pump_observation
        .enter_worker(WorkerStage::Projection);
    let mut undelivered_ack = None;
    let mut already_seen = false;
    let mut advanced_in_fence = false;
    snapshot::observe_crashed_event(shared, key, runtime_seq, event);
    let prepared = PreparedProjection::new(key, runtime_seq, event);
    let advance_key = key.clone();
    let mut record_diagnostics = false;
    let mut left = Unfinished::Refused(SkipReason::Refused);
    let admission = native_admission::event(
        shared,
        &key.0,
        &key.1,
        PortableCall::EventProjection,
        || {
            // Re-check inside `projection_fence` in case a superseded runtime
            // advanced the shared per-machine highwater right before `disconnect()`
            // released this replacement runtime.
            if highwaters.get(key).is_some_and(|seen| runtime_seq <= seen) {
                already_seen = true;
                left = Unfinished::No;
                return;
            }
            let step = shared.hub.begin_output(&key.0);
            undelivered_ack = project_admitted_worker_event(
                shared,
                key,
                runtime_seq,
                event,
                prepared,
                agent_no,
                &mut record_diagnostics,
            );
            left = Unfinished::No;
            if let Some(step) = step {
                // What it still has to save may only follow its rows, and the
                // event must come again when that does not happen.
                let saves = task_report
                    || undelivered_ack.is_some()
                    || super::native_donor::reports_expired_auth(event);
                step.end((!saves).then(|| output_of(key, runtime_seq, None)));
                if saves {
                    left = Unfinished::Position;
                }
            }
            if !task_report && undelivered_ack.is_none() {
                // Record atomically while still holding `projection_fence` so
                // `disconnect()` cannot unblock a replacement runtime before the
                // shared highwater reflects this projection.
                highwaters.advance(advance_key, runtime_seq);
                advanced_in_fence = true;
            }
        },
    )
    .await;
    // Export only spans selected by the live projection. Encoding and
    // telemetry queueing need neither the account writer nor the Hub guard.
    if record_diagnostics
        && !diagnostics.is_empty()
        && let Some((machine, telemetry)) = shared.telemetry.lock().clone()
    {
        telemetry.record_runtime_spans(&machine, &key.0, diagnostics);
    }
    match admission {
        native_admission::EventAdmission::Disconnected => Ok(EventAttempt::Disconnected),
        native_admission::EventAdmission::Retryable { transient_store } => {
            Ok(EventAttempt::Retryable { transient_store })
        }
        native_admission::EventAdmission::Admitted
        | native_admission::EventAdmission::DefinitiveDiscard => {
            let admitted = admission == native_admission::EventAdmission::Admitted;
            if !already_seen {
                if admitted && task_report {
                    let _delivery = shared
                        .pump_observation
                        .enter_worker(WorkerStage::TaskDelivery);
                    super::worker_tasks::record_event(shared, &key.0, &key.1, runtime_seq, event)
                        .await?;
                }
                let settled = notice_recovery::settle_event_undelivered(
                    shared,
                    key,
                    runtime_seq,
                    event,
                    admitted,
                    undelivered_ack,
                )
                .await;
                if !returned_prompt_saved(shared, key, runtime_seq, settled)? {
                    return Ok(EventAttempt::Disconnected);
                }
                if !advanced_in_fence
                    && !advance_fenced_highwater(shared, highwaters, key.clone(), runtime_seq)
                {
                    return Ok(EventAttempt::Disconnected);
                }
            }
            Ok(EventAttempt::Settled(left))
        }
    }
}

fn admits_worker_agent(shared: &Shared, session: &str, agent_no: Option<u32>) -> bool {
    if foreign_session(shared, session) {
        // Never projected and never acknowledged: an honest worker
        // cannot reach this, and an ACK would claim consumption.
        reject_foreign_frame(shared, session, "worker event");
        return false;
    }
    shared.hub.matches_runtime_agent(session, agent_no)
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn handle_worker_event<W: AsyncWrite + Unpin + Send>(
    shared: &Shared,
    session_id: String,
    agent_no: Option<u32>,
    worker_epoch: String,
    runtime_seq: u64,
    event: RuntimeEvent,
    diagnostics: Vec<SpanRecord>,
    writer: &mut W,
) -> Result<()> {
    if let RuntimeEvent::TurnStarted {
        turn_id,
        command_id,
    } = &event
        && let Some(stop) =
            shared
                .handoff
                .take_stop(&session_id, &worker_epoch, turn_id, command_id)
    {
        super::write_broker_frame(writer, &stop).await?;
    }
    if !admits_worker_agent(shared, &session_id, agent_no) {
        return Ok(());
    }
    let gate = shared.hub.agent_advance_gate(&session_id);
    let _agent = {
        let _stage = shared
            .pump_observation
            .enter_worker(WorkerStage::AdvanceGate);
        gate.lock().await
    };
    if !admits_worker_agent(shared, &session_id, agent_no) {
        return Ok(());
    }
    handle_worker_event_in_gate(
        shared,
        session_id,
        agent_no,
        worker_epoch,
        runtime_seq,
        event,
        diagnostics,
        writer,
    )
    .await
}

async fn prepare_admitted_worker_images(
    shared: &Shared,
    key: &(String, String),
    event: &mut RuntimeEvent,
) -> Result<Option<EventAttempt>> {
    let RuntimeEvent::Update { update, .. } = event else {
        return Ok(None);
    };
    if !crate::artifacts::ArtifactStore::contains_image(update) {
        return Ok(None);
    }
    if shared.native_store.lock().is_some() {
        match native_admission::event(
            shared,
            &key.0,
            &key.1,
            PortableCall::EventObservation,
            || {},
        )
        .await
        {
            native_admission::EventAdmission::Admitted => {}
            native_admission::EventAdmission::Disconnected => {
                return Ok(Some(EventAttempt::Disconnected));
            }
            native_admission::EventAdmission::Retryable { transient_store } => {
                return Ok(Some(EventAttempt::Retryable { transient_store }));
            }
            native_admission::EventAdmission::DefinitiveDiscard => {
                return Ok(None);
            }
        }
    }
    shared.hub.prepare_worker_images(&key.0, update).await?;
    Ok(None)
}

async fn prepare_worker_event(shared: &Shared, session_id: &str) -> Result<()> {
    let _stage = shared.pump_observation.enter_worker(WorkerStage::Hydration);
    shared
        .hub
        .ensure_resident(session_id, "worker_event")
        .await?;
    Ok(())
}

/// Fail unless an event follows the last one seen. After a Cowboy restart the
/// worker has already discarded every acknowledged prefix, so the first replayed
/// sequence may be greater than one. Once this controller observes a sequence,
/// gaps are errors.
fn continues(key: &(String, String), previous: Option<u64>, runtime_seq: u64) -> Result<()> {
    if let Some(previous) = previous.filter(|seen| runtime_seq > seen.saturating_add(1)) {
        let (session_id, worker_epoch) = key;
        anyhow::bail!(
            "runtime event gap for {session_id}/{worker_epoch}: have {previous}, got {runtime_seq}"
        );
    }
    Ok(())
}

async fn finish_settled(
    shared: &Shared,
    key: &(String, String),
    runtime_seq: u64,
    event: &RuntimeEvent,
    left: Unfinished,
) {
    let _stage = shared
        .pump_observation
        .enter_worker(WorkerStage::Projection);
    super::native_donor::persist_native_auth_expired_before_ack(shared, &key.0, event).await;
    finish_output(shared, key, runtime_seq, left);
    clear_unresolved_floor_if_settled(shared, key, runtime_seq);
}

/// Acknowledge an event once the ledger has it, a repeated one again.
fn ack_when_stored(shared: &Shared, key: (String, String), runtime_seq: u64) {
    let before = runtime_seq.saturating_sub(1);
    shared
        .stored_acks
        .lock()
        .entry(key)
        .and_modify(|sent| *sent = (*sent).min(before))
        .or_insert(before);
}

/// At once, or for a session in the ledger when its rows are stored there.
async fn acknowledge<W: AsyncWrite + Unpin + Send>(
    shared: &Shared,
    writer: &mut W,
    key: (String, String),
    runtime_seq: u64,
    moved: bool,
) -> Result<()> {
    if moved {
        ack_when_stored(shared, key, runtime_seq);
        return send_stored_acks(shared, writer).await;
    }
    let (session_id, worker_epoch) = key;
    let ack = Frame::Ack {
        session_id,
        worker_epoch,
        runtime_seq,
    };
    write_broker_frame(writer, &ack).await
}

#[allow(clippy::too_many_arguments)]
async fn handle_worker_event_in_gate<W: AsyncWrite + Unpin + Send>(
    shared: &Shared,
    session_id: String,
    agent_no: Option<u32>,
    worker_epoch: String,
    runtime_seq: u64,
    mut event: RuntimeEvent,
    diagnostics: Vec<SpanRecord>,
    writer: &mut W,
) -> Result<()> {
    let highwaters = std::sync::Arc::clone(&shared.highwaters.lock());
    let key = (session_id.clone(), worker_epoch.clone());
    // Never project out of order or emit a cumulative ACK past an earlier
    // unresolved sequence on this connection, while allowing the unresolved
    // sequence itself to retry and clear its floor once admission recovers.
    if has_unresolved_floor_below(shared, &key, runtime_seq) {
        return Ok(());
    }
    let moved = shared.hub.output_is_in_ledger(&session_id);
    if moved && shared.hub.output_is_held(&session_id) {
        return Ok(());
    }
    // The ledger knows what was acknowledged, also after a restart.
    let previous = highwaters
        .get(&key)
        .or_else(|| moved.then(|| shared.hub.durable_output(&session_id, &worker_epoch)));
    let new = previous.is_none_or(|previous| runtime_seq > previous);
    let bytes = if moved {
        paused_output::event_bytes(&event)
    } else {
        0
    };
    if !moved {
        continues(&key, previous, runtime_seq)?;
    } else if new && !paused_output::takes(shared, &key, runtime_seq, previous, bytes).await {
        return Ok(());
    }
    // This one the worker reported after it was found without the turn.
    let before = runtime_seq.saturating_sub(1);
    shared
        .hub
        .repeated_up_to(&session_id, &worker_epoch, before);
    if new {
        prepare_worker_event(shared, &session_id).await?;
        for attempt in 0..=RETRYABLE_EVENT_BACKOFF_MS.len() {
            if shared.shutdown.load(Ordering::Acquire)
                || !shared.hub.matches_runtime_agent(&session_id, agent_no)
            {
                return Ok(());
            }
            match try_handle_new_worker_event(
                shared,
                &highwaters,
                &key,
                runtime_seq,
                &mut event,
                &diagnostics,
                agent_no,
            )
            .await?
            {
                EventAttempt::Disconnected => return Ok(()),
                EventAttempt::Settled(left) => {
                    finish_settled(shared, &key, runtime_seq, &event, left).await;
                    shared.hub.output_taken(&key.0, &key.1, runtime_seq, bytes);
                    break;
                }
                EventAttempt::Retryable { transient_store } => {
                    if let Some(&delay_ms) = RETRYABLE_EVENT_BACKOFF_MS.get(attempt) {
                        tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                        continue;
                    }
                    if !transient_store {
                        match try_cap_unadmitted_event(
                            shared,
                            &highwaters,
                            &key,
                            runtime_seq,
                            &event,
                        )
                        .await?
                        {
                            CapOutcome::NotCapped => {}
                            CapOutcome::Disconnected => return Ok(()),
                            CapOutcome::Discarded => {
                                let left = Unfinished::Refused(SkipReason::RetriesExhausted);
                                finish_output(shared, &key, runtime_seq, left);
                                shared.hub.output_taken(&key.0, &key.1, runtime_seq, bytes);
                                break;
                            }
                        }
                    }
                    // Transient DB outage or missing snapshot remained unresolved
                    // after bounded inline retries: record the floor so later
                    // frames cannot cumulatively ACK past it and fail the runtime
                    // stream so the Machine reconnects with fresh snapshots and
                    // replays. Transient store outages are never capped or ACKed.
                    record_unresolved_floor(shared, key, runtime_seq);
                    anyhow::bail!(
                        "retryable runtime event {session_id}/{worker_epoch}#{runtime_seq} remained unresolved; reconnecting for replay"
                    );
                }
            }
        }
        if shared.shutdown.load(Ordering::Acquire) {
            return Ok(());
        }
    }
    if shared.shutdown.load(Ordering::Acquire)
        || has_unresolved_floor_at_or_below(shared, &key, runtime_seq)
    {
        return Ok(());
    }
    shared.hub.repeated_up_to(&key.0, &key.1, runtime_seq);
    let _stage = shared.pump_observation.enter_worker(WorkerStage::Ack);
    acknowledge(shared, writer, key, runtime_seq, moved).await
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::core::{Event, Hub, Status};
    use crate::remote_runtime::{RemoteRuntime, handle_frame};

    #[test]
    fn prepared_cache_evidence_requires_the_event_epoch() {
        let key = ("fixture".into(), "current".into());
        for epoch in ["current", "replaced"] {
            let event = RuntimeEvent::Update {
                cmid: None,
                update: serde_json::json!({
                    "sessionUpdate": crate::store::cache_events::UPDATE,
                    "evidence": {
                        "id": "id", "native": "native", "account": "default",
                        "start_ms": 1, "end_ms": 2, "start_source": "fixture",
                        "usage_source": "fixture", "success": true, "role": "main",
                        "epoch": epoch, "generation": "generation", "route": "route",
                        "prefix": "prefix"
                    }
                }),
            };
            let prepared = PreparedProjection::new(&key, 1, &event);
            assert_eq!(prepared.outcome, event);
            assert_eq!(prepared.cache_attempt.is_some(), epoch == "current");
        }
    }

    #[tokio::test]
    async fn runtime_worker_stage_reports_actual_pending_advance_gate() {
        let hub = Hub::new();
        let id = "sess-stage-observer";
        hub.create_local_session(
            id.into(),
            "codex".into(),
            "/tmp".into(),
            id.into(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let worker = super::super::tests::snapshot(id);
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![worker.clone()]);
        let gate = hub.agent_advance_gate(id);
        let hold = gate.lock().await;
        let work = async {
            let _phase = runtime.shared.pump_observation.enter("worker_event");
            handle_frame(
                &runtime.shared,
                Frame::WorkerEvent {
                    agent_no: None,
                    session_id: id.into(),
                    worker_epoch: worker.worker_epoch,
                    runtime_seq: worker.last_runtime_seq + 1,
                    event: RuntimeEvent::Status {
                        state: WorkerState::Running,
                        detail: None,
                    },
                    diagnostics: vec![],
                },
                &mut Vec::new(),
            )
            .await
            .unwrap();
        };
        let mut work = std::pin::pin!(work);
        assert!(futures::poll!(&mut work).is_pending());
        let stalled = runtime.pump_progress();
        assert_eq!(stalled.phase, "worker_event");
        assert_eq!(stalled.worker_stage.unwrap().phase, "advance_gate");
        drop(hold);
        work.await;
        assert!(runtime.pump_progress().worker_stage.is_none());
    }

    #[test]
    fn runtime_highwaters_is_monotonic_and_lru_bounded() {
        let table = RuntimeHighwaters::new();
        let k1 = ("s1".to_owned(), "e1".to_owned());
        let k2 = ("s2".to_owned(), "e2".to_owned());
        let k3 = ("s3".to_owned(), "e3".to_owned());
        table.advance_with_cap(k1.clone(), 10, 2);
        table.advance_with_cap(k1.clone(), 4, 2);
        assert_eq!(table.get(&k1), Some(10));
        table.advance_with_cap(k2.clone(), 5, 2);
        // Touch k1 again so k2 becomes least-recently updated.
        table.advance_with_cap(k1.clone(), 11, 2);
        table.advance_with_cap(k3.clone(), 1, 2);
        assert_eq!(table.get(&k1), Some(11));
        assert_eq!(table.get(&k2), None);
        assert_eq!(table.get(&k3), Some(1));
    }

    #[tokio::test]
    async fn startup_snapshot_and_streamed_edges_do_not_split_a_first_prompt_echo() {
        use serde_json::json;
        let hub = Hub::new();
        let id = "sess-first-echo";
        let cmid = "context-first";
        hub.create_local_session(
            id.into(),
            "codex".into(),
            "/tmp".into(),
            id.into(),
            crate::model::SessionOrigin::Web,
            false,
        );
        hub.set_status(id, Status::Starting, None); // optimistic dormant revival
        let mut snap = super::super::tests::snapshot(id);
        snap.current_turn_id = None;
        snap.state = WorkerState::Starting;
        snap.last_runtime_seq = 0;
        let rt = RemoteRuntime::for_test(hub.clone(), vec![snap.clone()]);
        let origin = crate::prompt_origin::DeliveryOrigin::Owner;
        hub.record_prompt_dispatch(id, cmid.into(), origin.clone(), origin, 1);
        hub.set_pending_echo_blocks(id, cmid, 3);
        let events = [
            RuntimeEvent::Status {
                state: WorkerState::Starting,
                detail: None,
            },
            RuntimeEvent::Status {
                state: WorkerState::Running,
                detail: None,
            },
            RuntimeEvent::TurnStarted {
                turn_id: "first-turn".into(),
                command_id: "first-command".into(),
            },
            RuntimeEvent::Status {
                state: WorkerState::Busy,
                detail: None,
            },
            RuntimeEvent::Update {
                update: json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"<system-reminder>\nLinked Matrix sessions: []\n</system-reminder>"}}),
                cmid: Some(cmid.into()),
            },
            RuntimeEvent::Update {
                update: json!({"sessionUpdate":"user_message_chunk","content":{"type":"image","mimeType":"image/png","data":"AQID"}}),
                cmid: None,
            },
            RuntimeEvent::Update {
                update: json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"first question"}}),
                cmid: None,
            },
        ];
        let mut written = Vec::new();
        for (index, event) in events.into_iter().enumerate() {
            let seq = index as u64 + 1;
            let frame = Frame::WorkerEvent {
                agent_no: None,
                session_id: id.into(),
                worker_epoch: snap.worker_epoch.clone(),
                runtime_seq: seq,
                event,
                diagnostics: vec![],
            };
            handle_frame(&rt.shared, frame.clone(), &mut written)
                .await
                .unwrap();
            // The broker may also expose the same phase in a fresh snapshot,
            // including one between the first tagged block and its caption.
            if seq == 2 || seq == 5 {
                let current = rt.worker_snapshot(id).expect("admitted worker");
                handle_frame(
                    &rt.shared,
                    Frame::Snapshot {
                        worker: Box::new(current),
                    },
                    &mut written,
                )
                .await
                .unwrap();
            }
            // The highwater still settles/ACKs the repeated streamed frame.
            handle_frame(&rt.shared, frame, &mut written).await.unwrap();
        }
        assert!(!written.is_empty());
        let (log, _) = hub.snapshot(id).unwrap();
        assert_startup_echo(&log);
    }

    fn assert_startup_echo(log: &[crate::core::Envelope]) {
        let statuses: Vec<_> = log
            .iter()
            .filter_map(|entry| match entry.event {
                Event::Lifecycle { status, .. } => Some(status),
                _ => None,
            })
            .collect();
        assert_eq!(statuses, [Status::Starting, Status::Running, Status::Busy]);
        let prompt: Vec<_> = log
            .iter()
            .filter_map(|env| match &env.event {
                Event::Update { update } if update["sessionUpdate"] == "user_message_chunk" => {
                    Some(update)
                }
                _ => None,
            })
            .collect();
        assert_eq!(prompt.len(), 3);
        assert!(
            prompt
                .iter()
                .all(|update| update["promptOrigin"]["actor"] == "human"
                    && update["promptOrigin"]["source"] == "composer"
                    && update.get("autoResumed").is_none())
        );
        assert_eq!(prompt[1]["content"]["data"], "AQID");
        assert_eq!(prompt[2]["content"]["text"], "first question");
    }

    #[tokio::test]
    async fn retired_agent_turn_end_and_uncertain_effect_are_not_recorded() {
        let hub = super::super::tests::active_two_fixture();
        let mut worker = super::super::tests::snapshot("agent-fixture");
        worker.agent_no = Some(2);
        worker.launch.as_mut().unwrap().agent_no = Some(2);
        worker.current_turn_id = Some("current-turn".into());
        worker.state = WorkerState::Busy;
        let rt = RemoteRuntime::for_test(hub.clone(), vec![worker.clone()]);
        let events = [
            RuntimeEvent::TurnEnded {
                turn_id: "current-turn".into(),
                stop_reason: "end_turn".into(),
                usage: None,
            },
            RuntimeEvent::Update {
                update: crate::runtime_wire::uncertain_effect_update(
                    &crate::runtime_wire::UncertainEffect {
                        method: "fixture".into(),
                        sequence: 1,
                    },
                ),
                cmid: None,
            },
        ];
        let mut bytes = Vec::new();
        for (index, event) in events.into_iter().enumerate() {
            super::handle_worker_event(
                &rt.shared,
                "agent-fixture".into(),
                None,
                worker.worker_epoch.clone(),
                index as u64 + 1,
                event,
                vec![],
                &mut bytes,
            )
            .await
            .unwrap();
        }
        assert!(bytes.is_empty());
        assert_eq!(rt.worker_snapshot("agent-fixture"), Some(worker));
        assert_eq!(hub.status("agent-fixture"), Some(Status::Busy));
    }

    #[tokio::test]
    async fn replayed_events_across_reconnect_are_acked_without_duplicating_turn_end() {
        let hub = Hub::new();
        hub.create_local_session(
            "sess-replay".to_owned(),
            "antigravity".to_owned(),
            "/tmp".to_owned(),
            "replay test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let shared_highwaters = Arc::new(RuntimeHighwaters::new());
        let mut snap = super::super::tests::snapshot("sess-replay");
        snap.last_runtime_seq = 0;

        let first = RemoteRuntime::for_test(hub.clone(), vec![snap.clone()]);
        first.attach_highwaters(Arc::clone(&shared_highwaters));
        let mut first_written = Vec::new();
        let turn_ended = Frame::WorkerEvent {
            agent_no: None,
            session_id: "sess-replay".to_owned(),
            worker_epoch: "epoch-1".to_owned(),
            runtime_seq: 1,
            event: RuntimeEvent::TurnEnded {
                turn_id: "turn-1".to_owned(),
                stop_reason: "end_turn".to_owned(),
                usage: None,
            },
            diagnostics: Vec::new(),
        };
        handle_frame(&first.shared, turn_ended.clone(), &mut first_written)
            .await
            .unwrap();
        assert!(!first_written.is_empty(), "first connection ACKs seq 1");
        let after_first = hub.history_page("sess-replay", u64::MAX).unwrap().0;
        let turn_ends_first = after_first
            .iter()
            .filter(|env| matches!(env.event, Event::TurnEnd { .. }))
            .count();
        assert_eq!(turn_ends_first, 1);

        // Simulate disconnect before Ack reached OVH, then replacement runtime
        // receiving a replay of seq 1 followed by fresh seq 2.
        first.disconnect();
        let second = RemoteRuntime::for_test(hub.clone(), vec![snap]);
        second.attach_highwaters(Arc::clone(&shared_highwaters));
        let mut second_written = Vec::new();
        handle_frame(&second.shared, turn_ended, &mut second_written)
            .await
            .unwrap();
        assert!(
            !second_written.is_empty(),
            "replacement connection still ACKs already-projected replay"
        );
        let after_replay = hub.history_page("sess-replay", u64::MAX).unwrap().0;
        let turn_ends_after_replay = after_replay
            .iter()
            .filter(|env| matches!(env.event, Event::TurnEnd { .. }))
            .count();
        assert_eq!(
            turn_ends_after_replay, 1,
            "replayed TurnEnded must not duplicate Hub events"
        );

        let next_event = Frame::WorkerEvent {
            agent_no: None,
            session_id: "sess-replay".to_owned(),
            worker_epoch: "epoch-1".to_owned(),
            runtime_seq: 2,
            event: RuntimeEvent::TurnEnded {
                turn_id: "turn-2".to_owned(),
                stop_reason: "end_turn".to_owned(),
                usage: None,
            },
            diagnostics: Vec::new(),
        };
        handle_frame(&second.shared, next_event, &mut second_written)
            .await
            .unwrap();
        let after_seq2 = hub.history_page("sess-replay", u64::MAX).unwrap().0;
        let turn_ends_after_seq2 = after_seq2
            .iter()
            .filter(|env| matches!(env.event, Event::TurnEnd { .. }))
            .count();
        assert_eq!(turn_ends_after_seq2, 2, "fresh seq 2 projects normally");
    }

    #[tokio::test]
    async fn disconnected_runtime_does_not_advance_shared_highwater_or_ack() {
        let hub = Hub::new();
        hub.create_local_session(
            "sess-fence".to_owned(),
            "antigravity".to_owned(),
            "/tmp".to_owned(),
            "fence test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let shared_highwaters = Arc::new(RuntimeHighwaters::new());
        let mut snap = super::super::tests::snapshot("sess-fence");
        snap.last_runtime_seq = 0;
        let disconnected = RemoteRuntime::for_test(hub.clone(), vec![snap.clone()]);
        disconnected.attach_highwaters(Arc::clone(&shared_highwaters));
        disconnected.disconnect();

        let frame = Frame::WorkerEvent {
            agent_no: None,
            session_id: "sess-fence".to_owned(),
            worker_epoch: "epoch-1".to_owned(),
            runtime_seq: 1,
            event: RuntimeEvent::TurnEnded {
                turn_id: "turn-1".to_owned(),
                stop_reason: "end_turn".to_owned(),
                usage: None,
            },
            diagnostics: Vec::new(),
        };
        let mut stale_written = Vec::new();
        handle_frame(&disconnected.shared, frame.clone(), &mut stale_written)
            .await
            .unwrap();
        assert!(
            stale_written.is_empty(),
            "disconnected runtime must not ACK"
        );
        assert_eq!(
            shared_highwaters.get(&("sess-fence".to_owned(), "epoch-1".to_owned())),
            None,
            "disconnected runtime must not advance shared highwater"
        );

        let replacement = RemoteRuntime::for_test(hub.clone(), vec![snap]);
        replacement.attach_highwaters(Arc::clone(&shared_highwaters));
        let mut live_written = Vec::new();
        handle_frame(&replacement.shared, frame, &mut live_written)
            .await
            .unwrap();
        assert!(!live_written.is_empty());
        assert_eq!(
            shared_highwaters.get(&("sess-fence".to_owned(), "epoch-1".to_owned())),
            Some(1)
        );
        let turn_ends = hub
            .history_page("sess-fence", u64::MAX)
            .unwrap()
            .0
            .into_iter()
            .filter(|env| matches!(env.event, Event::TurnEnd { .. }))
            .count();
        assert_eq!(turn_ends, 1);
    }

    #[tokio::test]
    async fn retryable_admission_withholds_watermark_and_cumulative_ack() {
        let hub = Hub::new();
        let binding = crate::execution_environment::ExecutionBinding::from_record(
            serde_json::to_value(crate::execution_environment::ManagedChildV1 {
                schema: 1,
                phase: "managed_child".into(),
                session_id: "sess-named-retry".into(),
                parent_session_id: "parent".into(),
                machine_id: "hawk".into(),
                workspace_id: "cowboy".into(),
                cwd: "/tmp".into(),
                profile: cowboy_provider_sdk::ManagedRuntimeProfile::ReadOnlyV1,
            })
            .unwrap(),
        );
        hub.create_session(crate::core::SessionRegistration {
            id: "sess-named-retry".to_owned(),
            provider: "codex".to_owned(),
            provider_account_id: crate::provider_account::ProviderAccountId::default(),
            provider_version: "3.4.0".to_owned(),
            provider_generation_digest: "generation".to_owned(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: "hawk".to_owned(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: Some(binding.clone()),
            cwd: "/tmp".to_owned(),
            title: "named retry".to_owned(),
            origin: crate::model::SessionOrigin::Web,
            system: false,
            owner_user_id: None,
            owner_username: None,
        });
        let shared_highwaters = Arc::new(RuntimeHighwaters::new());

        // First runtime has NO admitted worker snapshot yet.
        let first = RemoteRuntime::for_test(hub.clone(), Vec::new());
        first.attach_highwaters(Arc::clone(&shared_highwaters));
        let make_turn = |seq: u64| Frame::WorkerEvent {
            agent_no: None,
            session_id: "sess-named-retry".to_owned(),
            worker_epoch: "epoch-1".to_owned(),
            runtime_seq: seq,
            event: RuntimeEvent::TurnEnded {
                turn_id: format!("turn-{seq}"),
                stop_reason: "end_turn".to_owned(),
                usage: None,
            },
            diagnostics: Vec::new(),
        };
        let (seq1, seq2) = (make_turn(1), make_turn(2));
        let mut written = Vec::new();
        assert!(
            handle_frame(&first.shared, seq1.clone(), &mut written)
                .await
                .is_err(),
            "exhausted retryable seq 1 must fail the stream to trigger replay"
        );
        assert!(written.is_empty(), "retryable seq 1 must not be ACKed");
        let key = ("sess-named-retry".to_owned(), "epoch-1".to_owned());
        assert_eq!(shared_highwaters.get(&key), None);
        // Even if seq 2 arrives on the same connection, cumulative ACK is withheld.
        handle_frame(&first.shared, seq2.clone(), &mut written)
            .await
            .unwrap();
        assert!(
            written.is_empty(),
            "must withhold cumulative ACK past unresolved seq 1"
        );
        assert_eq!(shared_highwaters.get(&key), None);

        // Once the matching snapshot is admitted on the SAME connection,
        // retrying seq 1 clears its floor and unblocks seq 2.
        let mut snap = super::super::tests::snapshot("sess-named-retry");
        snap.last_runtime_seq = 0;
        let launch = snap.launch.as_mut().unwrap();
        launch.provider_version = "3.4.0".to_owned();
        launch.provider_generation_digest = "generation".to_owned();
        launch.execution_binding = Some(binding);
        first
            .shared
            .workers
            .lock()
            .insert("sess-named-retry".to_owned(), snap);
        handle_frame(&first.shared, seq1, &mut written)
            .await
            .unwrap();
        handle_frame(&first.shared, seq2, &mut written)
            .await
            .unwrap();
        assert!(!written.is_empty());
        assert_eq!(shared_highwaters.get(&key), Some(2));
        let turn_ends = hub
            .history_page("sess-named-retry", u64::MAX)
            .unwrap()
            .0
            .into_iter()
            .filter(|env| matches!(env.event, Event::TurnEnd { .. }))
            .count();
        assert_eq!(turn_ends, 2);
    }

    #[tokio::test]
    async fn cross_reconnect_retry_cap_discards_poisoned_event_instead_of_looping_forever() {
        let hub = Hub::new();
        let binding = crate::execution_environment::ExecutionBinding::from_record(
            serde_json::to_value(crate::execution_environment::ManagedChildV1 {
                schema: 1,
                phase: "managed_child".into(),
                session_id: "sess-retry-cap".into(),
                parent_session_id: "parent".into(),
                machine_id: "hawk".into(),
                workspace_id: "cowboy".into(),
                cwd: "/tmp".into(),
                profile: cowboy_provider_sdk::ManagedRuntimeProfile::ReadOnlyV1,
            })
            .unwrap(),
        );
        hub.create_session(crate::core::SessionRegistration {
            id: "sess-retry-cap".to_owned(),
            provider: "codex".to_owned(),
            provider_account_id: crate::provider_account::ProviderAccountId::default(),
            provider_version: "3.4.0".to_owned(),
            provider_generation_digest: "generation".to_owned(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: "hawk".to_owned(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: Some(binding),
            cwd: "/tmp".to_owned(),
            title: "retry cap".to_owned(),
            origin: crate::model::SessionOrigin::Web,
            system: false,
            owner_user_id: None,
            owner_username: None,
        });
        let shared_highwaters = Arc::new(RuntimeHighwaters::new());
        let frame = Frame::WorkerEvent {
            agent_no: None,
            session_id: "sess-retry-cap".to_owned(),
            worker_epoch: "epoch-poison".to_owned(),
            runtime_seq: 1,
            event: RuntimeEvent::TurnEnded {
                turn_id: "turn-1".to_owned(),
                stop_reason: "end_turn".to_owned(),
                usage: None,
            },
            diagnostics: Vec::new(),
        };
        for cycle in 1..=MAX_CROSS_RECONNECT_RETRIES {
            let rt = RemoteRuntime::for_test(hub.clone(), Vec::new());
            rt.attach_highwaters(Arc::clone(&shared_highwaters));
            let mut written = Vec::new();
            assert!(
                handle_frame(&rt.shared, frame.clone(), &mut written)
                    .await
                    .is_err(),
                "cycle {cycle} should still reconnect for replay"
            );
            assert!(written.is_empty());
        }
        // On the next reconnect past the cap, discard & ACK instead of looping.
        let final_rt = RemoteRuntime::for_test(hub.clone(), Vec::new());
        final_rt.attach_highwaters(Arc::clone(&shared_highwaters));
        let mut written = Vec::new();
        handle_frame(&final_rt.shared, frame, &mut written)
            .await
            .expect("exceeding cross-reconnect cap must discard & ACK cleanly");
        assert!(!written.is_empty(), "capped event must be ACKed");
        assert_eq!(
            shared_highwaters.get(&("sess-retry-cap".to_owned(), "epoch-poison".to_owned())),
            Some(1)
        );
        let turn_ends = hub
            .history_page("sess-retry-cap", u64::MAX)
            .unwrap()
            .0
            .into_iter()
            .filter(|env| matches!(env.event, Event::TurnEnd { .. }))
            .count();
        assert_eq!(turn_ends, 0, "discarded poisoned event must not project");
    }
}
