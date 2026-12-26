//! One admission boundary for foreground wakes, reclaim and Provider updates.
//! The Hub's durable queue owns waiting messages; this module owns no messages.
use super::*;
use crate::config::schema::{
    PLUGIN_AUTO_UPDATE_IDLE_SESSIONS, SESSIONS_MEMORY_RECLAIM, SESSIONS_RECLAIM_ON_CAPACITY,
};
use crate::core::settings_keys::{MACHINE_MAINTENANCE_PREFIX, SESSION_RESOURCE_WAIT_PREFIX};
use crate::core::wait_reason;
use crate::machine_protocol::MachineCapacity;

pub mod actor_queues;
#[cfg(test)]
mod actor_queues_tests;
pub mod crashed_workers;
#[cfg(test)]
mod reclaim_retry_tests;
mod slow_retries;
#[cfg(test)]
mod slow_retries_tests;

use actor_queues::{ActorDrain, ActorHead, Heads};

pub use crate::core::MACHINE_CONNECTION_WAIT;
pub use matrix_server_auth::server::WAIT_PREFIX;
/// The runtime Machine is connected but must prove its egress again first.
pub const EVIDENCE_WAIT: &str = wait_reason::MACHINE_EVIDENCE;
/// The wait of an admitted prompt whose execution Machine is offline or booting.
pub const TARGET_WAIT_REASON: &str = crate::core::TARGET_WAIT_REASON;
const WAKE_HEADROOM: u64 = 1 << 30;

#[derive(Default)]
pub struct Coordinator {
    capacities: parking_lot::RwLock<HashMap<String, MachineCapacity>>,
    reclaiming: parking_lot::Mutex<std::collections::HashSet<String>>,
    /// Crashed sessions whose worker is still attached (detection only).
    pub crashed_workers: crashed_workers::Observed,
    /// The queues that session actors keep. Nothing sets it outside tests yet.
    pub actors: actor_queues::Source,
    /// The way to those actors for what clients ask.
    pub commands: std::sync::Arc<super::actor_commands::Source>,
    /// The way back to the Hub for what those actors cannot do.
    pub returns: super::session_actor::returning::Source,
    /// For new sessions that begin at those actors.
    pub births: super::session_births::Source,
    /// Who the notices of replaced sessions go to.
    pub handoffs: super::session_context::passing::Handoffs,
}

