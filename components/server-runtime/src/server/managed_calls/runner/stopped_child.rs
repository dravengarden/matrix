//! The child of a running call crashed or was interrupted.
use super::{CallError, POLL, Record, State, Step, advance, configuration, result_value};
use crate::core::ManagedTurn;
use crate::server::AppState;
use crate::server::startup_tasks::cut_off_may_be_withdrawn;
use crate::store::Store;

/// End the call. If a restart is said to have cut the turn off, only once its
/// worker had the time to report the end after all. A call that is being
/// stopped does not wait for that.
pub(super) async fn fail_call(
    state: &AppState,
    store: &Store,
    record: &Record,
    turn: &ManagedTurn,
) -> Step {
    let child = record.child_session_id.as_str();
    let stopping = record.state == State::Stopping;
    if !stopping && cut_off_may_be_withdrawn(state, child) {
        return Step::Wait(POLL);
    }
    let detail = state.hub.latest_crash_detail(child);
    let partial = result_value(&turn.final_text, "crashed", None);
    advance(state, store, record, move |next| {
        next.result = Some(partial);
        if stopping {
            next.state = State::Cancelled;
        } else {
            next.state = State::Failed;
            let code =
                configuration::admission_failure(detail.as_deref()).unwrap_or("child_crashed");
            next.error = Some(CallError::new(code, detail));
        }
    })
    .await;
    Step::Again
}

#[cfg(test)]
mod tests;
