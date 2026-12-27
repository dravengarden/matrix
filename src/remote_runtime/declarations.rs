//! The adopt-only declarations the Controller caches from worker reports and
//! re-sends on every Machine (re)connect, and what settles or replaces a start.
use super::pending_commands::PendingCommands;
use super::{CoreCommand, Shared, StartSession, WorkerSnapshot, WorkerState, snapshot};

/// Cache the worker's launch as its adopt-only declaration. Returns that
/// declaration when the Machine needs it sent again (see below).
pub(super) fn update_declaration(shared: &Shared, worker: &WorkerSnapshot) -> Option<StartSession> {
    if !snapshot::admits_worker(shared, worker) {
        return None;
    }
    let mut session = worker.launch.clone()?;
    session.adopt_only = true;
    // Reports describe the running worker, not the current desired startup
    // preferences. Recovery can reconcile against Hub preferences after open.
    session.initial_config_preferences = None;
    // A worker never reports its session-extension switches, and the Machine
    // may fill a report from its own stale declaration. The session's current
    // ones win, as any relaunch declares them; an ordinary launch records no
    // declaration here at all. Every Machine (re)connect re-sends this cache,
    // and the Machine relaunches from it on a generation cutover, which
    // refuses an MCP launch without them (2026-11-25, sess-1794380205511
    // crashed after an OVH Machine restart).
    let current = shared
        .hub
        .session_info(&session.session_id)
        .map(|info| crate::controller_hooks::launch_extensions(&shared.hub, &info.meta));
    // A draining MCP worker that reported after this connection's declarations
    // waits for them: the Machine keeps it until it can relaunch it, and its
    // own idle and permission checks decide when.
    let repair = worker.drain_requested
        && session.mcp_plan.is_some()
        && session.extensions.is_none()
        && current.is_some()
        && shared
            .declaration_repairs
            .lock()
            .get(&session.session_id)
            .is_none_or(|epoch| epoch != &worker.worker_epoch);
    let mut declarations = shared.declarations.lock();
    let declared = declarations
        .get(&session.session_id)
        .and_then(|old| old.extensions.clone());
    session.extensions = current.or(session.extensions).or(declared);
    declarations.insert(session.session_id.clone(), session.clone());
    repair.then_some(session)
}

/// Send a repaired declaration after the snapshot acknowledged earlier ones,
/// once per worker epoch. A reset holds its own declaration: the claim and
/// the insertion happen under the locks a reset takes, so neither replaces
/// the other.
pub(super) fn resend_declaration(shared: &Shared, session: StartSession, epoch: &str) {
    let key = format!("ensure:{}", session.session_id);
    let resetting = shared.resetting.lock();
    if resetting.contains(&session.session_id) {
        return;
    }
    let mut pending = shared.pending.lock();
    if pending.contains_key(&key) {
        return;
    }
    shared
        .declaration_repairs
        .lock()
        .insert(session.session_id.clone(), epoch.to_owned());
    shared.sent.lock().remove(&key);
    pending.insert(key, CoreCommand::EnsureSession { session });
    drop(pending);
    drop(resetting);
    let _ = shared.notify.send(());
}

/// A start that succeeds gets no answer: the worker's report settles it.
pub(super) fn acknowledge_pending_ensure_from_snapshot(shared: &Shared, worker: &WorkerSnapshot) {
    let key = format!("ensure:{}", worker.session_id);
    let mut pending = shared.pending.lock();
    if let Some(CoreCommand::EnsureSession { session }) = pending.get(&key)
        && snapshot_satisfies_ensure(worker, session)
    {
        // Its marks end with it, before another start can take the same key:
        // that one is judged and counted on its own.
        pending.remove(&key);
        shared.sent.lock().remove(&key);
        forget_attempt(shared, &key);
    }
}

/// `pending` is locked by the caller.
fn forget_attempt(shared: &Shared, key: &str) {
    shared.attempted_sends.lock().remove(key);
    shared.retransmitted_sends.lock().remove(key);
}

/// Queue a start in place of whatever has its key. An unsettled start keeps its
/// mark, because this may be the same one again. A declaration starts nothing,
/// so its mark says nothing about the start that takes its place.
pub(super) fn insert_start(
    shared: &Shared,
    pending: &mut PendingCommands,
    key: String,
    command: CoreCommand,
) -> u64 {
    let declares = |command: &CoreCommand| matches!(command, CoreCommand::EnsureSession { session } if session.adopt_only);
    if pending.get(&key).is_some_and(declares) && !declares(&command) {
        forget_attempt(shared, &key);
    }
    pending.insert(key, command)
}

// Broker snapshots and outbound controller commands travel independently. A
// pre-existing retired snapshot must not acknowledge an EnsureSession before
// that command reaches Machine, or an explicit revive can disappear in flight.
pub(super) fn snapshot_satisfies_ensure(worker: &WorkerSnapshot, session: &StartSession) -> bool {
    let Some(launch) = worker.launch.as_ref() else {
        return false;
    };
    // initial_config_preferences is deliberately absent: changing a runtime
    // option is not a change to the worker's launch identity.
    if launch.cwd != session.cwd
        || launch.execution_binding != session.execution_binding
        || launch.mcp_plan != session.mcp_plan
        || launch.subagent_policy != session.subagent_policy
        || launch.swarm_policy != session.swarm_policy
        || launch.workflow_agent_policy != session.workflow_agent_policy
        || launch.delegation_launch != session.delegation_launch
        || launch.provider != session.provider
        || launch.provider_account_id != session.provider_account_id
        || launch.provider_version != session.provider_version
        || launch.provider_generation_digest != session.provider_generation_digest
        || launch.provider_auth_generation != session.provider_auth_generation
        || launch.provider_credential_auth_generation != session.provider_credential_auth_generation
        || session
            .agent_session_id
            .as_ref()
            .is_some_and(|native_id| worker.agent_session_id.as_ref() != Some(native_id))
        || matches!(worker.state, WorkerState::Exited | WorkerState::Crashed)
    {
        return false;
    }
    if session.generation.is_empty() || worker.generation == session.generation {
        return true;
    }
    if launch.fallback_for.as_deref() == Some(session.generation.as_str()) {
        return true;
    }
    worker.state == WorkerState::Busy
        || worker.current_turn_id.is_some()
        || !worker.pending_permissions.is_empty()
}
