//! What a child session does not take from outside. Whoever started it drives it.
use super::{AppState, Inbound, command_session_id, settled_pause};
use crate::core::MANAGED_CALL_CMID_PREFIX;
use crate::prompt_origin::RequestCaller;

const DRIVEN: &str =
    "Orchestrated child sessions do not accept direct external prompts or lifecycle mutations.";
const OF_A_CALL: &str = "This message belongs to a call. Stop the call to remove it.";

/// Why `cmd` is refused.
pub(super) fn refusal(
    state: &AppState,
    caller: &RequestCaller,
    cmd: &Inbound,
) -> Option<&'static str> {
    let session = command_session_id(cmd)?;
    if removes_a_call(state, &session, cmd) {
        return Some(OF_A_CALL);
    }
    let driven = is_blocked(cmd)
        && (state.hub.is_orchestrated_child(&session) || goes_to_child(state, cmd))
        && !settled_pause::settles_by_person(state, caller, cmd);
    driven.then_some(DRIVEN)
}

/// Commands that are rejected at the client-command gateway when targeting an
/// orchestrated child session (Stage 2 Tier B subagent or Stage 3 Swarm worker).
const fn is_blocked(cmd: &Inbound) -> bool {
    matches!(
        cmd,
        Inbound::Prompt { .. }
            | Inbound::Submit { .. }
            | Inbound::RetryTurn { .. }
            | Inbound::ResumeTurn { .. }
            | Inbound::SetConfigOption { .. }
            | Inbound::ResetSession { .. }
            | Inbound::ActivateDraft { .. }
            | Inbound::ActivateAllDrafts { .. }
            | Inbound::RequestSendQueued { .. }
            | Inbound::ForcePushQueued { .. }
            | Inbound::AddDraft { .. }
            | Inbound::EditDraft { .. }
            | Inbound::RemoveDraft { .. }
            | Inbound::ScheduleDraft { .. }
            | Inbound::UnscheduleDraft { .. }
            | Inbound::MoveDraft { .. }
            | Inbound::ReorderDrafts { .. }
            | Inbound::EditQueued { .. }
            | Inbound::RemoveQueued { .. }
            | Inbound::QueuedToDraft { .. }
            | Inbound::ReorderQueue { .. }
            | Inbound::ClearQueue { .. }
            | Inbound::ClearDrafts { .. }
            | Inbound::SetPaused { .. }
    )
}

/// A draft that is moved to such a session is as good as one added there.
fn goes_to_child(state: &AppState, cmd: &Inbound) -> bool {
    matches!(cmd, Inbound::MoveDraft { to_session, .. } if state.hub.is_orchestrated_child(to_session))
}

/// The runner of the call would put its prompt back, as after a restart.
fn removes_a_call(state: &AppState, session: &str, cmd: &Inbound) -> bool {
    let Inbound::RemoveQueued { id, .. } = cmd else {
        return false;
    };
    let rows = state.hub.queue_and_drafts(session, |_| true);
    rows.is_some_and(|(queue, _)| {
        queue.iter().any(|row| {
            let cmid = row.cmid.as_deref();
            row.id == *id && cmid.is_some_and(|it| it.starts_with(MANAGED_CALL_CMID_PREFIX))
        })
    })
}
