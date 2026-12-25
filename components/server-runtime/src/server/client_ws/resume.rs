//! What a person's resume of a paused queue means beyond the queue itself.

use crate::prompt_origin::RequestCaller;
use crate::server::AppState;

/// A person who resumes the queue wants the session to go on, so an earlier
/// stop is over. A pause, or a resume by a program, ends no stop.
pub(in crate::server) fn end_stop_on_resume(
    state: &AppState,
    caller: &RequestCaller,
    session_id: &str,
    paused: bool,
) {
    if !paused && caller.is_person() {
        state.hub.end_stop(session_id);
    }
}

/// Only a person ends the pause of a session whose prompts may already have been
/// sent.
pub(super) fn set_paused(state: &AppState, caller: &RequestCaller, session: &str, paused: bool) {
    end_stop_on_resume(state, caller, session, paused);
    if !paused && caller.is_person() {
        state.hub.resume_for_person(session);
    } else {
        state.hub.set_paused(session, paused);
    }
}
