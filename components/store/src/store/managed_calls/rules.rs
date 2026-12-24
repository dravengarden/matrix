//! Decisions about a call, apart from any database. The statements of the main
//! Store and the actor `call:<id>` both use them.
use super::{Record, State};
use crate::managed_calls::{canonical_digest, notice::wants_notice, review};
use crate::task_notifications::{Category, Occurrence};

/// A Call's ending is its notification occurrence, committed with the ledger
/// transition (docs/task-notifications.md). Findings are not a failure, and a
/// cancelled Call was asked to stop.
#[must_use]
pub fn occurrence(next: &Record) -> Option<Occurrence> {
    let category = match next.state {
        State::Failed => Category::Failure,
        State::Completed => Category::Completion,
        _ => return None,
    };
    Some(Occurrence::call(
        &next.placement.parent_session_id,
        &next.call_id,
        category,
        next.finished_at_ms.unwrap_or(next.updated_at_ms),
    ))
}

/// When a call ended whose parent wants to be told.
#[must_use]
pub fn notice_finished_at(record: &Record) -> Option<i64> {
    (record.state.terminal() && wants_notice(record))
        .then(|| record.finished_at_ms.unwrap_or(record.updated_at_ms))
}

/// Whether a request that comes again asks for the same as the first time.
#[must_use]
pub fn same_request(first: &Record, again: &Record) -> bool {
    first.request_digest == again.request_digest
        && first.provider == again.provider
        && first.placement == again.placement
}

/// Whether `record` takes its result from `owner`, which reserved the same
/// review input. A new attempt after an unsuccessful one does not. One that
/// already waited for that attempt gets its actual failure.
#[must_use]
pub fn takes_from(owner: &Record, record: &Record) -> bool {
    owner.call_id == record.call_id
        || !owner.state.terminal()
        || review::complete(owner)
        || (owner.finished_at_ms).is_none_or(|finished| record.created_at_ms <= finished)
}

/// The input that the next attempt after `owner` reserves.
#[must_use]
pub fn next_input(identity: &str, owner: &str) -> String {
    canonical_digest(&serde_json::json!({"input": identity, "after": owner}))
}

/// How many attempts one review input may have had.
pub const MAX_ATTEMPTS: usize = 128;

/// Whether a clear of the parent's transcript at `before_ms` hides the call.
/// `untold`: it has a notice that was not consumed.
#[must_use]
pub fn hidden_by_clear(record: &Record, before_ms: i64, untold: bool) -> bool {
    let will_tell = !record.state.terminal() && wants_notice(record);
    record.created_at_ms < before_ms && !will_tell && !untold
}
