//! Which formats of the Home ledger this release reads, and which it may put
//! in use.
//!
//! A format covers everything a release must understand to serve the ledger.
//! Raise `READER` first. Add the format to `WRITES` only in a later release:
//! the host refuses to activate a writer until the release that a rollback
//! selects reads its format, and then never runs an older reader.
//! `ledger_format.json` carries both numbers into the release metadata.
//!
//! The numbers are one sequence: reader N reads every format up to N, because
//! the host only compares numbers. So each new kind of data takes the next free
//! number, in the order in which the readers ship, and never one that a
//! released reader already claims. Whether a format is in use is a separate
//! choice: `WRITES` names each one, so they can be switched on in any order.
//! Format 1 was claimed by releases that read no such data. It stays unused.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension as _};
use serde::Deserialize;

/// The preferences of all owners are in the ledger, no longer in the main
/// Store.
pub const PREFERENCES: u32 = 2;
/// The project placement is in the ledger, no longer in its file.
pub const PLACEMENT: u32 = 3;
/// The receipts of the Agent API are in the ledger, no longer in the main Store.
pub const RECEIPTS: u32 = 4;
/// The definitions of the experiments are in the ledger, no longer in the main
/// Store. The assignments stay with their sessions.
pub const EXPERIMENTS: u32 = 5;
/// What users have seen of their sessions' tasks is in the ledger.
pub const ACKNOWLEDGEMENTS: u32 = 6;
/// The orders of the sidebar are in the ledger, no longer in the main Store.
pub const LIBRARY_ORDERS: u32 = 7;
/// The deliveries of notifications are in the ledger.
pub const NOTIFICATIONS: u32 = 8;
/// The incidents are in the ledger.
pub const INCIDENTS: u32 = 9;
/// Agents, what they may use, and routes are in the ledger. Nothing puts it in
/// use yet: `READER` reaches this number only in a release that starts sessions
/// from there.
pub const CATALOG: u32 = 10;
/// Transcripts of sessions are in the ledger, no longer in the main Store.
/// `READER` reaches this number only in a release that shows, continues and
/// forks such a session. Until then nothing may put it in use.
pub const TRANSCRIPTS: u32 = 11;
/// Folders, places, drafts and Trash of the library are in the ledger, no longer
/// in the main Store. `READER` reaches this number only in a release that keeps
/// the hold of restored drafts and serves all of it from there.
pub const LIBRARY: u32 = 12;
// 13 is for sessions that are actors.
/// The notices of calls, commands, workflows, watches and approvals are in the
/// ledger. This format and the four after it move in one commit (`NOTICE_WRITERS`).
pub const NOTICES: u32 = 14;
/// Watches are kept by the actor of the session that waits.
pub const WATCHES: u32 = 15;
/// Background commands and standalone browsers are in the ledger. They move after
/// the sessions, which they send messages to.
pub const TASKS: u32 = 16;
/// Managed calls, the review inputs that they reserve and their approvals are in the
/// ledger. They move after the sessions, which they send messages to.
pub const CALLS: u32 = 17;
/// Reserved: workflows are in the ledger. No release has code for it yet.
pub const WORKFLOWS: u32 = 18;
/// Everything that writes notices. A release writes all of them or none, and they
/// move in one commit: once the notices are gone, no other row of the main Store
/// could commit its end.
pub const NOTICE_WRITERS: &[u32] = &[NOTICES, WATCHES, TASKS, CALLS, WORKFLOWS];

/// The newest format this release reads.
pub const READER: u32 = EXPERIMENTS;
/// The formats this release puts in use. A newer one does not imply an older.
pub const WRITES: &[u32] = &[PREFERENCES, PLACEMENT, RECEIPTS];
/// The newest of `WRITES`; 0 while there is none.
pub const WRITER: u32 = newest(WRITES);
const _: () = assert!(WRITER <= READER, "a release reads every format it writes");

const fn newest(formats: &[u32]) -> u32 {
    let (mut newest, mut at) = (0, 0);
    while at < formats.len() {
        if formats[at] > newest {
            newest = formats[at];
        }
        at += 1;
    }
    newest
}

/// The newest `user_version` that `HomeWriter::open` accepts.
const SCHEMA_VERSION: i64 = 1;

/// What a read-only look at a Home's ledger found.
#[derive(Debug, PartialEq, Eq)]
pub enum LedgerState {
    /// No ledger file yet.
    Missing,
    /// Readable, and nothing depends on it yet.
    Unused,
    /// In use; the number is the oldest format reader that can serve it.
    InUse(u32),
    /// Written for a newer release. This one must not start.
    TooNew(String),
    /// The file could not be read.
    Unreadable(String),
}

