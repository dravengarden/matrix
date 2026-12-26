//! Whether a database file was put back from a copy.
//!
//! A copy made by the backup says itself that it is one: it carries
//! [`SNAPSHOT_ID`] as `application_id` and names its snapshot in
//! `snapshot_origin`. The live file never does. Any other copy is recognised by
//! its start counter: each start of the Controller counts up in the file and
//! writes the same value to a witness beside the Home ledger, which no backup
//! contains. A file whose value is not the witness's comes from another time.
//!
//! In doubt a file was restored. The one exception is the first start with this
//! mechanism, see [`judge`]. Not seen: a copy without a mark that is put back
//! before the next start, because nothing differs then.
//!
//! This only records, it holds nothing back. A domain that has to act keeps
//! the epoch it has dealt with in its own rows and asks
//! [`Origins::restored_since`].

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context as _, Result, anyhow, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension as _, params};
use serde::{Deserialize, Serialize};

/// Backups set this SQLite `application_id` in their copies.
pub const SNAPSHOT_ID: i64 = 0x4d48_534e;

/// Beside the ledger. Not a part of `home-epoch.json`: a release from before
/// this file refuses that record when it has a field more, so a rollback would
/// not start.
pub const WITNESS: &str = "file-witness.json";
/// Around the random part of the name while a witness is being written.
const PARTIAL: (&str, &str) = (".file-witness-", ".tmp");
const SCHEMA: &str = "dravengarden.matrix.file-witness/v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DataFile {
    Main,
    Ledger,
    /// `auth.sqlite3`, once the sign-ins have moved there.
    Auth,
}

impl DataFile {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Ledger => "ledger",
            Self::Auth => "auth",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    count: i64,
    run: String,
}

/// What the witness knows about one file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    /// The last start known to be in the file.
    last: Option<Start>,
    /// Written before the file is, so a crash in between is no difference.
    pending: Option<Start>,
    /// Whether the pending start found a restore.
    pending_restore: bool,
    /// The highest restore epoch given out.
    epoch: i64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Witness {
    schema: String,
    /// Whether a file without a start counter and without an entry is accepted.
    /// Kept from when the witness was made, so that the file observed first
    /// does not settle it for the others.
    introduces: bool,
    files: BTreeMap<String, Entry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    /// The file carries the mark of a backup.
    Snapshot,
    /// Its last start is not the one the witness has.
    OtherRun,
    /// There is nothing to compare it with.
    NoWitness,
}

impl Cause {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Snapshot => "snapshot",
            Self::OtherRun => "other_run",
            Self::NoWitness => "no_witness",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finding {
    /// The same file as at the last start.
    Continued,
    /// The first start with this mechanism, or a new file.
    Introduced,
    Restored(Cause),
}

impl Finding {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Continued => "continued",
            Self::Introduced => "introduced",
            Self::Restored(_) => "restored",
        }
    }
}

struct InFile {
    marked: bool,
    /// Without any table of its own yet.
    empty: bool,
    start: Option<Start>,
}

enum Known {
    /// No witness, or it has nothing about this file. `introduces` says that
    /// the witness was made while this Home was in use from before there was
    /// one (`home-epoch.json` exists), or was only being set up.
    NoEntry {
        introduces: bool,
    },
    Unreadable,
    Entry(Entry),
}

/// The rule. A file without a start counter is accepted only while nothing says
/// that it should have one: it is new, or the witness was only now made in a
/// Home that has its epoch record, or that is being set up. Everything else that
/// does not match was restored.
fn judge(file: &InFile, known: &Known) -> Finding {
    if file.marked {
        return Finding::Restored(Cause::Snapshot);
    }
    match (known, &file.start) {
        (Known::Entry(entry), Some(start))
            if entry.last.as_ref() == Some(start) || entry.pending.as_ref() == Some(start) =>
        {
            Finding::Continued
        }
        // The first start did not get as far as writing the file.
        (Known::Entry(entry), None) if entry.last.is_none() && !entry.pending_restore => {
            Finding::Introduced
        }
        (Known::Entry(_), _) => Finding::Restored(Cause::OtherRun),
        (Known::NoEntry { introduces }, None) if *introduces || file.empty => Finding::Introduced,
        _ => Finding::Restored(Cause::NoWitness),
    }
}

/// The last restore recorded in a file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Restore {
    pub epoch: i64,
    pub at_ms: i64,
    pub cause: String,
    pub snapshot_id: Option<String>,
    pub snapshot_taken_at_ms: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Observed {
    finding: Finding,
    starts: i64,
    last_restore: Option<Restore>,
}

