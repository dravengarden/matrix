//! The child of a call that ended before its prompt ran.
use super::lost_prompt::worker_may_have_prompt;
use super::{CallError, Conversation, Record, Request, State, Status, Step, Store, advance};
use crate::server::AppState;

const RELEASED: &str = "stopped: its call ended before the worker was ready";
const CANCELLED: &str = "stopped: its call was cancelled before a worker started";
const ANSWERED: &str = "not started: an identical review answered its call";

/// Stop a child whose call was refused before its prompt ran. A fresh child
/// has no other owner and is deleted; a continued conversation is only
/// hibernated, because deleting it would tombstone the retained transcript.
pub(super) fn release_refused_child(state: &AppState, record: &Record, request: &Request) {
    release(state, record, request, RELEASED);
}

/// End a call that never recorded where its prompt would begin, so that none
/// can have been sent.
pub(super) async fn end_unsent(state: &AppState, store: &Store, record: &Record) -> Step {
    let cancelled = record.state == State::Stopping;
    if cancelled {
        if waits_for_another(store, record).await {
            release_unstarted(state, store, record, CANCELLED).await;
        } else if !may_have_worker(state, &record.child_session_id) {
            release_unstarted(state, store, record, RELEASED).await;
        }
    }
    advance(state, store, record, move |next| {
        if cancelled {
            next.state = State::Cancelled;
        } else {
            next.state = State::Failed;
            next.error = Some(CallError::new("launch_lost", None));
        }
    })
    .await;
    Step::Again
}

/// The result of an identical review ends the call, and no worker was ever
/// asked for. Before the call ends: afterwards nobody returns to its child.
pub(super) async fn release_answered_child(state: &AppState, store: &Store, record: &Record) {
    release_unstarted(state, store, record, ANSWERED).await;
}

/// Such a call asks for no worker of its own.
async fn waits_for_another(store: &Store, record: &Record) -> bool {
    let parent = &record.placement.parent_session_id;
    let source = store.review_input_source(parent, &record.call_id).await;
    matches!(source, Ok(Some(original)) if original.call_id != record.call_id)
}

/// Whether a worker of `child` is seen, or cannot be ruled out.
fn may_have_worker(state: &AppState, child: &str) -> bool {
    state.supervisor.has_live_worker(child) || worker_may_have_prompt(state, child, false)
}

async fn release_unstarted(state: &AppState, store: &Store, record: &Record, why: &str) {
    let input = store.managed_call_input(&record.placement.parent_session_id, &record.call_id);
    if let Ok(Some(request)) = input.await {
        release(state, record, &request, why);
    }
}

fn release(state: &AppState, record: &Record, request: &Request, why: &str) {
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
            .set_status_if_revision(child, before, Status::Exited, Some(why.to_owned()));
    }
}

#[cfg(test)]
mod tests;
