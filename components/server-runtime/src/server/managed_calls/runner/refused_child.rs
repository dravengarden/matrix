//! The child of a call that ended before its prompt ran.
use super::{Conversation, Record, Request, Status};
use crate::server::AppState;

const RELEASED: &str = "stopped: its call ended before the worker was ready";

/// Stop a child whose call was refused before its prompt ran. A fresh child
/// has no other owner and is deleted; a continued conversation is only
/// hibernated, because deleting it would tombstone the retained transcript.
pub(super) fn release_refused_child(state: &AppState, record: &Record, request: &Request) {
    let child = record.child_session_id.as_str();
    if matches!(request.conversation, Conversation::Continue { .. }) {
        let _ = state.supervisor.hibernate_session(child);
        return;
    }
    let before = state.hub.status_revision(child);
    state.supervisor.delete_session(child);
    // The Machine reports nothing more about a worker it was told to delete.
    // Without this the child stays "starting" for good, and the cleanup of
    // finished children passes over it. A crash keeps its own reason.
    if matches!(before, Some((Status::Starting, _))) {
        state
            .hub
            .set_status_if_revision(child, before, Status::Exited, Some(RELEASED.to_owned()));
    }
}

#[cfg(test)]
mod tests;
