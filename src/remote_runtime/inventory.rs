//! Welcome inventory admission and terminal placeholder reconciliation.
use super::{
    Arc, Duration, Frame, HashSet, Ordering, Shared, WorkerSnapshot, WorkerState, foreign_session,
    highwaters, interrupted_reload, native_admission, notice_recovery, reject_foreign_frame,
    snapshot, worker_status, worker_tasks,
};
use snapshot::{project_snapshot, project_snapshot_with_protocol};

pub(super) async fn update_worker_snapshots(
    shared: &Arc<Shared>,
    workers: Vec<WorkerSnapshot>,
    runtime_protocol: u16,
) {
    let workers: Vec<_> = workers
        .into_iter()
        .filter(|worker| {
            interrupted_reload::named(shared, worker);
            shared
                .hub
                .matches_runtime_agent(&worker.session_id, worker.agent_no)
        })
        .collect();
    shared.inventory_seen.store(false, Ordering::Release);
    let ids: HashSet<_> = workers
        .iter()
        .map(|worker| worker.session_id.clone())
        .collect();
    shared
        .pending_inventory
        .lock()
        .retain(|id, _| ids.contains(id));
    native_admission::retain_awaiting_evidence(shared, &ids);
    snapshot::observe_reset_welcome_termination(shared, &workers);
    merge_worker_snapshots_with_protocol(shared, workers, runtime_protocol).await;
    shared.workers.lock().retain(|id, _| ids.contains(id));
    snapshot::retain_crashed_sightings_after_welcome(shared, &ids);
    snapshot::retain_departing_cleanup_after_welcome(shared, &ids);
    snapshot::reconcile_recoverable_live_workers(shared);
}

/// Remember that the Machine still has the worker of a cleared conversation, or
/// that it has another one.
pub(super) fn note_cleared_worker(shared: &Shared, worker: &WorkerSnapshot, current: bool) {
    let replaced = shared
        .workers
        .lock()
        .get(&worker.session_id)
        .is_some_and(|cached| cached.worker_epoch != worker.worker_epoch);
    let mut cleared = shared.cleared_workers.lock();
    if !current && !replaced && shared.hub.needs_new_worker(worker) {
        cleared.insert(worker.session_id.clone());
    } else {
        cleared.remove(&worker.session_id);
    }
}

/// Never wait on cold history inside the transport pump. The pending map
/// contains the latest inventory observation, and the hydration task only
/// admits the tail; projection is serialized by the pump.
pub(super) fn defer_or_skip_snapshot(
    shared: &Arc<Shared>,
    worker: &WorkerSnapshot,
    protocol: u16,
    welcome: bool,
) -> bool {
    interrupted_reload::named(shared, worker);
    let _projection = shared.hub.runtime_projection_guard();
    if !shared
        .hub
        .matches_runtime_agent(&worker.session_id, worker.agent_no)
    {
        return true;
    }
    if !worker.has_connected_owner()
        && matches!(worker.state, WorkerState::Exited | WorkerState::Crashed)
        && !worker.owns_in_flight_turn()
        && worker.uncertain_effect.is_none()
        // Its pause ends or tells a loss by what the Machine says of the worker.
        && !shared.hub.output_is_paused(&worker.session_id)
        && shared
            .hub
            .cold_terminal_matches(worker, worker_status(worker.state))
    {
        shared.pending_inventory.lock().remove(&worker.session_id);
        snapshot::observe_departing_cleanup_snapshot(shared, worker);
        snapshot::observe_crashed_sighting(shared, worker);
        shared.workers.lock().remove(&worker.session_id);
        return true;
    }
    if !shared.hub.session_is_cold(&worker.session_id) {
        return false;
    }
    let id = worker.session_id.clone();
    shared
        .pending_inventory
        .lock()
        .insert(id.clone(), (worker.clone(), protocol, welcome));
    start_tail_read(
        shared,
        &id,
        if welcome {
            "machine_inventory"
        } else {
            "machine_snapshot"
        },
    );

    true
}