/// Inspect the ledger beside a serving Controller. Takes no lease, creates and
/// migrates nothing.
#[must_use]
pub fn inspect(home: &Path) -> LedgerState {
    inspect_as(home, READER)
}

fn inspect_as(home: &Path, reader: u32) -> LedgerState {
    let path = home.join("home.sqlite3");
    match path.try_exists() {
        Ok(true) => {}
        Ok(false) => return LedgerState::Missing,
        Err(error) => return LedgerState::Unreadable(error.to_string()),
    }
    match read(&path, reader) {
        Ok(state) => state,
        Err(error) => LedgerState::Unreadable(format!("{error:#}")),
    }
}

fn read(path: &Path, reader: u32) -> Result<LedgerState> {
    let mut db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .context("opening the ledger read-only")?;
    db.busy_timeout(Duration::from_secs(5))?;
    // One transaction, so that all answers describe the same commit.
    let tx = db.transaction()?;
    let version: i64 = tx
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .context("reading the ledger schema version")?;
    if version > SCHEMA_VERSION {
        return Ok(LedgerState::TooNew(format!(
            "ledger schema {version} is newer than {SCHEMA_VERSION}"
        )));
    }
    let required = required_reader(&tx).context("reading the ledger mark")?;
    if let Some(required) = required.filter(|required| *required > reader) {
        return Ok(LedgerState::TooNew(format!(
            "the ledger needs format reader {required}, this release has {reader}"
        )));
    }
    // A crash during the very first open leaves a file without tables.
    if has_table(&tx, "home")? {
        tx.query_row("SELECT epoch FROM home", [], |row| row.get::<_, i64>(0))
            .context("reading the Home epoch")?;
        tx.query_row(
            "SELECT length(state) FROM log ORDER BY receipt DESC LIMIT 1",
            [],
            |row| row.get::<_, Option<i64>>(0),
        )
        .optional()
        .context("reading the newest ledger row")?;
    }
    Ok(required.map_or(LedgerState::Unused, LedgerState::InUse))
}

fn has_table(db: &Connection, name: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?)",
        [name],
        |row| row.get(0),
    )?)
}

/// The oldest format reader that can serve this ledger, `None` until it is in
/// use.
///
/// # Errors
/// When the ledger cannot be read or its mark is damaged.
pub fn required_reader(db: &Connection) -> Result<Option<u32>> {
    if !has_table(db, "ledger_use")? {
        return Ok(None);
    }
    let reader: u32 = db
        .query_row("SELECT reader FROM ledger_use", [], |row| row.get(0))
        .context("the ledger mark is empty or invalid")?;
    Ok(Some(reader))
}

/// Record that this ledger is in use with `format`. The caller commits it
/// together with, or before, the first data that needs that format. `floor` is
/// the file named by `MATRIX_LEDGER_READER_FLOOR`.
///
/// # Errors
/// `rollback_release_unverified` until the host refuses every release that
/// cannot read `format`.
pub fn mark_in_use(tx: &Connection, floor: &Path, format: u32) -> Result<()> {
    mark_as(tx, floor, format, WRITES)
}

/// `mark_in_use` for a release that puts `writes` in use.
pub(crate) fn mark_as(tx: &Connection, floor: &Path, format: u32, writes: &[u32]) -> Result<()> {
    ensure!(
        format > 0 && writes.contains(&format),
        "this release does not write ledger format {format}"
    );
    ensure!(reader_floor(floor) >= format, "rollback_release_unverified");
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS ledger_use (
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            reader INTEGER NOT NULL CHECK(reader>0)
        ) STRICT;",
    )?;
    tx.execute(
        "INSERT INTO ledger_use VALUES(1,?)
            ON CONFLICT(singleton) DO UPDATE SET reader=max(reader,excluded.reader)",
        [format],
    )?;
    Ok(())
}

#[derive(Deserialize)]
struct ReaderFloor {
    schema: u32,
    #[serde(rename = "readerSchema")]
    reader_schema: u32,
}

/// The oldest format reader the host still activates. 0 when it recorded none
/// or the record is damaged: then nothing new may be put in use.
#[must_use]
pub fn reader_floor(path: &Path) -> u32 {
    std::fs::read(path)
        .ok()
        .filter(|bytes| bytes.len() <= 8192)
        .and_then(|bytes| serde_json::from_slice::<ReaderFloor>(&bytes).ok())
        .filter(|floor| floor.schema == 1)
        .map_or(0, |floor| floor.reader_schema)
}

/// Whether the host has recorded a floor at all, also a damaged one. Without
/// one no release has ever put the ledger in use.
#[must_use]
pub fn floor_recorded(path: &Path) -> bool {
    !matches!(
        std::fs::symlink_metadata(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound
    )
}

#[cfg(test)]
#[path = "ledger_format_tests.rs"]
mod tests;
