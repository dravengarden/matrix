//! A prompt that an earlier Controller recorded as handed over, without any
//! trace in the child since. It may have stopped before it sent the prompt or
//! after, so the prompt never goes out again. Once nobody can still have it, its
//! call ends.
use super::{Place, Record, Step, actor_child, advance, fail};
use crate::server::AppState;
use crate::server::startup_tasks::{
    RUNTIME_RECONCILIATION_MACHINE_ABSENCE_LIMIT, runtime_machine_settled,
};
use crate::store::Store;
use std::time::Duration;
use tokio::time::Instant;

const LOOK_AGAIN: Duration = Duration::from_secs(5);

/// What one runner remembers of the call that it follows.
pub(super) struct Follow {
    since: Instant,
    /// Since when nothing shows where the prompt is.
    missing: Option<Instant>,
    /// Its transcript could not be read; logged once.
    unreadable: bool,
}

impl Default for Follow {
    fn default() -> Self {
        Self {
            since: Instant::now(),
            missing: None,
            unreadable: false,
        }
    }
}

/// `None`: the prompt did not leave, or this Controller has it.
pub(super) async fn settle(
    state: &AppState,
    store: &Store,
    record: &Record,
    place: Place,
    follow: &mut Follow,
) -> Option<Step> {
    let child = record.child_session_id.as_str();
    let cmid = actor_child::cmid(&record.call_id);
    // An actor keeps the prompt that it could not confirm, so only an echo is
    // news of it.
    let missing = || match place {
        Place::Unconfirmed => actor_child::shown(state, record).is_none(),
        _ => state.hub.has_no_trace_of(child, &cmid),
    };
    if !missing() {
        follow.missing = None;
        return (place == Place::Unconfirmed).then_some(Step::Wait(LOOK_AGAIN));
    }
    if place != Place::Unconfirmed {
        // The memory of the Hub may lack the record of an earlier Controller.
        match store.prompt_dispatch(child, &cmid).await {
            Ok(Some(_)) => {}
            Ok(None) => return None,
            Err(error) => return Some(unreadable(child, follow, &error)),
        }
    }
    if may_have_it(state, child, follow.since) {
        follow.missing = None;
        return Some(Step::Wait(LOOK_AGAIN));
    }
    match store.prompt_turn_evidence(child, &cmid).await {
        Ok(None) => {}
        Ok(Some(_)) => return Some(Step::Wait(LOOK_AGAIN)),
        Err(error) => return Some(unreadable(child, follow, &error)),
    }
    // A prompt on its way back to the queue shows up again, and the worker may
    // have spoken while the transcript was read.
    let since = *follow.missing.get_or_insert_with(Instant::now);
    if since.elapsed() < LOOK_AGAIN || !missing() || may_have_it(state, child, follow.since) {
        return Some(Step::Wait(LOOK_AGAIN));
    }
    let detail = "Matrix restarted while it handed the prompt to the child. Whether the prompt \
         arrived is not known, so it was not sent again.";
    let ended = fail("prompt_unconfirmed", Some(detail.into()));
    advance(state, store, record, ended).await;
    Some(Step::Again)
}

fn unreadable(child: &str, follow: &mut Follow, error: &anyhow::Error) -> Step {
    if !std::mem::replace(&mut follow.unreadable, true) {
        tracing::warn!(
            child,
            error = format!("{error:#}"),
            "the prompt of a call waits for the transcript of its child"
        );
    }
    Step::Wait(LOOK_AGAIN)
}

/// Whether a worker can still show that it has the prompt.
fn may_have_it(state: &AppState, child: &str, since: Instant) -> bool {
    let absent = since.elapsed() >= RUNTIME_RECONCILIATION_MACHINE_ABSENCE_LIMIT;
    worker_may_have_prompt(state, child, absent)
}

/// Whether a worker of `session` can still show that it has a prompt.
/// `absent`: its Machine was given up, if it is not connected.
pub(in crate::server::managed_calls) fn worker_may_have_prompt(
    state: &AppState,
    session: &str,
    absent: bool,
) -> bool {
    use crate::runtime_wire::WorkerState;
    let Some(machine) = state
        .hub
        .session_info(session)
        .map(|info| info.meta.machine_id)
    else {
        return true;
    };
    if state.hub.session_runtime_reconciliation_pending(session)
        || !runtime_machine_settled(
            &state.machine_control,
            &state.runtime_router,
            &machine,
            absent,
        )
    {
        return true;
    }
    let runtime = state.runtime_router.runtime(&machine);
    runtime
        .filter(|runtime| runtime.connected())
        .and_then(|runtime| runtime.worker_snapshot(session))
        .is_some_and(|worker| {
            worker.crashed_drain_active
                || (!matches!(worker.state, WorkerState::Exited | WorkerState::Crashed)
                    && (worker.state == WorkerState::Starting
                        || worker.pending_prompt_count > 0
                        || worker.current_turn_id.is_some()))
        })
}

#[cfg(test)]
pub(in crate::server::managed_calls) mod tests;