impl Coordinator {
    pub fn observe_capacity(&self, machine: &str, capacity: MachineCapacity) {
        self.capacities.write().insert(machine.to_owned(), capacity);
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub memory_reclaim: Option<bool>,
    pub reclaim_on_capacity: Option<bool>,
    pub auto_update_idle_sessions: Option<bool>,
}

pub fn policy(hub: &Hub, config: &crate::config::Handle, machine: &str) -> Policy {
    let saved: Policy = hub
        .setting(&format!("{MACHINE_MAINTENANCE_PREFIX}{machine}"))
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default();
    Policy {
        memory_reclaim: Some(
            saved
                .memory_reclaim
                .unwrap_or_else(|| config.get(&SESSIONS_MEMORY_RECLAIM)),
        ),
        reclaim_on_capacity: Some(
            saved
                .reclaim_on_capacity
                .unwrap_or_else(|| config.get(&SESSIONS_RECLAIM_ON_CAPACITY)),
        ),
        auto_update_idle_sessions: Some(
            saved
                .auto_update_idle_sessions
                .unwrap_or_else(|| config.get(&PLUGIN_AUTO_UPDATE_IDLE_SESSIONS)),
        ),
    }
}

/// A new session's first prompt waits durably for its workspace. Returns the
/// id it was queued under, or `None` when there is no (non-blank) prompt.
pub fn queue_initial_prompt(
    hub: &Hub,
    session: &str,
    prompt: Option<String>,
    cmid: String,
    caller: &crate::prompt_origin::RequestCaller,
) -> Option<String> {
    let prompt = prompt.filter(|text| !text.trim().is_empty())?;
    let origin = crate::prompt_origin::DeliveryOrigin::from_caller(caller);
    hub.requeue_prompt(
        session,
        prompt,
        vec![],
        Some(cmid.clone()),
        Some(origin.clone()),
        Some(origin),
    );
    wait(hub, session, wait_reason::WORKSPACE);
    Some(cmid)
}

/// The reason shown while a held explicit send has lost its wait record (a
/// Controller crash between two writes, a fence that returned it): the
/// maintenance retry that sends it is recreated under this reason.
pub const EXPLICIT_RETRY_WAIT: &str = wait_reason::EXPLICIT_RETRY;

pub fn wait(hub: &Hub, session: &str, reason: &str) {
    wait_for_dispatch(hub, session, reason, None);
}

pub(crate) fn wait_for_dispatch(hub: &Hub, session: &str, reason: &str, cmid: Option<&str>) {
    hub.wait_for_dispatch(session, reason, cmid);
}

pub(crate) fn waiting(hub: &Hub, session: &str) -> Option<(i64, String)> {
    let value = hub.setting(&format!("{SESSION_RESOURCE_WAIT_PREFIX}{session}"))?;
    Some((
        value.get("since_ms")?.as_i64()?,
        value.get("reason")?.as_str()?.to_owned(),
    ))
}

fn is_legacy_uncertain_effect_wait(reason: &str) -> bool {
    (reason.starts_with("the outcome of a target ")
        && reason.ends_with(" is unknown; acknowledge it after reviewing the workspace"))
        || (reason.contains("outcome is uncertain")
            && reason.contains("acknowledge before continuing"))
}

/// Rewrite a persisted wait reason left behind by the retired uncertain-effect
/// acknowledgement gate under the serialized wait update, preserving Pause,
/// queue contents, retry/target flags (so Resume can still revive an Exited
/// session), and held send intent.
fn normalize_legacy_uncertain_wait(hub: &Hub, meta: &crate::core::SessionMeta) {
    let explicit = hub.explicit_wait(&meta.id);
    let mut normalized = None;
    hub.edit_resource_wait(&meta.id, |current| match current {
        Some(value)
            if value
                .get("reason")
                .and_then(serde_json::Value::as_str)
                .is_some_and(is_legacy_uncertain_effect_wait) =>
        {
            let replacement = if !explicit && crate::core::wait_awaits_target(&value) {
                TARGET_WAIT_REASON
            } else {
                EXPLICIT_RETRY_WAIT
            };
            normalized = Some(replacement);
            Some(crate::core::next_wait(Some(&value), replacement))
        }
        other => other,
    });
    if let Some(reason) = normalized
        && waiting(hub, &meta.id).is_some_and(|(_, current)| current == reason)
    {
        hub.set_resource_wait(&meta.id, Some(reason.to_owned()));
    }
}

/// A held explicit send always has a wait that retries it. Its row and the
/// wait are separate records: a Controller crash between their writes, or a
/// fence that returned the row by itself, can leave the row without one.
fn restore_held_waits(hub: &Hub, sessions: &[crate::core::SessionMeta]) {
    for meta in sessions {
        let key = format!("{SESSION_RESOURCE_WAIT_PREFIX}{}", meta.id);
        match hub.setting(&key) {
            None if hub.explicit_wait(&meta.id) => wait(hub, &meta.id, EXPLICIT_RETRY_WAIT),
            // A wait from before intents moved onto rows still names one; its
            // head took it on restore. Rewriting it drops the binding, so a
            // later restart cannot apply it again.
            Some(stale) if stale.get("explicit").is_some() => {
                hub.edit_resource_wait(&meta.id, |current| current);
            }
            Some(value)
                if value
                    .get("reason")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(is_legacy_uncertain_effect_wait) =>
            {
                normalize_legacy_uncertain_wait(hub, meta);
            }
            _ => {}
        }
    }
}

/// Only at startup: a subsequent permanent refusal must end the retry.
fn restore_reclaim_waits(hub: &Hub) {
    for meta in hub.session_list() {
        if meta.status == Status::Crashed
            && waiting(hub, &meta.id).is_none()
            && let Some(cmid) = hub.stranded_reclaim_notice(&meta.id)
        {
            wait_for_dispatch(hub, &meta.id, EXPLICIT_RETRY_WAIT, Some(&cmid));
        }
    }
}

/// Empty, settled queues have no work. A crash or interruption normally
/// ends automatic drain, except for an admitted retry or held explicit send.
/// Never clear the wait between recording it and restoring its queue row.
fn wait_ended(
    hub: &Hub,
    meta: &crate::core::SessionMeta,
    queued: usize,
    retry: bool,
    explicit: bool,
) -> bool {
    (queued == 0
        || (matches!(meta.status, Status::Crashed | Status::Interrupted) && !retry && !explicit))
        && hub.clear_idle_resource_wait(&meta.id)
}

/// Whether maintenance retries a waiting session's head this tick: Pause
/// holds everything but an explicit send. A returned automatic dispatch
/// retains its retry without gaining permission to bypass Pause.
pub(crate) fn retries_wait(meta: &crate::core::SessionMeta, retry: bool, explicit: bool) -> bool {
    (!meta.paused || explicit)
        && (retry || explicit || matches!(meta.status, Status::Exited | Status::Running))
}

fn wait_record(hub: &Hub, session: &str) -> Option<serde_json::Value> {
    hub.setting(&format!("{SESSION_RESOURCE_WAIT_PREFIX}{session}"))
}

/// Whether somebody stopped the session before its automatic prompt came back:
/// the return of the execution Machine does not start it again either.
fn stop_holds(hub: &Hub, meta: &crate::core::SessionMeta, actor: Option<&ActorHead>) -> bool {
    let asked = actor.map_or_else(|| hub.is_stop_asked(&meta.id), |head| head.stop_asked);
    asked && came_back_interrupted(hub, meta, actor)
}

/// Whether an automatic prompt of an interrupted session came back and is next.
fn came_back_interrupted(
    hub: &Hub,
    meta: &crate::core::SessionMeta,
    actor: Option<&ActorHead>,
) -> bool {
    meta.status == Status::Interrupted
        && actor.map_or_else(
            || hub.returned_row_at_head(&meta.id).is_some(),
            |head| head.interrupted(meta),
        )
}

/// Whether an automatic prompt that came back stays until a person sends it:
/// something else than a restart interrupted its session.
fn stopped(
    hub: &Hub,
    meta: &crate::core::SessionMeta,
    actor: Option<&ActorHead>,
    retry: bool,
    explicit: bool,
) -> bool {
    !retry && !explicit && came_back_interrupted(hub, meta, actor)
}

/// Whether the session's wait keeps the execution-Machine retry: its reason
/// is that Machine, or it was when the prompt was admitted and another
/// resource blocks it now.
fn awaits_target(hub: &Hub, session: &str) -> bool {
    wait_record(hub, session).is_some_and(|wait| crate::core::wait_awaits_target(&wait))
}

fn runtime_connected(state: &AppState, machine: &str) -> bool {
    machine == "local"
        || state
            .runtime_router
            .runtime(machine)
            .is_some_and(|runtime| runtime.connected())
}

fn resource_block(state: &AppState, machine: &str) -> Option<&'static str> {
    if machine == "local" {
        return None;
    }
    if !runtime_connected(state, machine) {
        return Some(MACHINE_CONNECTION_WAIT);
    }
    let capacities = state.session_maintenance.capacities.read();
    let Some(capacity) = capacities.get(machine) else {
        return Some(wait_reason::MACHINE_CAPACITY_UNKNOWN);
    };
    if capacity.draining {
        return Some(wait_reason::MACHINE_DRAINING);
    }
    if session_reclaim::occupied(state, machine) >= capacity.max_sessions as usize {
        return Some(wait_reason::WORKER_SLOTS);
    }
    memory_wait(state, machine)
}

