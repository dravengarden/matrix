//! The questions that the main Store answers about approvals, asked of the ledger.
use anyhow::Result;
use rusqlite::{OptionalExtension as _, Params};

use crate::{
    actor_ledger::Connection,
    store::managed_calls::approvals::{
        ApprovalScopeKind, DeferredDispatchState, ManagedCallApproval as Approval, PolicyApplyState,
    },
};

fn entries(db: &Connection, which: &str, values: impl Params) -> Result<Vec<Approval>> {
    let sql = format!("SELECT entry FROM core_calls_approvals WHERE {which} ORDER BY approval");
    let mut query = db.prepare_cached(&sql)?;
    let rows = query.query_map(values, |row| row.get::<_, String>(0))?;
    rows.map(|row| Ok(serde_json::from_str(&row?)?)).collect()
}

/// Its launch, or the change of the settings that it allows, still has to happen.
/// Such a one does not run out.
fn pinned(approval: &Approval) -> bool {
    approval.deferred_dispatch_state == Some(DeferredDispatchState::Pending)
        || approval.policy_apply_state == Some(PolicyApplyState::Pending)
}

/// # Errors
/// When the ledger cannot be read, as for everything below.
pub fn one(db: &Connection, parent: &str, approval: &str) -> Result<Option<Approval>> {
    Ok(entries(db, "parent=? AND approval=?", [parent, approval])?.pop())
}

/// The one that counts for this question now.
///
/// # Errors
/// See [`one`].
pub fn live(
    db: &Connection,
    parent: &str,
    request: &str,
    (kind, scope): (ApprovalScopeKind, &str),
    now_ms: i64,
) -> Result<Option<Approval>> {
    let which = "parent=? AND request=? AND scope_kind=? AND scope=? AND live";
    let found = entries(db, which, [parent, request, kind.code(), scope])?.pop();
    Ok(found.filter(|found| found.expires_at_ms > now_ms || pinned(found)))
}

/// How often the list of questions for this parent has changed.
///
/// # Errors
/// See [`one`].
pub fn revision(db: &Connection, parent: &str) -> Result<i64> {
    let sql = "SELECT revision FROM core_calls_prompts WHERE parent=?";
    let found = db.query_row(sql, [parent], |row| row.get(0)).optional()?;
    Ok(found.unwrap_or(0))
}

/// Those that a start goes on with.
///
/// # Errors
/// See [`one`].
pub fn recoverable(db: &Connection, now_ms: i64) -> Result<Vec<Approval>> {
    let which = "(live AND expires_at_ms>?)
         OR json_extract(entry,'$.deferred_dispatch_state')='pending'
         OR json_extract(entry,'$.policy_apply_state')='pending'";
    let mut all = entries(db, which, [now_ms])?;
    // They come by their ID.
    all.sort_by_key(|one| (one.parent_session_id.clone(), one.created_at_ms));
    Ok(all)
}
