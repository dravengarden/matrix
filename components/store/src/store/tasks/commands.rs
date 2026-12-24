//! The commands that the actor `task:<command>` keeps.
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension as _, Row, params};
use serde::{Deserialize, Serialize};

use super::Tx;
use crate::{
    actor_ledger::Connection,
    store::background_commands::{
        BackgroundCommandRecord as Record, BackgroundCommandState as State,
        rules::{Counts, over_limit},
    },
};

const HOUR_MS: i64 = 3_600_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub record: Record,
    /// The Machine was asked to start it. Never asked again.
    pub asked: bool,
    /// It has not answered that yet.
    pub starting: bool,
    /// Its start was refused, and the caller may not know. Tell the session
    /// this unless the caller says that it heard.
    pub unheard: Option<String>,
    /// The session was given a notice about its end.
    pub told: bool,
}

pub(super) fn entry(row: &Row<'_>, column: usize) -> rusqlite::Result<Entry> {
    let text: String = row.get(column)?;
    serde_json::from_str(&text).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(column, rusqlite::types::Type::Text, error.into())
    })
}

/// # Errors
/// When the ledger cannot be read.
pub fn one(db: &Connection, command: &str) -> Result<Option<Entry>> {
    let sql = "SELECT entry FROM core_tasks_commands WHERE command=?";
    Ok(db
        .query_row(sql, [command], |row| entry(row, 0))
        .optional()?)
}

/// The command that this operation of the session started.
///
/// # Errors
/// When the ledger cannot be read.
pub fn by_operation(db: &Connection, session: &str, operation: &str) -> Result<Option<Entry>> {
    let sql = "SELECT entry FROM core_tasks_commands WHERE session=? AND operation=?";
    let found = db.query_row(sql, [session, operation], |row| entry(row, 0));
    Ok(found.optional()?)
}

/// Those of a Machine that run, or whose cleanup is not confirmed. The Machine
/// is not asked about one that it is just starting: it would refuse the start.
///
/// # Errors
/// When the ledger cannot be read.
pub fn to_reconcile(db: &Connection, machine: &str) -> Result<Vec<Record>> {
    let mut query = db.prepare(
        "SELECT entry FROM core_tasks_commands WHERE machine=? AND held
         ORDER BY created_at_ms,command",
    )?;
    let all = query.query_map([machine], |row| entry(row, 0))?;
    let all = all.collect::<Result<Vec<_>, _>>()?;
    let asked = all.into_iter().filter(|entry| !entry.starting);
    Ok(asked.map(|entry| entry.record).collect())
}