/// What this start found out about each file.
#[derive(Default)]
pub struct Origins {
    dir: OnceLock<PathBuf>,
    files: parking_lot::Mutex<BTreeMap<DataFile, Observed>>,
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) seeded_main: AtomicBool,
    main_was_locked: AtomicBool,
}

impl Origins {
    /// `dir` is the Home's state directory. Without one nothing is observed.
    pub fn locate(&self, dir: PathBuf) {
        let _ = self.dir.set(dir);
    }

    /// Whether `file` was restored after the restore epoch `dealt_with`
    /// (`None`: never dealt with one). Equality decides, not order: a restore
    /// can bring an older epoch back. A file nobody observed counts as restored.
    #[must_use]
    pub fn restored_since(&self, file: DataFile, dealt_with: Option<i64>) -> bool {
        self.files.lock().get(&file).is_none_or(|observed| {
            observed.last_restore.as_ref().map(|restore| restore.epoch) != dealt_with
        })
    }

    /// What a domain stores once it has dealt with the last restore of `file`.
    /// `None` when nobody observed the file: then there is nothing to store.
    #[must_use]
    pub fn last_restore(&self, file: DataFile) -> Option<Option<i64>> {
        let files = self.files.lock();
        let last = files.get(&file)?.last_restore.as_ref();
        Some(last.map(|restore| restore.epoch))
    }

    /// Whether a start of this Service should have observed `file`. Without a
    /// Home there is no ledger.
    #[must_use]
    pub fn expects(&self, file: DataFile) -> bool {
        file == DataFile::Main || self.dir.get().is_some()
    }

    /// The Home's state directory, where the witness is.
    pub(crate) fn directory(&self) -> Option<&Path> {
        self.dir.get().map(PathBuf::as_path)
    }

    /// Whether the main Store is unobserved only because something else had it
    /// locked. That says nothing about a restore.
    #[must_use]
    pub fn main_was_locked(&self) -> bool {
        self.main_was_locked.load(Ordering::Acquire)
            && !self.files.lock().contains_key(&DataFile::Main)
    }

    /// Say that `file` was observed and when it was last restored.
    #[cfg(any(test, feature = "test-support"))]
    pub fn suppose(&self, file: DataFile, last_restore: Option<i64>) {
        let last_restore = last_restore.map(|epoch| Restore {
            epoch,
            at_ms: epoch,
            cause: Cause::Snapshot.as_str().to_owned(),
            snapshot_id: None,
            snapshot_taken_at_ms: None,
        });
        let observed = Observed {
            finding: Finding::Continued,
            starts: 1,
            last_restore,
        };
        self.files.lock().insert(file, observed);
    }

    /// Say that nobody observed `file`.
    #[cfg(any(test, feature = "test-support"))]
    pub fn forget(&self, file: DataFile) {
        self.files.lock().remove(&file);
    }

    #[must_use]
    pub fn report(&self) -> serde_json::Value {
        let files = self.files.lock();
        let auth = files
            .contains_key(&DataFile::Auth)
            .then_some(DataFile::Auth);
        [DataFile::Main, DataFile::Ledger]
            .into_iter()
            .chain(auth)
            .map(|file| {
                let value = files.get(&file).map_or_else(
                    || serde_json::json!({"status": "unobserved"}),
                    |observed| {
                        serde_json::json!({
                            "status": observed.finding.as_str(),
                            "starts": observed.starts,
                            "last_restore": observed.last_restore,
                        })
                    },
                );
                (file.as_str().to_owned(), value)
            })
            .collect::<serde_json::Map<_, _>>()
            .into()
    }

    /// Observe the main Store in the SQLite file at `path`, before anything
    /// else writes to it. Never stops the start.
    pub fn observe_main(&self, path: &Path) {
        let observe = |dir: &Path| -> Result<()> {
            if main_precedes_home(path, dir)? {
                make_home(dir)?;
            }
            // The pool of the Store already has this file open. That is safe
            // only because rusqlite and sqlx link the same SQLite library
            // (one `libsqlite3-sys` in `cargo tree -i libsqlite3-sys`), which
            // knows all connections of the process. With a second copy of the
            // library, closing this one would drop the POSIX locks of the pool.
            let mut db = Connection::open(path)?;
            db.busy_timeout(std::time::Duration::from_secs(15))?;
            // Only counts while the file is empty; as the Store opens it.
            db.execute_batch("PRAGMA auto_vacuum=INCREMENTAL; PRAGMA synchronous=FULL")?;
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let empty = !has_table(&tx, "_sqlx_migrations")?;
            // A test template supplies the schema before the first origin observation.
            #[cfg(any(test, feature = "test-support"))]
            let empty = empty || self.seeded_main.load(Ordering::Relaxed);
            let marked = is_marked(&tx)?;
            let observed = self.observe(&tx, DataFile::Main, marked, empty, now_ms())?;
            tx.commit()?;
            self.committed(DataFile::Main, observed);
            Ok(())
        };
        if let Some(dir) = self.dir.get()
            && let Err(error) = observe(dir)
        {
            self.main_was_locked
                .store(is_lock(&error), Ordering::Release);
            unobserved(DataFile::Main, &error);
        }
    }