/// A prompt waiting for its rebooting execution Machine is only retried once
/// that Machine is connected again; until then the queue is left untouched.
pub(crate) fn execution_target_connected(
    state: &AppState,
    meta: &crate::core::SessionMeta,
) -> bool {
    let Some(record) = &meta.execution_binding else {
        return true;
    };
    let Some(target) = record
        .decode()
        .ok()
        .map(|binding| binding.environment.machine_id)
        .or_else(|| {
            record
                .recovery()
                .map(|intent| intent.previous.environment.machine_id)
        })
    else {
        return true;
    };
    state.machine_control.operation_connection(&target).is_ok()
}

fn workspace_ready_for_slot(hub: &Hub, session: &str) -> bool {
    super::colocated_preparation::pending(hub, session).is_none()
}

/// Whether a waiting session's retry would only find its head blocked. Skips
/// popping and re-persisting the entire message on every blocked tick (the
/// dispatcher still atomically rechecks), and an explicit retry waiting for
/// the edit of its row leaves the Machine's one wake this tick to another
/// waiting session.
fn retry_blocked(state: &Arc<AppState>, meta: &crate::core::SessionMeta, explicit: bool) -> bool {
    !workspace_ready_for_slot(&state.hub, &meta.id)
        || !execution_target_connected(state, meta)
        || account_parked(state, meta)
        || provider_fenced(state, &meta.id)
        || state
            .supervisor
            .runtime_evidence_pending(&meta.provider, &meta.machine_id)
        // A held send waits for a running workspace preparation; retrying it
        // meanwhile would pop and return the row on every tick. Without one
        // running, the retry's preflight starts it.
        || (explicit && state.workspace_preparations.lock().contains(&meta.id))
        || state.hub.retry_held_for_editing(&meta.id, explicit)
}

/// The session's Provider is being uninstalled or reconciled on its Machine:
/// a retry would only return the prompt, spending the Machine's one wake.
fn provider_fenced(state: &AppState, session: &str) -> bool {
    provider_fence_key_for_session(&state.hub, session).is_some_and(|key| {
        state
            .plugin_lifecycle_fences
            .read()
            .get(&key)
            .is_some_and(|fence| *fence != PluginFenceState::Installing)
    })
}

/// A named-only account parks the session's queue: show why and skip it.
fn account_parked(state: &Arc<AppState>, meta: &crate::core::SessionMeta) -> bool {
    let reason = provider_accounts::controls::parked_reason(&state.accounts, meta);
    if let Some(reason) = &reason {
        wait(&state.hub, &meta.id, reason);
    }
    reason.is_some()
}

/// Whether the session waits for a Machine to come back, with others of its
/// account that would all go on at the same moment.
fn cut_off(state: &AppState, meta: &crate::core::SessionMeta) -> bool {
    !runtime_connected(state, &meta.machine_id)
        || !execution_target_connected(state, meta)
        || state
            .supervisor
            .runtime_evidence_pending(&meta.provider, &meta.machine_id)
}

/// The sessions of a released or recovering Claude account start one after
/// another: show that this one waits for its turn and skip it. `take` takes
/// the turn.
fn start_waits(
    state: &Arc<AppState>,
    meta: &crate::core::SessionMeta,
    take: bool,
    asked: &crate::core::Asked,
) -> bool {
    let reason = provider_accounts::controls::start_wait(&state.accounts, meta, take, asked);
    if let Some(reason) = reason {
        wait(&state.hub, &meta.id, reason);
        if reason == wait_reason::CRASH_LOOP && state.supervisor.has_live_worker(&meta.id) {
            state.hub.pass_unasked(&meta.id);
        }
    }
    reason.is_some()
}

/// End the session's wait, and the explicit intent of a send it held.
pub fn clear_wait(hub: &Hub, session: &str) {
    hub.clear_resource_wait(session);
}

