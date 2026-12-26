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
//! the host only compares numbers. So a kind of data takes the next number only
//! in the release whose reader has it, and until then a provisional one from
//! [`PROVISIONAL`] up. Whether a format is in use is a separate choice:
//! `WRITES` names each one, so they can be switched on in any order.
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
/// Transcripts of sessions are in the ledger, no longer in the main Store. Its
/// reader shows, continues and forks such a session.
pub const TRANSCRIPTS: u32 = 6;
/// Folders, places, drafts and Trash of the library are in the ledger, no longer
/// in the main Store. Its reader keeps the hold of restored drafts and serves
/// all of it from there.
pub const LIBRARY: u32 = 7;
/// The orders of the sidebar are in the ledger, no longer in the main Store.
pub const LIBRARY_ORDERS: u32 = 8;
/// The deliveries of notifications are in the ledger.
pub const NOTIFICATIONS: u32 = 9;
/// The pinned documents and their snapshots are in the ledger, no longer in the
/// main Store.
pub const PINS: u32 = 10;
/// Agents, what they may use, and routes are in the ledger. Its reader starts
/// sessions from there. No release writes it: a catalog moves with `CATALOG_MOVE`.
pub const CATALOG: u32 = 11;
/// The incidents are in the ledger. Its reader stores those of a moved session in
/// the commit of their rows.
pub const INCIDENTS: u32 = 12;
/// Sessions are actors. Its reader runs them, and gives a session back to the Hub.
pub const SESSIONS: u32 = 13;
/// The storm guard holds and slows lanes of actors. Until this is in use it only
/// counts, because an older release would let go what waits. It is put in use by the
/// first attempt to move a session, also if that one is refused or cut short, and no
/// session moves without it.
pub const GUARD: u32 = 14;
/// Formats from here on have no reader in any release, so their numbers mean
/// nothing outside this source and may change. A release that reads one of
/// these kinds completely gives it the number `READER + 1`, and raises `READER`
/// to it. No number is kept for a kind before that.
pub const PROVISIONAL: u32 = 1001;
/// Usage events, producer watermarks and execution Machines.
pub const USAGE: u32 = 1026;
/// What users have seen of their sessions' tasks is in the ledger.
pub const ACKNOWLEDGEMENTS: u32 = 1001;
/// Indexed records and recovery snapshots for a single actor and owner.
pub const RECORDS: u32 = 1040;
/// Notices, watches, background commands, browsers, calls with their approvals, and
/// workflows are in the ledger. All of them move in one commit, after the sessions
/// that they send messages to: once the notices are gone, no other row of the main
/// Store could commit its end.
pub const WORK: u32 = 1002;
/// Stable creation keys for the remaining kinds of session births.
pub const SESSION_BIRTHS: u32 = 1028;
/// Swarm worker sessions, turns and delivery evidence. Provisional only.
pub const SWARM_WORKERS: u32 = 1032;
/// Notification occurrences and immutable route advice. Reader only.
pub const OUTBOX: u32 = 1037;
/// Widgets are in the ledger. All of them move at once, after the last session.
pub const WIDGETS: u32 = 1022;
/// Plugin operation evidence and the telemetry binding journal.
pub const PLUGIN_JOURNALS: u32 = 1021;
/// The catalog is in the ledger, and each of its moves has a generation. A reader of
/// `CATALOG` alone would write its mark without one.
pub const CATALOG_MOVE: u32 = 1004;
/// The enrolled Machines and the tokens to enrol one are in the ledger, no longer in
/// the main Store.
pub const MACHINES: u32 = 1014;
/// Not in the ledger: the sign-ins are in `auth.sqlite3`. It has a number here
/// because the host's floor has to rule out every release that reads the old rows.
pub const AUTH: u32 = 1015;
/// The holds of the accounts are in the ledger, with the fences owed to Machines and
/// the restores dealt with.
pub const HOLDS: u32 = 1016;
/// Observed child timelines and native task reports of one parent.
pub const OBSERVATIONS: u32 = 1025;
/// Quota actions and admission policy have independent generations.
pub const QUOTA_ADMISSION: u32 = 1023;
/// Image names and their exact CAS objects.
///
/// Before adding this format to `WRITES`, complete both changes.
/// - In `Settle::copy`, keep image bytes from both sides as files or CAS holders
///   beside the restore choice. Encoding them all as base64 in one JSON value can
///   exhaust memory on every attempt and leave the domain closed.
/// - Bound the work in `ImageReader::open`. It currently reads and hashes every
///   image at each start.
pub const IMAGES: u32 = 1024;
/// Fork and context receipts, in the same move as the session binding.
pub const SESSION_CONTEXT: u32 = 1027;
/// Frozen Supply and Portolan rows, each with its own move generation.
pub const SUPPLY_PORTOLAN: u32 = 1030;
/// Provisional account registry snapshot. No release writes this format.
pub const ACCOUNT_REGISTRY: u32 = 1041;
/// Completed moves and the minimum reader for starting without the main Store.
pub const HOME_START: u32 = 1036;
/// Everything that writes notices.
pub const NOTICE_WRITERS: &[u32] = &[WORK];

