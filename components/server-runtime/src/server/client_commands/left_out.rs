//! The answer to a command for a session that the start left out.

use super::*;

/// The Hub does not show this session. It may be left out instead of gone.
pub(super) fn refuse_unknown(hub: &Hub, session: &str, cmid: &str) {
    let (outcome, reason) = match hub.left_out_reason(session) {
        Some(reason) => (CommandOutcome::Rejected, reason),
        None => (
            CommandOutcome::NotFound,
            "this session no longer exists".to_owned(),
        ),
    };
    hub.command_result(session, cmid, outcome, &reason);
}

/// Answer the command with the reason, if nobody may do it now.
pub(super) fn refuse(
    state: &AppState,
    cmd: &Inbound,
    session: &Option<String>,
    authored_cmid: &Option<String>,
) -> bool {
    let Some(reason) = refused_left_out(&state.hub, cmd, session.as_deref()) else {
        return false;
    };
    if let (Some(sid), Some(cmid)) = (session, authored_cmid) {
        state
            .hub
            .command_result(sid, cmid, CommandOutcome::Rejected, &reason);
    } else {
        state.hub.broadcast_error(session.clone(), reason);
    }
    true
}

/// Why nobody may do this to a session that the start left out. To open one only
/// shows it.
fn refused_left_out(hub: &Hub, cmd: &Inbound, session: Option<&str>) -> Option<String> {
    match (cmd, session) {
        (Inbound::OpenSession { .. }, _) => None,
        (Inbound::MoveDraft { to_session, .. }, Some(from)) => hub
            .left_out_reason(from)
            .or_else(|| hub.left_out_reason(to_session)),
        (_, Some(session)) => hub.left_out_reason(session),
        (
            Inbound::NewSession { .. }
            | Inbound::TrashItems { .. }
            | Inbound::RestoreItems { .. }
            | Inbound::PurgeItems { .. },
            None,
        ) => hub.every_session_held(),
        (_, None) => None,
    }
}