    /// Observe the ledger inside the transaction that opens it. An error
    /// changes nothing in it. Call [`Self::committed`] with the result.
    pub(crate) fn observe_ledger(
        &self,
        tx: &Connection,
        marked: bool,
        empty: bool,
    ) -> Option<Observation> {
        self.dir.get()?;
        let observe = || -> Result<Observation> {
            tx.execute_batch("SAVEPOINT file_origin")?;
            let observed = self.observe(tx, DataFile::Ledger, marked, empty, now_ms());
            if observed.is_err() {
                tx.execute_batch("ROLLBACK TO file_origin")?;
            }
            tx.execute_batch("RELEASE file_origin")?;
            observed
        };
        observe()
            .inspect_err(|error| unobserved(DataFile::Ledger, error))
            .ok()
    }

    /// Observe the file with the sign-ins inside a transaction on it, which an
    /// error has to end. Call [`Self::committed`] with the result.
    pub(crate) fn observe_auth(&self, tx: &Connection, empty: bool) -> Result<Observation> {
        self.observe(tx, DataFile::Auth, is_marked(tx)?, empty, now_ms())
    }

    /// Judge the file, record the result in it and announce the new start to
    /// the witness.
    fn observe(
        &self,
        tx: &Connection,
        file: DataFile,
        marked: bool,
        empty: bool,
        now_ms: i64,
    ) -> Result<Observation> {
        let dir = self.dir.get().context("no Home state directory")?;
        let marked = marked || has_table(tx, "snapshot_origin")?;
        let snapshot = if has_table(tx, "snapshot_origin")? {
            tx.query_row("SELECT id, taken_at_ms FROM snapshot_origin", [], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .optional()?
        } else {
            None
        };
        let start = last_start(tx)?;
        let (mut witness, known) = read(dir, file)?;
        let in_file = InFile {
            marked,
            empty,
            start,
        };
        let finding = judge(&in_file, &known);
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS file_start(
                 id INTEGER PRIMARY KEY CHECK(id=1), count INTEGER NOT NULL, run TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS file_restores(
                 epoch INTEGER PRIMARY KEY, at_ms INTEGER NOT NULL, cause TEXT NOT NULL,
                 snapshot_id TEXT, snapshot_taken_at_ms INTEGER);",
        )?;
        let mut entry = match known {
            Known::Entry(entry) => entry,
            _ => Entry::default(),
        };
        if let Finding::Restored(cause) = finding {
            let recorded: i64 = tx.query_row(
                "SELECT coalesce(max(epoch),0) FROM file_restores",
                [],
                |row| row.get(0),
            )?;
            // The time keeps an epoch from being given out twice when both the
            // file and the witness have forgotten it.
            let epoch = recorded.max(entry.epoch).saturating_add(1).max(now_ms);
            let (id, taken_at_ms) = snapshot.unzip();
            tx.execute(
                "INSERT INTO file_restores VALUES(?,?,?,?,?)",
                params![epoch, now_ms, cause.as_str(), id, taken_at_ms],
            )?;
            entry.epoch = epoch;
        }
        let next = Start {
            count: in_file
                .start
                .iter()
                .chain(&entry.last)
                .chain(&entry.pending)
                .map(|start| start.count)
                .max()
                .unwrap_or(0)
                .saturating_add(1),
            run: format!("{:032x}", rand::random::<u128>()),
        };
        tx.execute(
            "INSERT INTO file_start VALUES(1,?1,?2)
             ON CONFLICT(id) DO UPDATE SET count=excluded.count, run=excluded.run",
            params![next.count, next.run],
        )?;
        // The mark goes in the transaction that records what it said.
        tx.pragma_update(None, "application_id", 0)?;
        tx.execute_batch("DROP TABLE IF EXISTS snapshot_origin")?;
        let last_restore = tx
            .query_row(
                "SELECT epoch, at_ms, cause, snapshot_id, snapshot_taken_at_ms
                 FROM file_restores ORDER BY epoch DESC LIMIT 1",
                [],
                |row| {
                    Ok(Restore {
                        epoch: row.get(0)?,
                        at_ms: row.get(1)?,
                        cause: row.get(2)?,
                        snapshot_id: row.get(3)?,
                        snapshot_taken_at_ms: row.get(4)?,
                    })
                },
            )
            .optional()?;
        if finding == Finding::Continued {
            entry.last = in_file.start;
        }
        entry.pending = Some(next.clone());
        entry.pending_restore = matches!(finding, Finding::Restored(_));
        witness.files.insert(file.as_str().to_owned(), entry);
        write(dir, &witness)?;
        Ok(Observation(Observed {
            finding,
            starts: next.count,
            last_restore,
        }))
    }

    /// The transaction that `observation` was made in is durable.
    pub(crate) fn committed(&self, file: DataFile, observation: Observation) {
        let Observation(observed) = observation;
        if let Finding::Restored(cause) = observed.finding {
            tracing::warn!(
                file = file.as_str(),
                cause = cause.as_str(),
                restore = ?observed.last_restore,
                "A database file was restored; recorded only"
            );
        } else {
            tracing::info!(
                file = file.as_str(),
                finding = observed.finding.as_str(),
                starts = observed.starts,
                "Checked where a database file comes from"
            );
        }
        self.files.lock().insert(file, observed);
        // Until this is written the pending start says the same.
        let settle = || -> Result<()> {
            let dir = self.dir.get().context("no Home state directory")?;
            let (mut witness, known) = read(dir, file)?;
            let Known::Entry(mut entry) = known else {
                anyhow::bail!("the witness lost its entry");
            };
            entry.last = entry.pending.take();
            entry.pending_restore = false;
            witness.files.insert(file.as_str().to_owned(), entry);
            write(dir, &witness)
        };
        if let Err(error) = settle() {
            tracing::warn!(file = file.as_str(), error = %format!("{error:#}"), "the file witness was not settled");
        }
    }
}

/// A result that counts only once its transaction is committed.
pub(crate) struct Observation(Observed);

impl Observation {
    /// The restore that this start found.
    pub(crate) fn restore(&self) -> Option<&Restore> {
        let Observed {
            finding,
            last_restore,
            ..
        } = &self.0;
        last_restore
            .as_ref()
            .filter(|_| matches!(finding, Finding::Restored(_)))
    }
}

fn is_lock(error: &anyhow::Error) -> bool {
    let code = error
        .downcast_ref::<rusqlite::Error>()
        .and_then(rusqlite::Error::sqlite_error_code);
    matches!(
        code,
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
    )
}

fn unobserved(file: DataFile, error: &anyhow::Error) {
    tracing::error!(
        file = file.as_str(),
        error = %format!("{error:#}"),
        "could not check where a database file comes from; it counts as restored"
    );
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Whether the file at `path` is a copy that no Controller has opened yet. Writes
/// nothing. An unread log beside it counts as a use.
pub(crate) fn is_backup(path: &Path) -> Result<bool> {
    let mut log = path.as_os_str().to_owned();
    log.push("-wal");
    if std::fs::metadata(log).is_ok_and(|log| log.len() > 0) {
        return Ok(false);
    }
    // Without a log there is nothing to share, and no file is created beside it.
    let mut uri = url::Url::from_file_path(path).map_err(|()| anyhow!("no path of a file"))?;
    uri.set_query(Some("mode=ro&immutable=1"));
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI;
    let db = Connection::open_with_flags(uri.as_str(), flags)?;
    is_marked(&db)
}

fn is_marked(db: &Connection) -> Result<bool> {
    let id: i64 = db.pragma_query_value(None, "application_id", |row| row.get(0))?;
    Ok(id == SNAPSHOT_ID)
}

pub(crate) fn has_table(db: &Connection, name: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?)",
        [name],
        |row| row.get(0),
    )?)
}