pub fn has_waiters(state: &AppState, machine: &str) -> bool {
    state.hub.session_list().iter().any(|s| {
        s.machine_id == machine
            && workspace_ready_for_slot(&state.hub, &s.id)
            // Waiting for an execution Machine needs no runtime worker slot.
            && waiting(&state.hub, &s.id).is_some_and(|(_, reason)| {
                ![TARGET_WAIT_REASON, wait_reason::NOT_STORED].contains(&reason.as_str())
            })
            && state.hub.session_info(&s.id).is_some_and(|i| {
                let (queued, explicit) = state.session_maintenance.actors.queued(&state.hub, &i);
                queued
                    && (!i.meta.paused || explicit)
                    // Parked for good: no worker slot can ever serve it.
                    && !provider_accounts::retirement::session_retired(&state.accounts, &i.meta)
            })
    })
}

/// Missing observations on an old/non-Linux Machine retain its slot guard.
/// Once a Machine reports memory, a stale observation cannot admit a burst.
pub fn memory_wait(state: &AppState, machine: &str) -> Option<&'static str> {
    let observed = state.machine_control.host_resources(machine)?;
    if now_ms().saturating_sub(observed.observed_at_ms) > 60_000 {
        return Some(wait_reason::MEMORY_UNKNOWN);
    }
    let resources = &observed.resources;
    let headroom = resources
        .memory_headroom_bytes
        .unwrap_or(resources.memory_available_bytes)
        .min(resources.memory_available_bytes);
    // Starting workers still have allocations ahead of them.
    let starting = state
        .hub
        .session_list()
        .iter()
        .filter(|s| {
            s.machine_id == machine
                && s.status == Status::Starting
                && holds_worker_slot(&state.runtime_router, s)
        })
        .count() as u64;
    (headroom < WAKE_HEADROOM.saturating_add(starting.saturating_mul(512 << 20)))
        .then_some(wait_reason::MEMORY)
}

/// The runner of a call or a workflow waits to start its child, which has no
/// prompt yet. It shows why.
fn child_waits(state: &Arc<AppState>, meta: &crate::core::SessionMeta, queued: usize) -> bool {
    queued == 0
        && (state.hub.is_managed_child(&meta.id) || state.hub.is_orchestrated_child(&meta.id))
        && provider_accounts::controls::start_held(&state.accounts, &meta.id, false).is_some()
}

fn admit(state: &Arc<AppState>, session: &str) -> Result<Box<dyn Send>, String> {
    let info = state
        .hub
        .session_info(session)
        .ok_or("Session no longer exists")?;
    provider_accounts::controls::revival_gate(&state.accounts, &info.meta)?;
    let blocked = |reason: &str| format!("{WAIT_PREFIX}{reason}");
    if provider_accounts::controls::braked(&state.accounts, &info.meta) {
        return Err(blocked(wait_reason::CRASH_LOOP));
    }
    let machine = &info.meta.machine_id;
    if machine == "local" {
        return Ok(Box::new(()));
    }
    let guard = session_reclaim::decisions(machine)
        .try_lock_owned()
        .map_err(|_| blocked(wait_reason::MAINTENANCE))?;
    if let Some(reason) = resource_block(state, machine) {
        return Err(blocked(reason));
    }
    session_reclaim::recent_wakes(Some(session));
    Ok(Box::new(guard))
}

/// Explicit reloads share the maintenance fence. Replacing an existing worker
/// needs no additional slot; initializing a dormant one does.
pub fn reload_lease(state: &Arc<AppState>, session: &str) -> Result<Box<dyn Send>, String> {
    let info = state
        .hub
        .session_info(session)
        .ok_or("Session no longer exists")?;
    if !holds_worker_slot(&state.runtime_router, &info.meta) {
        return admit(state, session);
    }
    provider_accounts::controls::revival_gate(&state.accounts, &info.meta)?;
    // The worker that runs goes on meanwhile.
    if provider_accounts::controls::braked(&state.accounts, &info.meta) {
        return Err(format!("{WAIT_PREFIX}{}", wait_reason::CRASH_LOOP));
    }
    session_reclaim::decisions(&info.meta.machine_id)
        .try_lock_owned()
        .map(|guard| Box::new(guard) as Box<dyn Send>)
        .map_err(|_| format!("{WAIT_PREFIX}{}", wait_reason::MAINTENANCE))
}