/// Whose commands are asked for.
#[derive(Clone, Copy, Debug)]
pub enum Of<'a> {
    Machine(&'a str),
    Session(&'a str),
    Account(&'a str),
}

/// Those that run, or whose cleanup is not confirmed, the oldest first.
///
/// # Errors
/// When the ledger cannot be read.
pub fn held(db: &Connection, of: Of<'_>) -> Result<Vec<Record>> {
    let (column, id) = match of {
        Of::Machine(id) => ("machine", id),
        Of::Session(id) => ("session", id),
        Of::Account(id) => ("account", id),
    };
    let mut query = db.prepare_cached(&format!(
        "SELECT entry FROM core_tasks_commands WHERE {column}=? AND held
         ORDER BY created_at_ms,command"
    ))?;
    let all = query.query_map([id], |row| entry(row, 0))?;
    all.map(|entry| Ok(entry?.record)).collect()
}

/// The sessions with such a command.
///
/// # Errors
/// When the ledger cannot be read.
pub fn held_sessions(db: &Connection) -> Result<Vec<String>> {
    let sql = "SELECT DISTINCT session FROM core_tasks_commands WHERE held";
    let mut query = db.prepare_cached(sql)?;
    let all = query.query_map([], |row| row.get(0))?;
    Ok(all.collect::<Result<_, _>>()?)
}

/// The sessions with a command that is not over.
///
/// # Errors
/// When the ledger cannot be read.
pub fn active_sessions(db: &Connection) -> Result<Vec<String>> {
    let sql = "SELECT DISTINCT session FROM core_tasks_commands WHERE active";
    let mut query = db.prepare_cached(sql)?;
    let all = query.query_map([], |row| row.get(0))?;
    Ok(all.collect::<Result<_, _>>()?)
}

/// The newest commands of a session, those in `state` if it is given.
///
/// # Errors
/// When the ledger cannot be read.
pub fn newest(
    db: &Connection,
    session: &str,
    state: Option<State>,
    limit: usize,
) -> Result<Vec<Record>> {
    let mut query = db.prepare_cached(
        "SELECT entry FROM core_tasks_commands WHERE session=?
         ORDER BY created_at_ms DESC,command DESC",
    )?;
    let all = query.query_map([session], |row| entry(row, 0))?;
    let all = all.map(|entry| Ok(entry?.record));
    let wanted = |record: &Result<Record>| {
        let Ok(record) = record else { return true };
        state.is_none_or(|state| record.state == state)
    };
    all.filter(wanted).take(limit).collect()
}

/// What a new command of this session and owner is counted against.
///
/// # Errors
/// When the ledger cannot be read.
pub fn counts(db: &Connection, session: &str, owner: &str, now_ms: i64) -> Result<Counts> {
    Ok(db.query_row(
        "SELECT
             (SELECT count(*) FROM core_tasks_commands WHERE session=?1 AND active),
             (SELECT count(*) FROM core_tasks_commands WHERE owner=?2 AND active),
             (SELECT count(*) FROM core_tasks_commands WHERE session=?1 AND created_at_ms>=?3)",
        params![session, owner, now_ms.saturating_sub(HOUR_MS)],
        |row| {
            Ok(Counts {
                session_active: row.get(0)?,
                owner_active: row.get(1)?,
                session_hour: row.get(2)?,
            })
        },
    )?)
}

/// Add a command that starts. The limits are counted again in this commit,
/// because another command may have started since they were read.
///
/// # Errors
/// When there are too many, or when the operation has started one before.
pub fn begin(tx: &Tx<'_>, entry: &Entry) -> Result<()> {
    let record = &entry.record;
    let counts = counts(
        tx,
        &record.session_id,
        &record.owner_user_id,
        record.created_at_ms,
    )?;
    if let Some((code, _)) = over_limit(counts) {
        anyhow::bail!("{code}");
    }
    insert(tx, entry)
}

pub(super) fn insert(tx: &Tx<'_>, entry: &Entry) -> Result<()> {
    let record = &entry.record;
    tx.prepare_cached("INSERT INTO core_tasks_commands VALUES(?,?,?,?,?,?,?,?,?,?)")?
        .execute(params![
            record.command_id,
            record.session_id,
            record.owner_user_id,
            record.provider_account_id,
            record.target_machine_id,
            record.operation_id,
            record.state.is_active(),
            record.is_held(),
            record.created_at_ms,
            serde_json::to_string(entry)?
        ])?;
    Ok(())
}

/// # Errors
/// When there is no such command.
pub fn update(tx: &Tx<'_>, entry: &Entry) -> Result<()> {
    let record = &entry.record;
    let changed = tx.execute(
        "UPDATE core_tasks_commands SET active=?2, held=?3, entry=?4 WHERE command=?1",
        params![
            record.command_id,
            record.state.is_active(),
            record.is_held(),
            serde_json::to_string(entry)?
        ],
    )?;
    ensure!(changed == 1, "no such command");
    Ok(())
}

/// Its session was purged.
///
/// # Errors
/// When it cannot be deleted.
pub fn forget(tx: &Tx<'_>, command: &str) -> Result<()> {
    let sql = "DELETE FROM core_tasks_commands WHERE command=? AND NOT held";
    ensure!(tx.execute(sql, [command])? <= 1, "more than one command");
    Ok(())
}