/// A pending read owns no snapshot authority. The pump retains the latest
/// observation and serializes all projections after the tail is admitted.
pub(super) fn command_admitted(shared: &Arc<Shared>, id: &str) -> bool {
    if shared.pending_inventory.lock().contains_key(id)
        || shared.pending_worker_events.lock().contains_key(id)
    {
        return false;
    }
    if shared.hub.output_is_held(id) || shared.hub.is_left_out(id) {
        return false;
    }
    if shared.hub.session_is_cold(id) {
        start_tail_read(shared, id, "runtime_command");
        return false;
    }
    true
}

fn start_tail_read(shared: &Arc<Shared>, id: &str, reason: &'static str) {
    if !shared.pending_tail_reads.lock().insert(id.to_owned()) {
        return;
    }
    let shared = Arc::clone(shared);
    let id = id.to_owned();
    tokio::spawn(async move {
        loop {
            if shared.shutdown.load(Ordering::Acquire)
                || (!shared.pending_inventory.lock().contains_key(&id)
                    && !shared.pending_worker_events.lock().contains_key(&id)
                    && !shared
                        .pending
                        .lock()
                        .iter_with_versions()
                        .any(|(_, _, command)| command.session_id() == Some(id.as_str())))
            {
                break;
            }
            match shared.hub.ensure_resident(&id, reason).await {
                Ok(_) => break,
                Err(error) => {
                    tracing::warn!(%error, session = %id, "worker inventory hydration unavailable; retrying independently");
                    let held = shared.hub.history_unavailable(&id).is_some();
                    let pause = if held { 10 } else { 2 };
                    tokio::time::sleep(Duration::from_secs(pause)).await;
                }
            }
        }
        shared.pending_tail_reads.lock().remove(&id);
        let _ = shared.notify.send(());
    });
}

/// Queue only cold-session events and leave them unacknowledged. The bounded
/// buffer avoids retaining unlimited events while a durable source is down;
/// on overflow transport reconnects and the Machine replays the unacked rows.
pub(super) fn defer_worker_event(
    shared: &Arc<Shared>,
    frame: Frame,
) -> anyhow::Result<Option<Frame>> {
    let Frame::WorkerEvent {
        agent_no,
        session_id,
        worker_epoch,
        runtime_seq,
        ..
    } = &frame
    else {
        return Ok(Some(frame));
    };
    if foreign_session(shared, session_id) {
        return Ok(Some(frame));
    }
    if !shared.hub.matches_runtime_agent(session_id, *agent_no) {
        return Ok(None);
    }
    shared.interrupted_reloads.quiet.heard(session_id);
    // Neither kept nor acknowledged: the worker has them for the next start.
    if shared.hub.output_is_held(session_id) {
        return Ok(None);
    }
    // A replay of an already consumed event needs only its ACK, not history.
    if shared
        .highwaters
        .lock()
        .get(&(session_id.clone(), worker_epoch.clone()))
        .is_some_and(|seen| *runtime_seq <= seen)
    {
        return Ok(Some(frame));
    }
    // It is requested again later, without a new connection for all sessions.
    if shared.hub.session_is_cold(session_id)
        && shared
            .hub
            .leave_output(session_id, worker_epoch, *runtime_seq)
    {
        return Ok(None);
    }
    let id = session_id.clone();
    if !shared.hub.session_is_cold(&id)
        && !shared.pending_inventory.lock().contains_key(&id)
        && !shared.pending_worker_events.lock().contains_key(&id)
    {
        return Ok(Some(frame));
    }
    if withhold_events(shared, &id) {
        note_withheld(shared, &frame);
        return Ok(None);
    }
    let mut events = shared.pending_worker_events.lock();
    anyhow::ensure!(
        events
            .values()
            .map(std::collections::VecDeque::len)
            .sum::<usize>()
            < 256,
        "cold admission event buffer full; reconnect to replay unacknowledged events"
    );
    let bytes = serde_json::to_vec(&frame)?.len();
    let buffered: usize = events.values().flatten().map(|(_, bytes)| *bytes).sum();
    anyhow::ensure!(
        buffered.saturating_add(bytes) <= 8 * 1024 * 1024,
        "cold admission event byte budget exhausted; reconnect to replay"
    );
    events
        .entry(id.clone())
        .or_default()
        .push_back((frame, bytes));
    drop(events);
    start_tail_read(shared, &id, "worker_event");
    Ok(None)
}

