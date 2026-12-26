//! What only a person may do while the prompts of a session may already have been
//! sent.
use super::*;
use crate::core::PAUSE_NEEDS_A_PERSON;
use crate::prompt_origin::RequestCaller;

/// Ends the pause, sends past it, or takes a row to where nothing holds it.
fn passes(cmd: &Inbound) -> bool {
    matches!(
        cmd,
        Inbound::SetPaused { paused: false, .. }
            | Inbound::RequestSendQueued { .. }
            | Inbound::ForcePushQueued { .. }
            | Inbound::Submit { force: true, .. }
            | Inbound::RetryTurn { .. }
            | Inbound::MoveDraft { .. }
    )
}

/// What a child session takes from a person: nobody else can end this pause, and
/// before that they may remove what the agent already got.
pub fn settles_by_person(state: &AppState, caller: &RequestCaller, cmd: &Inbound) -> bool {
    let settles = matches!(
        cmd,
        Inbound::SetPaused { paused: false, .. } | Inbound::RemoveQueued { .. }
    );
    settles
        && caller.is_person()
        && command_session_id(cmd).is_some_and(|id| state.hub.waits_for_person(&id))
}

pub fn refuses(state: &AppState, caller: &RequestCaller, cmd: &Inbound) -> bool {
    passes(cmd) && command_session_id(cmd).is_some_and(|id| state.hub.needs_person(&id, caller))
}

/// The same for a command that is not read yet.
pub fn refuses_value(state: &AppState, caller: &RequestCaller, cmd: &serde_json::Value) -> bool {
    serde_json::from_value(cmd.clone()).is_ok_and(|cmd| refuses(state, caller, &cmd))
}

pub(super) fn refuse(
    state: &AppState,
    caller: &RequestCaller,
    cmd: &Inbound,
    session: Option<&str>,
    cmid: Option<&str>,
) -> bool {
    let hub = &state.hub;
    // After a restore the release comes first, also for a person.
    let restored = matches!(cmd, Inbound::SetPaused { paused: false, .. })
        && session.is_some_and(|id| hub.held_after_restore(id));
    let Some(session) = session.filter(|_| restored || refuses(state, caller, cmd)) else {
        return false;
    };
    let why = if restored {
        crate::server::send_delivery::RESTORED
    } else {
        PAUSE_NEEDS_A_PERSON
    };
    if let Some(cmid) = cmid {
        hub.command_result(session, cmid, CommandOutcome::Rejected, why);
    }
    hub.broadcast_error(Some(session.to_owned()), why.to_owned());
    true
}
