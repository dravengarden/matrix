//! The questions that the main Store answers about calls, asked of the ledger.
use anyhow::Result;
use rusqlite::{OptionalExtension as _, Params, params};

use super::{COLUMNS, Entry, Record, Stored};
use crate::{
    actor_ledger::Connection,
    managed_calls::review::NOTIFY,
    store::{
        managed_calls::history::{CompletedCall, EndedCall},
        task_notifications::Intent,
    },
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

/// The calls of this parent that a Clear at `before_ms` changes.
///
/// # Errors
/// See [`one`].
pub fn to_clear(db: &Connection, parent: &str, before_ms: i64) -> Result<Vec<String>> {
    let calls = all(db, "parent=? AND (active OR NOT dismissed)", [parent])?;
    let calls = calls.into_iter().map(|entry| entry.record);
    Ok(calls
        .filter(|call| !call.state.terminal() || call.created_at_ms < before_ms)
        .map(|call| call.call_id)
        .collect())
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

/// The number of the last call that was admitted.
///
/// # Errors
/// See [`one`].
pub fn last_admission(db: &Connection) -> Result<i64> {
    let sql = "SELECT coalesce(max(admission_order),0) FROM core_calls_records";
    Ok(db.query_row(sql, [], |row| row.get(0))?)
}

/// Calls that are over, in the order of their admission.
///
/// # Errors
/// See [`one`].
pub fn ended_between(
    db: &Connection,
    after: i64,
    through: i64,
    limit: i64,
) -> Result<Vec<EndedCall>> {
    let rest = "admission_order>? AND admission_order<=? AND NOT active
                ORDER BY admission_order LIMIT ?";
    let rows = stored(db, rest, [after, through, limit])?;
    Ok(rows
        .into_iter()
        .map(|row| EndedCall {
            admission_order: row.admission_order,
            document: row.document,
        })
        .collect())
}

/// Parent and ID of each call that ended between these times and whose parent
/// wanted to be told, as `rules::notice_finished_at` says.
///
/// # Errors
/// See [`one`].
pub fn told_between(
    db: &Connection,
    from_ms: i64,
    to_ms: i64,
    limit: i64,
) -> Result<Vec<(String, String)>> {
    let mut query = db.prepare_cached(
        "SELECT parent,call FROM (
             SELECT parent,call,CAST(coalesce(json_extract(document,'$.finished_at_ms'),
                 json_extract(document,'$.updated_at_ms')) AS INTEGER) AS ended
             FROM core_calls_records
             WHERE NOT active AND json_extract(document,'$.labels.notify')='parent')
         WHERE ended>=? AND ended<? ORDER BY ended,call LIMIT ?",
    )?;
    let all = query.query_map([from_ms, to_ms, limit], |row| {
        Ok((row.get(0)?, row.get(1)?))
    })?;
    Ok(all.collect::<Result<_, _>>()?)
}

fn column<T: rusqlite::types::FromSql>(
    db: &Connection,
    sql: &str,
    values: impl Params,
) -> Result<Vec<T>> {
    let mut query = db.prepare_cached(sql)?;
    let rows = query.query_map(values, |row| row.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Whether a call created this session.
///
/// # Errors
/// See [`one`].
pub fn is_child(db: &Connection, session: &str) -> Result<bool> {
    Ok(count(db, "child=?", [session])? > 0)
}

/// The sessions that calls created.
///
/// # Errors
/// See [`one`].
pub fn children(db: &Connection) -> Result<Vec<String>> {
    column(db, "SELECT DISTINCT child FROM core_calls_records", [])
}

/// The sessions with a call that is not over.
///
/// # Errors
/// See [`one`].
pub fn busy_parents(db: &Connection) -> Result<Vec<String>> {
    column(
        db,
        "SELECT DISTINCT parent FROM core_calls_records WHERE active",
        [],
    )
}

/// Whether a call that is not over belongs to this session, on either side.
///
/// # Errors
/// See [`one`].
pub fn engages(db: &Connection, session: &str) -> Result<bool> {
    Ok(count(db, "active AND (parent=?1 OR child=?1)", [session])? > 0)
}

/// Whether this session waits to be told of a call.
///
/// # Errors
/// See [`one`].
pub fn expects_notice(db: &Connection, parent: &str) -> Result<bool> {
    let open = all(db, "parent=? AND active AND NOT dismissed", [parent])?;
    let labels = open.iter().map(|entry| &entry.request.labels);
    Ok(labels
        .filter_map(|labels| labels.get(NOTIFY))
        .any(|value| value == "parent"))
}

/// The calls of a session that nobody dismissed, each with its provider.
///
/// # Errors
/// See [`one`].
pub fn card_index(db: &Connection, parent: &str) -> Result<Vec<(String, String)>> {
    let mut query = db.prepare_cached(
        "SELECT call,json_extract(document,'$.provider') FROM core_calls_records
         WHERE parent=? AND NOT dismissed ORDER BY admission_order LIMIT 4097",
    )?;
    let rows = query.query_map([parent], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The images in the results of all calls.
///
/// # Errors
/// See [`one`].
pub fn images(db: &Connection) -> Result<Vec<String>> {
    column(
        db,
        "SELECT json_extract(image.value,'$.url')
         FROM core_calls_records, json_each(document,'$.result.artifacts') AS image
         WHERE json_type(image.value,'$.url')='text'",
        [],
    )
}

/// Calls whose row in the transcript of their parent somebody should look for: not
/// dismissed, and admitted after `since` or not over. With the number of each.
///
/// # Errors
/// See [`one`].
pub fn to_anchor(
    db: &Connection,
    since: i64,
    after: i64,
    limit: usize,
) -> Result<Vec<(i64, String, String)>> {
    let mut query = db.prepare_cached(
        "SELECT admission_order,parent,call FROM core_calls_records
         WHERE NOT dismissed AND admission_order>?2 AND (admission_order>?1 OR active)
         ORDER BY admission_order LIMIT ?3",
    )?;
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let rows = query.query_map([since, after, limit], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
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