/// Whether the session's history cannot be read. Its events are then neither
/// kept nor acknowledged: the Machine has them, and a full buffer would make it
/// reconnect again and again, with every other session.
fn withhold_events(shared: &Shared, id: &str) -> bool {
    if shared.hub.history_unavailable(id).is_none() || !shared.hub.session_is_cold(id) {
        return false;
    }
    let kept = shared.pending_worker_events.lock().remove(id);
    for (frame, _) in kept.into_iter().flatten() {
        note_withheld(shared, &frame);
    }
    true
}

/// No later event may be taken, and so acknowledge this one, before the Machine
/// sends it again.
fn note_withheld(shared: &Shared, frame: &Frame) {
    if let Frame::WorkerEvent {
        session_id,
        worker_epoch,
        runtime_seq,
        ..
    } = frame
    {
        let key = (session_id.clone(), worker_epoch.clone());
        highwaters::record_unresolved_floor(shared, key, *runtime_seq);
        shared.withheld_events.lock().insert(session_id.clone());
    }
}

/// Have the Machine send the withheld events of a session that can be read
/// again. It does so when it connects.
fn replay_withheld(shared: &Shared) -> anyhow::Result<()> {
    let withheld = shared.withheld_events.lock();
    let back = withheld.iter().find(|id| !shared.hub.session_is_cold(id));
    if let Some(id) = back {
        anyhow::bail!("the history of {id} is available again; reconnecting for its events");
    }
    Ok(())
}

pub(super) async fn merge_worker_snapshots_with_protocol(
    shared: &Arc<Shared>,
    workers: Vec<WorkerSnapshot>,
    runtime_protocol: u16,
) {
    let running: HashSet<_> = (workers.iter())
        .filter(|worker| !matches!(worker.state, WorkerState::Exited | WorkerState::Crashed))
        .map(|worker| worker.session_id.clone())
        .collect();
    shared.inventory_seen.store(false, Ordering::Release);
    for worker in workers {
        if shared.shutdown.load(Ordering::Acquire) {
            return;
        }
        if foreign_session(shared, &worker.session_id) {
            reject_foreign_frame(shared, &worker.session_id, "worker inventory");
            continue;
        }
        if defer_or_skip_snapshot(shared, &worker, runtime_protocol, true) {
            continue;
        }
        project_welcome_snapshot(shared, &worker, runtime_protocol).await;
        shared.pending_inventory.lock().remove(&worker.session_id);
    }
    for session in shared.hub.session_list() {
        if !running.contains(&session.id) && !foreign_session(shared, &session.id) {
            super::prompt_tracking::worker_left(shared, &session.id);
        }
    }
    shared.inventory_seen.store(true, Ordering::Release);
}

async fn project_welcome_snapshot(shared: &Arc<Shared>, worker: &WorkerSnapshot, protocol: u16) {
    if shared.hub.agent_advance_reserved(&worker.session_id) {
        return;
    }
    let gate = shared.hub.agent_advance_gate(&worker.session_id);
    let _agent = gate.lock().await;
    if !shared
        .hub
        .matches_runtime_agent(&worker.session_id, worker.agent_no)
    {
        return;
    }
    if shared.resetting.lock().contains(&worker.session_id) {
        snapshot::record_welcome_draining_crashed_epoch(shared, worker);
        return;
    }
    snapshot::observe_departing_cleanup_snapshot(shared, worker);
    snapshot::observe_crashed_sighting(shared, worker);
    let mut projected = false;
    native_admission::snapshot(shared, worker, || {
        projected = project_snapshot_with_protocol(shared, worker, protocol);
    })
    .await;
    if projected {
        let installed = shared.workers.lock().get(&worker.session_id).cloned();
        if let Some(installed) = installed {
            notice_recovery::retire_superseded_prompts_for_snapshot(shared, &installed);
        }
    }
}

fn discard_rejected_snapshot(shared: &Shared, worker: &WorkerSnapshot) {
    let mut pending = shared.pending_inventory.lock();
    if pending
        .get(&worker.session_id)
        .is_some_and(|(queued, _, _)| queued == worker)
    {
        pending.remove(&worker.session_id);
    }
}

