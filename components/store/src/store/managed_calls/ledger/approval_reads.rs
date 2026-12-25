//! The questions that the main Store answers about approvals, asked of the ledger.
use std::collections::BTreeSet;

use anyhow::Result;
use rusqlite::{OptionalExtension as _, Params};

use crate::{
    actor_ledger::Connection,
    store::managed_calls::approvals::{
        ApprovalScopeKind, ManagedCallApproval as Approval,
        steps::{Asked, elapsed, launches, open, over, pinned},
    },
};

fn entries(db: &Connection, which: &str, values: impl Params) -> Result<Vec<Approval>> {
    let sql = format!("SELECT entry FROM core_calls_approvals WHERE {which} ORDER BY approval");
    let mut query = db.prepare_cached(&sql)?;
    let rows = query.query_map(values, |row| row.get::<_, String>(0))?;
    rows.map(|row| Ok(serde_json::from_str(&row?)?)).collect()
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

/// Whether the parent waits for a person, or for the launch of what one allowed.
///
/// # Errors
/// See [`one`].
pub fn any_open(db: &Connection, parent: &str) -> Result<bool> {
    let live = entries(db, "parent=? AND live", [parent])?;
    Ok(live.iter().any(open))
}

/// Whether this approval still allows a call for this request.
///
/// # Errors
/// See [`one`].
pub fn allows(db: &Connection, parent: &str, approval: &str, request: &str) -> Result<bool> {
    let found = one(db, parent, approval)?;
    Ok(found.is_some_and(|found| found.request_id == request && launches(&found)))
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

/// Everything that this parent was asked.
///
/// # Errors
/// See [`one`].
pub fn of_parent(db: &Connection, parent: &str) -> Result<Asked> {
    Ok(Asked {
        approvals: entries(db, "parent=?", [parent])?,
        revision: revision(db, parent)?,
    })
}

#[derive(Clone, Copy)]
pub enum Which {
    /// They run out at this time.
    Elapsed(i64),
    /// They are over, and were last changed before this time.
    Over(i64),
}

/// The parents of these approvals, sorted.
///
/// # Errors
/// See [`one`].
pub fn parents(db: &Connection, which: Which) -> Result<Vec<String>> {
    let found = match which {
        Which::Elapsed(now_ms) => {
            let mut found = entries(db, "live AND expires_at_ms<=?", [now_ms])?;
            found.retain(|one| elapsed(one, now_ms));
            found
        }
        Which::Over(before_ms) => {
            let mut found = entries(db, "NOT live", [])?;
            found.retain(|one| over(one, before_ms));
            found
        }
    };
    let parents = found.into_iter().map(|one| one.parent_session_id);
    Ok(parents.collect::<BTreeSet<_>>().into_iter().collect())
}
