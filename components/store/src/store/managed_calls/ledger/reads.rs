//! The questions that the main Store answers about calls, asked of the ledger.
use anyhow::Result;
use rusqlite::{OptionalExtension as _, Params, params};

use super::{COLUMNS, Entry, Record, Stored};
use crate::{
    actor_ledger::Connection,
    store::{managed_calls::history::CompletedCall, task_notifications::Intent},
    task_notifications::Category,
};

/// The calls of which `rest` is true. It may go on with an order and a limit.
pub(super) fn stored(db: &Connection, rest: &str, values: impl Params) -> Result<Vec<Stored>> {
    let sql = format!("SELECT {COLUMNS} FROM core_calls_records WHERE {rest}");
    let mut query = db.prepare_cached(&sql)?;
    let rows = query.query_map(values, Stored::of)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn all(db: &Connection, rest: &str, values: impl Params) -> Result<Vec<Entry>> {
    let rows = stored(db, rest, values)?;
    rows.into_iter().map(Stored::decode).collect()
}

fn first(db: &Connection, rest: &str, values: impl Params) -> Result<Option<Entry>> {
    Ok(all(db, rest, values)?.into_iter().next())
}

fn count(db: &Connection, rest: &str, values: impl Params) -> Result<u64> {
    let sql = format!("SELECT count(*) FROM core_calls_records WHERE {rest}");
    Ok(db
        .prepare_cached(&sql)?
        .query_row(values, |row| row.get(0))?)
}

/// # Errors
/// When the ledger cannot be read, as for everything below.
pub fn one(db: &Connection, call: &str) -> Result<Option<Entry>> {
    first(db, "call=?", [call])
}

/// # Errors
/// See [`one`].
pub fn by_request(db: &Connection, parent: &str, request: &str) -> Result<Option<Entry>> {
    first(db, "parent=? AND request=?", [parent, request])
}

/// The call that runs in this child now.
///
/// # Errors
/// See [`one`].
pub fn running_in(db: &Connection, child: &str) -> Result<Option<Entry>> {
    first(db, "child=? AND active", [child])
}

/// The first or the last call of this parent in one child.
///
/// # Errors
/// See [`one`].
pub fn of_child(db: &Connection, parent: &str, child: &str, last: bool) -> Result<Option<Entry>> {
    let order = if last { "DESC" } else { "ASC" };
    let rest = format!("parent=? AND child=? ORDER BY admission_order {order} LIMIT 1");
    first(db, &rest, [parent, child])
}

/// How many rounds one of this parent's children has completed.
///
/// # Errors
/// See [`one`].
pub fn rounds(db: &Connection, parent: &str, child: &str) -> Result<u64> {
    let rest = "parent=? AND child=? AND state='completed'";
    count(db, rest, [parent, child])
}

/// The reviews of one owner turn that run or were completed, without those that
/// took the result of another one.
///
/// # Errors
/// See [`one`].
pub fn turn_reviews(db: &Connection, parent: &str, owner_turn: i64) -> Result<Vec<Record>> {
    let rest = "parent=? AND owner_turn=? AND state NOT IN ('failed','cancelled')
                ORDER BY admission_order";
    let calls = all(db, rest, params![parent, owner_turn])?;
    let records = calls.into_iter().map(|entry| entry.record);
    Ok(records
        .filter(|record| record.purpose.is_review() && record.summary().reused_from.is_none())
        .collect())
}

/// At most 100 calls that nobody dismissed, the newest first.
///
/// # Errors
/// See [`one`].
pub fn page(db: &Connection, parent: &str, before: Option<&str>) -> Result<Vec<Entry>> {
    let rest = "parent=?1 AND NOT dismissed AND (?2 IS NULL OR admission_order<
                    (SELECT admission_order FROM core_calls_records WHERE parent=?1 AND call=?2))
                ORDER BY admission_order DESC LIMIT 100";
    all(db, rest, params![parent, before])
}

/// Active calls, and all.
///
/// # Errors
/// See [`one`].
pub fn counts(db: &Connection, parent: &str) -> Result<(u64, u64)> {
    let active = count(db, "parent=? AND active", [parent])?;
    Ok((active, count(db, "parent=?", [parent])?))
}

/// # Errors
/// See [`one`].
pub fn turn_count(db: &Connection, parent: &str, owner_turn: i64) -> Result<u64> {
    let rest = "parent=? AND owner_turn=?";
    count(db, rest, params![parent, owner_turn])
}

/// Every call that is not over, the oldest first.
///
/// # Errors
/// See [`one`].
pub fn active(db: &Connection) -> Result<Vec<Entry>> {
    all(db, "active ORDER BY admission_order LIMIT 1000", [])
}

/// The last call that has this ID, child or request.
///
/// # Errors
/// See [`one`].
pub fn find(db: &Connection, parent: &str, id: &str) -> Result<Option<Entry>> {
    let rest = "parent=?1 AND (call=?2 OR child=?2 OR request=?2)
                ORDER BY admission_order DESC LIMIT 1";
    first(db, rest, [parent, id])
}

/// Calls that are over, the newest first.
///
/// # Errors
/// See [`one`].
pub fn ended(db: &Connection, limit: i64) -> Result<Vec<Entry>> {
    let rest = "NOT active ORDER BY admission_order DESC LIMIT ?";
    all(db, rest, [limit.max(1)])
}

/// Completed calls as they are stored, in the order of their admission.
///
/// # Errors
/// See [`one`].
pub fn completed(db: &Connection, after: i64, limit: i64) -> Result<Vec<CompletedCall>> {
    let rest = "admission_order>? AND state='completed' ORDER BY admission_order LIMIT ?";
    let rows = stored(db, rest, [after, limit])?;
    Ok(rows
        .into_iter()
        .map(|row| CompletedCall {
            admission_order: row.admission_order,
            document: row.document,
            request_document: row.request_document,
        })
        .collect())
}

/// The call that gives this review its result, once that is decided.
///
/// # Errors
/// See [`one`].
pub fn source(db: &Connection, parent: &str, call: &str) -> Result<Option<String>> {
    let sql = "SELECT source FROM core_calls_sources WHERE parent=? AND call=?";
    let found = db.query_row(sql, [parent, call], |row| row.get(0));
    Ok(found.optional()?)
}

/// Ends that the owners' notifications should take now.
///
/// # Errors
/// See [`one`].
pub fn due(db: &Connection, now_ms: i64, limit: i64) -> Result<Vec<Intent>> {
    let mut query = db.prepare_cached(
        "SELECT dedupe_key,owner,session,category,destination,marker,expires_at_ms
         FROM core_calls_occurrences WHERE due_at_ms<=? ORDER BY due_at_ms LIMIT ?",
    )?;
    let mut rows = query.query([now_ms, limit])?;
    let mut due = Vec::new();
    while let Some(row) = rows.next()? {
        // As the main Store does: a category that this release does not know waits.
        let Some(category) = Category::parse(&row.get::<_, String>(3)?) else {
            continue;
        };
        due.push(Intent {
            dedupe_key: row.get(0)?,
            owner_user_id: row.get(1)?,
            session_id: row.get(2)?,
            category,
            destination: row.get(4)?,
            marker: row.get(5)?,
            expires_at_ms: row.get(6)?,
        });
    }
    Ok(due)
}