pub(super) async fn project_standalone_snapshot(
    shared: &Arc<Shared>,
    worker: &WorkerSnapshot,
) -> anyhow::Result<()> {
    if shared.hub.agent_advance_reserved(&worker.session_id) {
        discard_rejected_snapshot(shared, worker);
        return Ok(());
    }
    let gate = shared.hub.agent_advance_gate(&worker.session_id);
    let _agent = gate.lock().await;
    if !shared
        .hub
        .matches_runtime_agent(&worker.session_id, worker.agent_no)
    {
        discard_rejected_snapshot(shared, worker);
        return Ok(());
    }
    snapshot::observe_frame_snapshot(shared, worker);
    let mut projected = false;
    native_admission::snapshot(shared, worker, || {
        let session_id = &worker.session_id;
        if shared.resetting.lock().contains(session_id) {
            if let Some((replaced, pending)) = shared.reset_replacements.lock().get_mut(session_id)
                && worker.worker_epoch != *replaced
                && !worker.worker_epoch.starts_with("broker-")
                && !matches!(worker.state, WorkerState::Exited | WorkerState::Crashed)
            {
                *pending = Some(worker.clone());
            }
            return;
        }
        projected = project_snapshot(shared, worker);
    })
    .await;
    if projected {
        worker_tasks::record_exit_snapshot(shared, worker).await?;
        notice_recovery::retire_superseded_prompts_for_snapshot(shared, worker);
    }
    shared.pending_inventory.lock().remove(&worker.session_id);
    Ok(())
}

pub(super) async fn drain_admitted_inventory(shared: &Arc<Shared>) -> anyhow::Result<()> {
    let ready: Vec<_> = shared
        .pending_inventory
        .lock()
        .values()
        .filter(|(worker, _, _)| !shared.hub.session_is_cold(&worker.session_id))
        .cloned()
        .collect();
    for (worker, protocol, welcome) in ready {
        if welcome {
            project_welcome_snapshot(shared, &worker, protocol).await;
            shared.pending_inventory.lock().remove(&worker.session_id);
        } else {
            project_standalone_snapshot(shared, &worker).await?;
        }
    }
    Ok(())
}

pub(super) async fn drain_ready_ingress<W: tokio::io::AsyncWrite + Unpin + Send>(
    shared: &Arc<Shared>,
    writer: &mut W,
) -> anyhow::Result<()> {
    replay_withheld(shared)?;
    native_admission::retry_awaiting_evidence(shared);
    drain_admitted_inventory(shared).await?;
    let ids: Vec<_> = shared
        .pending_worker_events
        .lock()
        .keys()
        .cloned()
        .collect();
    for id in ids {
        if withhold_events(shared, &id) {
            continue;
        }
        if shared.hub.session_is_cold(&id) || shared.pending_inventory.lock().contains_key(&id) {
            start_tail_read(shared, &id, "worker_event");
            continue;
        }
        let frames = shared
            .pending_worker_events
            .lock()
            .get_mut(&id)
            .map_or_default(std::mem::take);
        for (frame, _) in frames {
            let Frame::WorkerEvent {
                agent_no,
                session_id,
                worker_epoch,
                runtime_seq,
                event,
                diagnostics,
            } = frame
            else {
                continue;
            };
            highwaters::handle_worker_event(
                shared,
                session_id,
                agent_no,
                worker_epoch,
                runtime_seq,
                event,
                diagnostics,
                writer,
            )
            .await?;
        }
        shared.pending_worker_events.lock().remove(&id);
    }
    // A task exiting simultaneously with a new observation must not strand
    // the replacement pending entry.
    let pending: Vec<_> = shared.pending_inventory.lock().keys().cloned().collect();
    for id in pending {
        if shared.hub.session_is_cold(&id) {
            start_tail_read(shared, &id, "machine_inventory");
        }
    }
    Ok(())
}

pub(super) async fn process_buffered(
    shared: &Arc<Shared>,
    writer: &mut tokio::net::unix::OwnedWriteHalf,
    buffered: Vec<Frame>,
) -> anyhow::Result<()> {
    use super::pump_observation::{frame_phase, observe_phase};
    let pump = &shared.pump_observation;
    for frame in buffered {
        if shared.shutdown.load(Ordering::Acquire) {
            return Ok(());
        }
        observe_phase!(
            pump,
            "drain_ready_ingress",
            drain_ready_ingress(shared, writer)
        )?;
        observe_phase!(
            pump,
            frame_phase(&frame),
            super::handle_frame(shared, frame, writer)
        )?;
    }
    Ok(())
}
