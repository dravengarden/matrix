//! What a turn still reports after its account was disabled or revoked: recorded,
//! until the turn ends or its worker is gone. Only the turn that was running then, by
//! session, worker epoch and turn ID. It needs no credential, so it also comes in
//! after a revocation is complete. Nothing is admitted here that could be sent.
use super::{
    Arc, AtomicBool, EventAdmission, Ordering, PortableCall, RuntimeEvent, Shared, WorkerSnapshot,
    WorkerState, account_admission, current_launch, is_retryable_native_store_error, matches,
};
use crate::core::OffTurn;
use crate::store::provider_accounts::portable::Use;

const fn is_gone(state: WorkerState) -> bool {
    std::matches!(state, WorkerState::Exited | WorkerState::Crashed)
}

fn leaves(worker: &WorkerSnapshot, event: Option<&RuntimeEvent>) -> bool {
    match event {
        None => is_gone(worker.state),
        Some(RuntimeEvent::Status { state, .. }) => is_gone(*state),
        Some(_) => false,
    }
}

/// The turn that this belongs to, if it was running when the account was switched
/// off: no other can have begun since, because nothing is sent.
fn running(
    shared: &Shared,
    worker: &WorkerSnapshot,
    event: Option<&RuntimeEvent>,
) -> Option<OffTurn> {
    let (hub, id) = (&shared.hub, worker.session_id.as_str());
    let leaves = leaves(worker, event);
    if !hub.has_open_turn(id, event.is_none() && !leaves) {
        return None;
    }
    let sent = |turn: &str| shared.in_flight_prompts.lock().is_sent(id, turn);
    let current = worker.current_turn_id.clone();
    let turn_id = match event {
        Some(RuntimeEvent::TurnStarted { turn_id, .. }) => {
            sent(turn_id).then(|| turn_id.clone())?.into()
        }
        Some(RuntimeEvent::TurnEnded { turn_id, .. }) => {
            let its = current.as_ref() == Some(turn_id) || current.is_none() && sent(turn_id);
            its.then(|| turn_id.clone())?.into()
        }
        // These answer a command, and are settled without the account.
        Some(RuntimeEvent::UndeliveredPrompt { .. } | RuntimeEvent::CommandRejected { .. }) => {
            return None;
        }
        // Its prompt is there, and it says so next.
        _ => current.or_else(|| shared.in_flight_prompts.lock().sent_turn(id)),
    };
    if turn_id.is_none() && !leaves {
        return None;
    }
    let same = |known: Option<String>| match (known, &turn_id) {
        (Some(known), Some(turn)) => known == *turn,
        _ => true,
    };
    if !same(hub.active_turn(id)) {
        return None;
    }
    if let Some(known) = hub.off_turn(id)
        && (known.worker_epoch != worker.worker_epoch || !same(known.turn_id))
    {
        return None;
    }
    Some(OffTurn {
        worker_epoch: worker.worker_epoch.clone(),
        turn_id,
    })
}

/// Under the account's admission. If that refuses it for good, it may still belong to
/// a turn that ran when the account was switched off.
pub(super) async fn snapshot_admission(
    shared: &Shared,
    worker: &WorkerSnapshot,
    event: Option<&RuntimeEvent>,
    call: PortableCall,
    project: impl FnOnce() + Send,
) -> EventAdmission {
    let mut project = Some(project);
    let outcome = account_admission(shared, worker, call, || {
        shared.hub.forget_off_turn(&worker.session_id);
        if let Some(project) = project.take() {
            project();
        }
    })
    .await;
    match project {
        Some(project) if outcome == EventAdmission::DefinitiveDiscard => {
            Box::pin(admit(shared, worker, event, call, project)).await
        }
        _ => outcome,
    }
}

async fn admit(
    shared: &Shared,
    worker: &WorkerSnapshot,
    event: Option<&RuntimeEvent>,
    call: PortableCall,
    project: impl FnOnce() + Send,
) -> EventAdmission {
    let refused = EventAdmission::DefinitiveDiscard;
    if running(shared, worker, event).is_none() {
        return refused;
    }
    let meta = shared.hub.session_info(&worker.session_id);
    let (Some(meta), Some(launch)) = (meta.map(|info| info.meta), worker.launch.as_ref()) else {
        return refused;
    };
    let native = shared.native_store.lock().clone();
    let (Some((machine, store)), Some(owner)) = (native, meta.owner_user_id.as_deref()) else {
        return refused;
    };
    if meta.provider_account_id.is_default() || !matches(&meta, launch) {
        return refused;
    }
    let disconnected = Arc::new(AtomicBool::new(false));
    let record = || async {
        let fenced = shared.projection_fence.lock();
        if *fenced || shared.shutdown.load(Ordering::Acquire) {
            disconnected.store(true, Ordering::Release);
            anyhow::bail!("runtime_disconnected");
        }
        // It may have ended while this waited for the account.
        let turn = running(shared, worker, event)
            .filter(|_| current_launch(shared, &meta, &machine, launch));
        let Some(turn) = turn else {
            anyhow::bail!("turn_is_over");
        };
        if !std::matches!(
            call,
            PortableCall::EventProjection | PortableCall::WorkerSnapshot
        ) {
            project();
            return Ok(());
        }
        let (hub, id) = (&shared.hub, worker.session_id.as_str());
        hub.keep_off_turn(id, turn);
        let leaves = leaves(worker, event);
        if leaves {
            hub.stop_for_account(id);
        }
        project();
        if leaves {
            // How the worker ended is in the transcript.
            if hub.status(id) != Some(crate::core::Status::Interrupted) {
                hub.stop_for_account(id);
            }
            hub.end_turn(id, None, false);
        }
        if leaves || std::matches!(event, Some(RuntimeEvent::TurnEnded { .. })) {
            hub.forget_off_turn(id);
        }
        Ok(())
    };
    let account = &meta.provider_account_id;
    let done = store
        .with_portable_account(owner, account, Use::Off(&meta), call, |_| true, record)
        .await;
    match done {
        Ok(()) => EventAdmission::Admitted,
        Err(_) if disconnected.load(Ordering::Acquire) => EventAdmission::Disconnected,
        Err(error) if is_retryable_native_store_error(&error) => EventAdmission::Retryable {
            transient_store: true,
        },
        Err(_) => refused,
    }
}

/// An event that belongs to no turn.
#[cfg(any(test, feature = "test-support"))]
pub(in crate::remote_runtime) async fn event_for_test(
    shared: &Shared,
    worker: &WorkerSnapshot,
    epoch: &str,
    project: impl FnOnce() + Send,
) -> bool {
    let (id, call) = (&worker.session_id, PortableCall::Other);
    let event = RuntimeEvent::Ready {
        agent_session_id: None,
    };
    super::event(shared, id, epoch, &event, call, project).await == EventAdmission::Admitted
}