/// Let the queues go on whose way is free. The Hub's own go at once. What the
/// queues of `actors` may send is returned; they share the order, the gates, the
/// paces and the one wake for each Machine with the Hub's.
fn retry_waiting_sessions(
    state: &Arc<AppState>,
    sessions: &[crate::core::SessionMeta],
    actors: &Heads,
) -> Vec<ActorDrain> {
    restore_held_waits(&state.hub, sessions);
    actor_queues::restore_waits(&state.hub, sessions, actors);
    let mut drains = Vec::new();
    let mut waiting_sessions = sessions
        .iter()
        .filter_map(|meta| {
            if let Some((since, reason)) = waiting(&state.hub, &meta.id) {
                return Some((since, meta, Some(reason)));
            }
            // A timer put it there, which itself sends nothing.
            let head = actors.get(&meta.id)?.as_ref()?;
            head.goes(false).then_some((i64::MAX, meta, None))
        })
        .collect::<Vec<_>>();
    waiting_sessions.sort_by_key(|(since, meta, _)| (*since, meta.id.as_str()));
    let mut resumed = std::collections::HashSet::new();
    for (_, meta, reason) in waiting_sessions {
        let actor = actors.get(&meta.id);
        let head = actor.and_then(Option::as_ref);
        let returned = matches!(meta.status, Status::Crashed | Status::Interrupted)
            .then(|| match actor {
                None => state.hub.returned_dispatch_head(&meta.id),
                Some(_) => head.and_then(|head| head.returned(&state.hub, meta)),
            })
            .flatten();
        let awaits_target = match actor {
            None => awaits_target(&state.hub, &meta.id),
            Some(_) => head.is_some_and(|head| head.awaits_target),
        };
        let retry = returned.is_some() || (awaits_target && !stop_holds(&state.hub, meta, head));
        let waits = reason.is_some();
        // A person has to send this one.
        let for_person = (actor.is_none())
            .then(|| state.hub.head_for_person(&meta.id))
            .flatten();
        let shown = reason.as_deref() == Some(wait_reason::NOT_STORED);
        let not_stored = actor.is_none() && (shown || for_person == Some(true));
        if waits {
            state.hub.set_resource_wait(&meta.id, reason);
        }
        let Some(info) = state.hub.session_info(&meta.id) else {
            continue;
        };
        let (queued, explicit) = match actor {
            None => (info.queue_count, state.hub.explicit_wait(&meta.id)),
            Some(_) => (
                usize::from(head.is_some()),
                head.is_some_and(|head| head.requested),
            ),
        };
        if not_stored && !explicit {
            if !shown {
                wait(&state.hub, &meta.id, wait_reason::NOT_STORED);
            }
            // Its reason goes with it, and not with a crash of the session.
            let queued = for_person.map_or(0, |_| queued);
            wait_ended(&state.hub, meta, queued, true, explicit);
            continue;
        }
        // Before the wait can end: the Hub's own queue of an actor is empty.
        if stopped(&state.hub, meta, head, retry, explicit) {
            wait(&state.hub, &meta.id, wait_reason::STOPPED);
            continue;
        }
        if child_waits(state, meta, queued) || wait_ended(&state.hub, meta, queued, retry, explicit)
        {
            continue;
        }
        if retries_wait(meta, retry, explicit) {
            if cut_off(state, meta) {
                provider_accounts::controls::cut_off(&state.accounts, meta);
            }
            let asked = match actor {
                None => state.hub.asked_head(&meta.id),
                Some(_) => head.map_or(crate::core::Asked::Other, ActorHead::asked),
            };
            let stays = |head: &ActorHead| {
                !head.goes(waits)
                    || colocated_preparation::pending(&state.hub, &meta.id).is_some()
                    || !state.hub.takes_actor_prompt(&meta.id, head.cmid.as_deref())
            };
            if retry_blocked(state, meta, explicit)
                || head.is_some_and(stays)
                || start_waits(state, meta, false, &asked)
            {
                continue;
            }
            // Last of all, so that one that cannot go anyway keeps no place there.
            let in_line = || actor.is_none() && !state.hub.head_may_leave(&meta.id);
            if holds_worker_slot(&state.runtime_router, meta) {
                if !runtime_connected(state, &meta.machine_id) || in_line() {
                    continue;
                }
            } else {
                if let Some(reason) = resource_block(state, &meta.machine_id) {
                    wait(&state.hub, &meta.id, reason);
                    continue;
                }
                if session_reclaim::decisions(&meta.machine_id)
                    .try_lock_owned()
                    .is_err()
                    || in_line()
                    || !resumed.insert(meta.machine_id.clone())
                {
                    continue;
                }
            }
            if start_waits(state, meta, true, &asked) {
                continue;
            }
            if let Some(head) = head {
                drains.push(head.drain(&meta.id, waits));
            } else if explicit {
                state.hub.retry_explicit_wait(&meta.id);
            } else {
                // A returned prompt goes only while its own row still leads.
                let row = returned.or_else(|| state.hub.returned_row_at_head(&meta.id));
                state.hub.retry_connected_head(&meta.id, row.as_deref());
            }
        }
    }
    drains
}

/// One round of retries, for the sessions of the Hub and of the actors.
async fn retry_sessions(state: &Arc<AppState>, sessions: &[crate::core::SessionMeta]) {
    let queues = &state.session_maintenance.actors;
    let Some(read) = queues.heads(sessions).await else {
        return;
    };
    let drains = retry_waiting_sessions(state, &read.sessions, &read.heads);
    actor_queues::show_what_stays(&state.hub, &read.sessions, &read.heads);
    actor_queues::show_prompts_held(&state.hub, &read.heads);
    queues.go_on(drains).await;
}