fn last_start(db: &Connection) -> Result<Option<Start>> {
    if !has_table(db, "file_start")? {
        return Ok(None);
    }
    Ok(db
        .query_row("SELECT count, run FROM file_start", [], |row| {
            Ok(Start {
                count: row.get(0)?,
                run: row.get(1)?,
            })
        })
        .optional()?)
}

/// The epoch of the last restore that a start has recorded in the file.
pub(crate) fn recorded_restore(db: &Connection) -> Result<Option<i64>> {
    if !has_table(db, "file_restores")? {
        return Ok(None);
    }
    Ok(db.query_row("SELECT max(epoch) FROM file_restores", [], |row| row.get(0))?)
}

/// Whether the ledger `db` in `dir` was put back from a copy after the restore epoch
/// `dealt_with`. Like [`Origins::restored_since`], but it also sees a restore that no
/// start has recorded yet, because the rows are read before the Home opens. Writes
/// nothing.
pub(crate) fn ledger_restored_since(
    db: &Connection,
    dir: &Path,
    dealt_with: Option<i64>,
) -> Result<bool> {
    if recorded_restore(db)? != dealt_with {
        return Ok(true);
    }
    let file = InFile {
        marked: is_marked(db)? || has_table(db, "snapshot_origin")?,
        empty: false,
        start: last_start(db)?,
    };
    let (_, known) = read(dir, DataFile::Ledger)?;
    // Nothing has ever observed it.
    let unknown = file.start.is_none() && matches!(known, Known::NoEntry { .. });
    Ok(file.marked || !unknown && matches!(judge(&file, &known), Finding::Restored(_)))
}