/// Owner-scoped dispatch holds. No release writes this format.
pub const DISPATCH_HOLDS: u32 = 1034;

/// Offline Controller settings. No released writer.
pub const RETAINED_SETTINGS: u32 = 1042;

/// Every kind, once.
const KINDS: &[u32] = &[
    PREFERENCES,
    PLACEMENT,
    RECEIPTS,
    EXPERIMENTS,
    TRANSCRIPTS,
    LIBRARY,
    LIBRARY_ORDERS,
    NOTIFICATIONS,
    PINS,
    CATALOG,
    INCIDENTS,
    SESSIONS,
    GUARD,
    USAGE,
    ACKNOWLEDGEMENTS,
    RECORDS,
    WORK,
    SESSION_BIRTHS,
    DISPATCH_HOLDS,
    SWARM_WORKERS,
    OUTBOX,
    WIDGETS,
    PLUGIN_JOURNALS,
    CATALOG_MOVE,
    MACHINES,
    AUTH,
    HOLDS,
    OBSERVATIONS,
    QUOTA_ADMISSION,
    IMAGES,
    SESSION_CONTEXT,
    SUPPLY_PORTOLAN,
    RETAINED_SETTINGS,
    ACCOUNT_REGISTRY,
    HOME_START,
];

/// The newest format this release reads.
pub const READER: u32 = GUARD;
/// The formats this release puts in use. A newer one does not imply an older.
pub const WRITES: &[u32] = &[
    PREFERENCES,
    PLACEMENT,
    RECEIPTS,
    EXPERIMENTS,
    TRANSCRIPTS,
    LIBRARY,
    LIBRARY_ORDERS,
    NOTIFICATIONS,
    PINS,
    INCIDENTS,
    SESSIONS,
    GUARD,
];
/// The newest of `WRITES`; 0 while there is none.
pub const WRITER: u32 = newest(WRITES);
const _: () = assert!(WRITER <= READER, "a release reads every format it writes");
const _: () = assert!(
    READER < PROVISIONAL && WRITER < PROVISIONAL,
    "a provisional format is in no release"
);
const _: () = assert!(
    is_sequence(KINDS, READER),
    "the released formats are 2 to READER, and no two kinds have the same"
);

/// Whether the kinds that a reader has are numbered without a gap after the
/// unused format 1, the others are provisional, and no number comes twice.
const fn is_sequence(kinds: &[u32], reader: u32) -> bool {
    let (mut released, mut at) = (0, 0);
    while at < kinds.len() {
        let kind = kinds[at];
        if kind <= reader {
            released += 1;
        }
        if kind < 2 || (kind > reader && kind < PROVISIONAL) {
            return false;
        }
        let mut other = 0;
        while other < at {
            if kinds[other] == kind {
                return false;
            }
            other += 1;
        }
        at += 1;
    }
    released + 1 == reader
}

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

/// `inspect` for a release that reads every format up to `reader`.
#[must_use]
pub fn inspect_as(home: &Path, reader: u32) -> LedgerState {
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

pub(crate) fn has_table(db: &Connection, name: &str) -> Result<bool> {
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

/// Whether the host says that a release ran which moves sessions to actors. A
/// damaged record says so too, once this release reads such a ledger.
#[must_use]
pub fn moved_sessions(floor: &Path) -> bool {
    moved_to(reader_floor(floor), floor_recorded(floor), READER)
}

const fn moved_to(floor: u32, recorded: bool, reader: u32) -> bool {
    floor >= SESSIONS || (floor == 0 && recorded && reader >= SESSIONS)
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