pub fn start(state: &Arc<AppState>) {
    restore_reclaim_waits(&state.hub);
    let weak = Arc::downgrade(state);
    state
        .supervisor
        .set_wake_admission(Arc::new(move |session| {
            let state = weak.upgrade().ok_or("Controller is stopping")?;
            admit(&state, session)
        }));
    let weak = Arc::downgrade(state);
    state
        .supervisor
        .set_recovery_admission(Arc::new(move |session| {
            let state = weak.upgrade().ok_or("Controller is stopping")?;
            reload_lease(&state, session)
        }));
    let weak = Arc::downgrade(state);
    tokio::spawn(async move {
        // Seed offline Machines once. Accepted handshakes carry subsequent
        // capacity changes; do not reload full Plugin inventories every tick.
        if let Some(state) = weak.upgrade()
            && let Some(store) = &state.store
            && let Ok(machines) = store.list_machines().await
        {
            let mut capacities = state.session_maintenance.capacities.write();
            for machine in machines.into_iter().filter(|machine| !machine.revoked) {
                if let Some(capacity) = machine
                    .inventory
                    .get("capacity")
                    .and_then(|value| serde_json::from_value(value.clone()).ok())
                {
                    capacities.entry(machine.id).or_insert(capacity);
                }
            }
        }
        let mut last_projection = std::collections::BTreeMap::new();
        loop {
            let Some(state) = weak.upgrade() else { return };
            if *state.shutdown.borrow() {
                return;
            }
            let mut sessions = state.hub.session_list();
            let mut projection = std::collections::BTreeMap::<String, usize>::new();
            for session in &sessions {
                if holds_worker_slot(&state.runtime_router, session) {
                    *projection.entry(session.machine_id.clone()).or_default() += 1;
                }
            }
            if projection != last_projection {
                state.machine_snapshots.publish().await;
                last_projection = projection;
            }
            // Their waits stay in the main Store too, for whoever has them later.
            sessions.retain(|session| !state.hub.is_left_out(&session.id));
            retry_sessions(&state, &sessions).await;
            let capacities = state.session_maintenance.capacities.read().clone();
            for (machine, capacity) in capacities {
                let woken = session_reclaim::recent_wakes(None);
                let eligible = session_reclaim::candidates(&state, &machine)
                    .into_iter()
                    .filter(|candidate| !woken.contains(&candidate.id))
                    .collect::<Vec<_>>();
                if capacity.draining
                    || !has_waiters(&state, &machine)
                    || policy(&state.hub, &state.service_config, &machine).reclaim_on_capacity
                        != Some(true)
                    || session_reclaim::occupied(&state, &machine) < capacity.max_sessions as usize
                    || session_reclaim::choose(
                        &eligible,
                        state
                            .service_config
                            .get(&crate::config::schema::SESSIONS_RECLAIM_MIN_IDLE),
                    )
                    .is_none()
                    || !state
                        .session_maintenance
                        .reclaiming
                        .lock()
                        .insert(machine.clone())
                {
                    continue;
                }
                let state = Arc::clone(&state);
                tokio::spawn(async move {
                    // Uses the same Machine decision lock as admission, memory
                    // reclaim and updates; the actual dispatch checks again.
                    let _ = session_reclaim::reserve_slot(&state, &machine, &capacity).await;
                    state.session_maintenance.reclaiming.lock().remove(&machine);
                });
            }
            drop(state);
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
    });
}

pub async fn inventory(
    State(state): State<Arc<AppState>>,
    Extension(authenticated): Extension<AuthenticatedProductRequest>,
) -> Response {
    let machines = match state.machine_snapshots.load().await {
        Ok(m) => m,
        Err(e) => return (StatusCode::SERVICE_UNAVAILABLE, e.to_string()).into_response(),
    };
    let sessions = state
        .hub
        .session_list_filtered(|owner| authenticated.principal.can_see(owner));
    Json(machines.into_iter().map(|machine| {
        let rows: Vec<_> = sessions.iter().filter(|s| s.machine_id == machine.id).collect();
        let waiting: Vec<_> = rows.iter().filter_map(|s| {
            let (_, reason) = waiting(&state.hub, &s.id)?;
            let info = state.hub.session_info(&s.id)?;
            let (queued, _) = state.session_maintenance.actors.queued(&state.hub, &info);
            queued.then(|| serde_json::json!({"id": s.id, "title": s.title, "reason": reason, "paused": s.paused}))
        }).collect();
        serde_json::json!({
            "can_configure": authenticated.principal.role.at_least(crate::admin::AdminRole::Operator),
            "policy": policy(&state.hub, &state.service_config, &machine.id),
            "sessions": rows.len(),
            "working": rows.iter().filter(|s| s.status == Status::Busy).count(),
            "warm": rows.iter().filter(|s| s.status == Status::Running && holds_worker_slot(&state.runtime_router, s)).count(),
            "sleeping": rows.iter().filter(|s| s.status == Status::Exited).count(),
            "starting": rows.iter().filter(|s| s.status == Status::Starting).count(),
            "updating": rows.iter().filter(|s| s.provider_update.is_some()).count(),
            "waiting": waiting,
            "crashed_workers": state.session_maintenance.crashed_workers.report(
                &rows,
                machine.connected,
                |session| {
                    state
                        .runtime_router
                        .runtime(&session.machine_id)
                        .map_or(
                            crate::remote_runtime::CrashedWorkerObservation::Unavailable,
                            |runtime| runtime.last_crashed_worker(&session.id),
                        )
                },
            ),
            // The resource panel does not need Plugin or workspace inventories.
            "machine": {
                "id": machine.id, "display_name": machine.display_name,
                "local": machine.local, "connected": machine.connected,
                "capacity": machine.capacity, "active_sessions": machine.active_sessions,
                "resources": machine.resources,
            },
        })
    }).collect::<Vec<_>>()).into_response()
}

pub async fn configure(
    State(state): State<Arc<AppState>>,
    Path(machine): Path<String>,
    Extension(authenticated): Extension<AuthenticatedProductRequest>,
    Json(value): Json<Policy>,
) -> Response {
    if !authenticated
        .principal
        .role
        .at_least(crate::admin::AdminRole::Operator)
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !state
        .session_maintenance
        .capacities
        .read()
        .contains_key(&machine)
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    let key = format!("{MACHINE_MAINTENANCE_PREFIX}{machine}");
    let (value, snapshot) = state.hub.with_settings_mut(|settings| {
        let mut saved: Policy = settings
            .get(&key)
            .cloned()
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or_default();
        if value.memory_reclaim.is_some() {
            saved.memory_reclaim = value.memory_reclaim;
        }
        if value.reclaim_on_capacity.is_some() {
            saved.reclaim_on_capacity = value.reclaim_on_capacity;
        }
        if value.auto_update_idle_sessions.is_some() {
            saved.auto_update_idle_sessions = value.auto_update_idle_sessions;
        }
        let value = serde_json::to_value(saved).expect("maintenance policy");
        let snapshot = Hub::commit_setting_locked(settings, key.clone(), value.clone());
        (value, snapshot)
    });
    state.hub.publish_setting(key, value, snapshot);
    Json(policy(&state.hub, &state.service_config, &machine)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colocated_pending_is_not_a_worker_slot_waiter() {
        let hub = Hub::new();
        let meta = serde_json::from_value(serde_json::json!({
            "id": "pending", "provider": "antigravity", "machine_id": "machine",
            "cwd": "/src/repo", "title": "test", "origin": "web", "status": "exited",
            "execution_binding": {
                "schema": 1, "phase": "colocated_pending_v1", "preparation_id": "first",
                "session_id": "pending", "machine_id": "machine", "workspace_id": "repo",
                "source_path": "/src/repo", "account_id": "86d71674-0063-4bb1-ada9-396e0c55bc7e"
            }
        }))
        .unwrap();
        assert!(hub.project_persisted_session(meta));
        hub.create_local_session(
            "ready".into(),
            "codex".into(),
            "/tmp".into(),
            "test".into(),
            crate::core::SessionOrigin::Web,
            false,
        );
        assert!(!workspace_ready_for_slot(&hub, "pending"));
        assert!(workspace_ready_for_slot(&hub, "ready"));
    }

    #[test]
    fn per_machine_overrides_preserve_defaults_and_other_machines() {
        let hub = Hub::new();
        let config = crate::config::Handle::new(crate::config::Config::defaults(
            crate::config::Scope::Service,
        ));
        let before = policy(&hub, &config, "ovh");
        hub.set_setting(
            format!("{MACHINE_MAINTENANCE_PREFIX}ovh"),
            serde_json::json!({"memory_reclaim": true}),
        );
        let after = policy(&hub, &config, "ovh");
        assert_eq!(after.memory_reclaim, Some(true));
        assert_eq!(after.reclaim_on_capacity, before.reclaim_on_capacity);
        assert_eq!(
            after.auto_update_idle_sessions,
            before.auto_update_idle_sessions
        );
        assert_eq!(
            policy(&hub, &config, "hawk").memory_reclaim,
            before.memory_reclaim
        );
    }

    #[test]
    fn resource_wait_reason_survives_restart_without_resetting_queue_order() {
        let hub = Hub::new();
        wait(&hub, "a", "memory");
        let since = waiting(&hub, "a").unwrap().0;
        wait(&hub, "a", "capacity");
        assert_eq!(waiting(&hub, "a"), Some((since, "capacity".into())));
        let restored = Hub::new();
        restored.load_settings(hub.settings_snapshot().into_iter().collect());
        assert_eq!(waiting(&restored, "a"), waiting(&hub, "a"));
        clear_wait(&restored, "a");
        assert_eq!(waiting(&restored, "a"), None);
    }

    // A crashed session whose execution Machine came back but whose worker
    // slots are full shows the capacity reason; it keeps the retry right it
    // was admitted with, so maintenance neither clears it nor lets an
    // automatic drain take the head.
    #[test]
    fn a_second_blocker_keeps_the_target_retry_right() {
        let hub = Hub::new();
        assert!(!awaits_target(&hub, "a"));
        wait(&hub, "a", TARGET_WAIT_REASON);
        assert!(awaits_target(&hub, "a"));
        wait(&hub, "a", "all worker slots are occupied");
        assert_eq!(
            waiting(&hub, "a").map(|(_, reason)| reason).as_deref(),
            Some("all worker slots are occupied")
        );
        assert!(awaits_target(&hub, "a"));
        let restored = Hub::new();
        restored.load_settings(hub.settings_snapshot().into_iter().collect());
        assert!(awaits_target(&restored, "a"));
        clear_wait(&hub, "a");
        assert!(!awaits_target(&hub, "a"));
        // An ordinary wait never gains it.
        wait(&hub, "b", "memory");
        assert!(!awaits_target(&hub, "b"));
    }

    // A held row whose wait record was lost gets one back, so maintenance
    // still sends it through Pause; a session without one is left alone.
    #[test]
    fn a_held_row_without_a_wait_gets_one_back() {
        let hub = Hub::new();
        for id in ["held", "plain"] {
            hub.create_local_session(
                id.into(),
                "codex".into(),
                "/tmp".into(),
                "test".into(),
                crate::core::SessionOrigin::Web,
                false,
            );
            hub.set_paused(id, true);
            hub.submit(
                id,
                "m".into(),
                vec![],
                Some(format!("c-{id}")),
                &crate::prompt_origin::RequestCaller::Person,
            );
        }
        let Some(Outbound::SyncPatch { value, .. }) = hub.queue_resync("held") else {
            panic!("queue missing");
        };
        let row = value["queue"][0]["id"].as_str().unwrap().to_owned();
        assert_eq!(
            hub.hold_queued(
                "held",
                &row,
                &crate::prompt_origin::RequestCaller::Person,
                Some("send"),
                "r",
            ),
            crate::core::HoldOutcome::Held
        );
        hub.edit_resource_wait("held", |_| None);
        assert!(waiting(&hub, "held").is_none());
        restore_held_waits(&hub, &hub.session_list());
        assert_eq!(
            waiting(&hub, "held").map(|(_, reason)| reason).as_deref(),
            Some(EXPLICIT_RETRY_WAIT)
        );
        assert!(waiting(&hub, "plain").is_none());
    }

    #[test]
    fn legacy_uncertain_wait_reasons_normalize_while_preserving_pause_queue_and_held_intent() {
        let hub = Hub::new();
        for (id, paused) in [
            ("paused-exited", true),
            ("paused-target", true),
            ("paused-held", true),
            ("unpaused", false),
        ] {
            hub.create_local_session(
                id.into(),
                "antigravity".into(),
                "/tmp".into(),
                "test".into(),
                crate::core::SessionOrigin::Web,
                false,
            );
            hub.set_paused(id, paused);
            hub.submit(
                id,
                format!("msg-{id}"),
                vec![],
                Some(format!("c-{id}")),
                &crate::prompt_origin::RequestCaller::Person,
            );
        }
        hub.set_status("paused-exited", Status::Exited, None);
        let Some(Outbound::SyncPatch { value, .. }) = hub.queue_resync("paused-held") else {
            panic!("queue missing");
        };
        let held_row = value["queue"][0]["id"].as_str().unwrap().to_owned();
        assert_eq!(
            hub.hold_queued(
                "paused-held",
                &held_row,
                &crate::prompt_origin::RequestCaller::Person,
                Some("send"),
                "r",
            ),
            crate::core::HoldOutcome::Held
        );
        wait(
            &hub,
            "paused-exited",
            "the outcome of a target process/terminate is unknown; acknowledge it after reviewing the workspace",
        );
        wait(&hub, "paused-target", TARGET_WAIT_REASON);
        wait(
            &hub,
            "paused-target",
            "the outcome of a target process/terminate is unknown; acknowledge it after reviewing the workspace",
        );
        wait(
            &hub,
            "paused-held",
            "Target process/terminate outcome is uncertain (sequence 9); review and acknowledge before continuing",
        );
        wait(
            &hub,
            "unpaused",
            "the outcome of a target fs/writeFile is unknown; acknowledge it after reviewing the workspace",
        );

        restore_held_waits(&hub, &hub.session_list());

        // Ordinary paused Exited session rewrites the obsolete acknowledgement
        // instruction while keeping its retry wait so Resume still revives it.
        assert_eq!(
            waiting(&hub, "paused-exited")
                .map(|(_, reason)| reason)
                .as_deref(),
            Some(EXPLICIT_RETRY_WAIT)
        );
        let exited_info = hub.session_info("paused-exited").unwrap();
        assert!(exited_info.meta.paused);
        assert_eq!(
            exited_info.meta.resource_wait.as_deref(),
            Some(EXPLICIT_RETRY_WAIT)
        );
        assert_eq!(exited_info.queue_count, 1);

        // Paused target wait preserves its target retry right and drops legacy text.
        assert!(awaits_target(&hub, "paused-target"));
        assert_eq!(
            waiting(&hub, "paused-target")
                .map(|(_, reason)| reason)
                .as_deref(),
            Some(TARGET_WAIT_REASON)
        );
        assert!(hub.session_info("paused-target").unwrap().meta.paused);

        // Held explicit send stays paused, keeps its held intent, and replaces
        // the obsolete acknowledgement text with the standard retry wait.
        assert_eq!(
            waiting(&hub, "paused-held")
                .map(|(_, reason)| reason)
                .as_deref(),
            Some(EXPLICIT_RETRY_WAIT)
        );
        let held_info = hub.session_info("paused-held").unwrap();
        assert!(held_info.meta.paused);
        assert!(hub.explicit_wait("paused-held"));
        assert_eq!(
            held_info.meta.resource_wait.as_deref(),
            Some(EXPLICIT_RETRY_WAIT)
        );
        assert_eq!(held_info.queue_count, 1);

        // Unpaused queued prompt keeps a normalized wait so maintenance wakes it.
        assert_eq!(
            waiting(&hub, "unpaused")
                .map(|(_, reason)| reason)
                .as_deref(),
            Some(EXPLICIT_RETRY_WAIT)
        );
        assert_eq!(
            hub.session_info("unpaused")
                .unwrap()
                .meta
                .resource_wait
                .as_deref(),
            Some(EXPLICIT_RETRY_WAIT)
        );
    }
}