/// Whether the main Store at `path` was never used with a Home: `dir` is not there, no
/// start has counted in the file, and it is no copy of a backup.
fn main_precedes_home(path: &Path, dir: &Path) -> Result<bool> {
    if dir.try_exists()? {
        return Ok(false);
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(std::time::Duration::from_secs(5))?;
    let used = has_table(&db, "file_start")? || has_table(&db, "file_restores")?;
    Ok(!used && !is_marked(&db)? && !has_table(&db, "snapshot_origin")?)
}

/// Make the directory as the Home does later in this start. Without it the first start
/// could not be counted, and the second one would take the main Store for a restored one.
fn make_home(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    if let Some(parent) = dir.parent() {
        std::fs::File::open(parent)?.sync_all()?;
    }
    Ok(())
}

/// Whether an earlier start has observed a ledger in `dir`. Also when nobody can read
/// what the witness says.
pub(crate) fn had_ledger(dir: &Path) -> Result<bool> {
    let (_, known) = read(dir, DataFile::Ledger)?;
    Ok(!matches!(known, Known::NoEntry { .. }))
}

/// Whether the witness in `dir` can come from before the first start of a new
/// Home. The main Store is observed before the Home opens, so the first start
/// finds a witness in a directory that is otherwise empty. It must know nothing
/// of a ledger and must not have found the main Store restored: a Store that
/// was started with an earlier witness had a Home.
pub fn precedes_home(dir: &Path) -> Result<bool> {
    let bytes = std::fs::read(dir.join(WITNESS)).context("reading the file witness")?;
    Ok(
        serde_json::from_slice::<Witness>(&bytes).is_ok_and(|witness| {
            witness.schema == SCHEMA
                && witness.introduces
                && witness
                    .files
                    .iter()
                    .all(|(file, entry)| file == DataFile::Main.as_str() && entry.epoch == 0)
        }),
    )
}

/// Whether `name` is left from a write of the witness that was interrupted.
#[must_use]
pub fn is_partial_witness(name: &str) -> bool {
    name.starts_with(PARTIAL.0) && name.ends_with(PARTIAL.1)
}

/// The witness to continue, and what it says about `file`. An unreadable one is
/// replaced by one that introduces nothing, so the other files count as
/// restored as well.
fn read(dir: &Path, file: DataFile) -> Result<(Witness, Known)> {
    let empty = |introduces| Witness {
        schema: SCHEMA.to_owned(),
        introduces,
        files: BTreeMap::new(),
    };
    let bytes = match std::fs::read(dir.join(WITNESS)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let introduces = dir.join("home-epoch.json").try_exists()?
                || !dir.join("home.sqlite3").try_exists()?;
            return Ok((empty(introduces), Known::NoEntry { introduces }));
        }
        Err(error) => return Err(error).context("reading the file witness"),
    };
    let Some(witness) = serde_json::from_slice::<Witness>(&bytes)
        .ok()
        .filter(|witness| witness.schema == SCHEMA)
    else {
        return Ok((empty(false), Known::Unreadable));
    };
    let known = witness.files.get(file.as_str()).map_or(
        Known::NoEntry {
            introduces: witness.introduces,
        },
        |entry| Known::Entry(entry.clone()),
    );
    Ok((witness, known))
}

fn write(dir: &Path, witness: &Witness) -> Result<()> {
    ensure!(dir.is_dir(), "the Home state directory is missing");
    let mut file = tempfile::Builder::new()
        .prefix(PARTIAL.0)
        .suffix(PARTIAL.1)
        .tempfile_in(dir)?;
    file.write_all(&serde_json::to_vec(witness)?)?;
    file.as_file().sync_all()?;
    file.persist(dir.join(WITNESS))?;
    std::fs::File::open(dir)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
#[path = "file_origin_tests.rs"]
mod tests;
