//! A client's retry of the last turn.
use super::*;
use crate::prompt_origin::{DeliveryOrigin, RequestCaller};

/// Prepare a worker for the retry. If a program retries a prompt that nobody
/// asked for, the dispatcher does it, once the retry is not refused. A retry
/// by a program that finds nothing to send starts no worker either.
pub(super) fn prepare(
    state: &AppState,
    caller: &RequestCaller,
    session_id: &str,
    original: Option<&(String, DeliveryOrigin)>,
) -> Result<(), String> {
    if !(state.hub).retry_decides_first(session_id, caller, original) {
        state.supervisor.prepare_session(session_id)?;
    }
    Ok(())
}

/// Retry the last prompt using its proven original dispatch origin (if
/// recorded) and the retrying caller as trigger.
pub fn retry_turn_command(
    state: &Arc<AppState>,
    caller: &RequestCaller,
    session_id: &str,
    resolved_original: Option<(String, DeliveryOrigin)>,
) -> Result<(), String> {
    if crate::server::colocated_preparation::pending(&state.hub, session_id).is_some() {
        crate::server::colocated_preparation::retry_admitted(state, session_id);
        return Ok(());
    }
    prepare(state, caller, session_id, resolved_original.as_ref())?;
    state.hub.retry_turn(session_id, caller, resolved_original);
    if caller.is_person() {
        state.hub.lift_automatic_hold(session_id);
    }
    Ok(())
}
