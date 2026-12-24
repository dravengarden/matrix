//! `auth.sqlite3`: the sign-ins, devices, tokens, passkeys and push
//! subscriptions in a file of their own (`specs/changes/chg-n24pzc-hub-sunset`,
//! "Moving auth"). A start asks for it; nothing moves them there yet.
//!
//! A mark in the main Store and the ID in the file name the same move. Only then
//! the file is used. Anything else is [`Place::Lost`], and every check refuses;
//! the rows left behind are never asked again.
//!
//! Rows, digests and hashes never enter an error or a log, only counts.

use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension as _, Transaction, TransactionBehavior};
use sha2::{Digest as _, Sha256};

use super::admin;
use crate::file_origin::{DataFile, Origins, has_table};
use crate::store::ledger_place::MARKS;

/// A file of a newer format is not read.
const FORMAT: i64 = 1;
const SCHEMA: &str = include_str!("file.sql");
/// Which of the marks in [`MARKS`] is this one.
const NAME: &str = "auth";
/// In `auth_owed`: the journal has to learn that a restore ended the push
/// subscriptions.
pub(super) const RESTORED: &str = "restored";

/// What moves, each after the tables it refers to.
pub(in crate::store) const TABLES: [&str; 22] = [
    "users",
    "user_sessions",
    "user_devices",
    "user_device_refresh_tokens",
    "user_api_tokens",
    "user_passkeys",
    "admin_passkeys",
    "external_passkey_ceremonies",
    "oidc_logout_jtis",
    "core_security_authority",
    "auth_audit_events",
    "active_client_leases",
    "capacity_waiters",
    "browser_device_bindings",
    "cardea_operations",
    "cardea_operation_capacity",
    "cardea_v4_intents",
    "cardea_v4_logins",
    "cardea_v4_proofs",
    "web_push_subscriptions",
    "web_push_subscription_capabilities",
    "automation_notification_prefs",
];

/// What a restore of the file ends: whoever was signed in signs in again
/// (decided by the owner on 2026-12-24). Passwords and passkeys stay.
const VOID: [(&str, &str); 7] = [
    ("sign_ins", "DELETE FROM user_sessions"),
    ("devices", "DELETE FROM user_devices"),
    ("api_tokens", "DELETE FROM user_api_tokens"),
    ("clients", "DELETE FROM active_client_leases"),
    ("waiting_clients", "DELETE FROM capacity_waiters"),
    // Begun with a sign-in of then.
    (
        "passkey_ceremonies",
        "DELETE FROM external_passkey_ceremonies",
    ),
    // They end with the sign-in that enrolled them.
    ("push_subscriptions", "DELETE FROM web_push_subscriptions"),
];

/// Why the sign-ins are in no place that can be trusted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lost {
    /// They moved, and the file is gone.
    Missing,
    /// It is a link, no plain file, or others can read or write it.
    NotPrivate,
    /// It cannot be opened, or SQLite finds damage in it.
    Unreadable,
    /// It is a database, but not this one.
    Foreign,
    NewerFormat,
    /// The main Store and the file are of different moves.
    OtherMove,
    /// The file has a move that the main Store does not know, so the main Store
    /// is a copy from before it.
    Unmarked,
    /// Whether it was restored cannot be told.
    UnknownOrigin,
    /// The main Store does not say whether they moved.
    UnknownMark,
}

impl Lost {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::NotPrivate => "not_private",
            Self::Unreadable => "unreadable",
            Self::Foreign => "foreign",
            Self::NewerFormat => "newer_format",
            Self::OtherMove => "other_move",
            Self::Unmarked => "unmarked",
            Self::UnknownOrigin => "unknown_origin",
            Self::UnknownMark => "unknown_mark",
        }
    }
}

/// What the start ended because the file was restored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Voided {
    /// When the backup was taken, if it says so.
    pub backup_at_ms: Option<i64>,
    pub rows: Vec<(&'static str, usize)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// Where they always were.
    Main,
    File {
        voided: Option<Voided>,
    },
    Lost(Lost),
}

/// The points at which a test ends the process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::store) enum Step {
    Marked,
    Created,
    Copied,
    Committed,
    Completed,
    Removed,
    Voided,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Mark {
    Moving(String),
    Moved(String),
}

impl Mark {
    fn parse(text: &str) -> Result<Self> {
        match text.split_once(' ') {
            Some(("moving", id)) => Ok(Self::Moving(id.to_owned())),
            Some(("moved", id)) => Ok(Self::Moved(id.to_owned())),
            _ => bail!("the mark of the sign-ins is of an unknown kind"),
        }
    }

    fn text(&self) -> String {
        match self {
            Self::Moving(id) => format!("moving {id}"),
            Self::Moved(id) => format!("moved {id}"),
        }
    }
}

enum Found {
    Nothing,
    /// Created by a move that did not commit.
    Unfinished,
    Move(String),
}

/// The main Store and the file beside it.
pub struct AuthFile<'a> {
    main: PathBuf,
    path: PathBuf,
    origins: &'a Origins,
    reached: &'a dyn Fn(Step),
}

impl<'a> AuthFile<'a> {
    /// `main` is the SQLite file of the main Store.
    #[must_use]
    pub fn beside(main: &Path, origins: &'a Origins) -> Self {
        // The directory may be reached through a link, the file must not be one.
        let dir = main.parent().and_then(|dir| dir.canonicalize().ok());
        Self {
            main: main.to_owned(),
            path: dir.map_or_else(
                || main.with_file_name("auth.sqlite3"),
                |dir| dir.join("auth.sqlite3"),
            ),
            origins,
            reached: &|_| {},
        }
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    #[cfg(test)]
    pub(in crate::store) fn reaching(mut self, reached: &'a dyn Fn(Step)) -> Self {
        self.reached = reached;
        self
    }

    /// Find out where the sign-ins are, once at each start and before a request
    /// is served. Ends a move that a crash interrupted, and signs everybody out
    /// if the file was restored, the administrators also if the main Store was.
    ///
    /// # Errors
    /// When the main Store cannot be opened, still has sign-ins of an administrator
    /// that a restore ends, or was locked when the start looked where it comes from.
    /// The start must not go on then.
    pub fn locate(&self) -> Result<Place> {
        let mut main = self.open_main()?;
        let place = match self.settle(&mut main) {
            Ok(Ok(false)) => Place::Main,
            Ok(Ok(true)) => match self.open() {
                Ok(voided) => Place::File { voided },
                Err(lost) => Place::Lost(lost),
            },
            Ok(Err(lost)) => Place::Lost(lost),
            Err(error) => {
                tracing::error!(error = %format!("{error:#}"), "cannot tell whether the sign-ins have moved");
                Place::Lost(Lost::UnknownMark)
            }
        };
        if place != Place::Main {
            ensure_not_locked(self.origins)?;
            #[cfg(any(test, feature = "test-support"))]
            crate::store::preferences::faults::hit("before administrators sign in again")?;
            admin::end_after_a_restore(&mut main, self.origins)?;
        }
        match &place {
            Place::Main => {}
            Place::File { voided: None } => tracing::info!("the sign-ins are in their own file"),
            Place::File {
                voided: Some(voided),
            } => tracing::warn!(
                backup_at_ms = voided.backup_at_ms,
                ended = ?voided.rows,
                "The file with the sign-ins was restored: everybody signs in again. \
                 Passwords, passkeys and disabled users are those of the backup"
            ),
            Place::Lost(lost) => tracing::error!(
                reason = lost.as_str(),
                "the sign-ins are unavailable; every request with one is refused"
            ),
        }
        Ok(place)
    }

    /// Move everything into a new file. Only at the request of the owner, at a
    /// start, while nothing else has the main Store open. Afterwards
    /// [`Self::locate`] says where the sign-ins are, also after an error.
    ///
    /// It waits for the write lock and blocks its thread: call it between
    /// `Store::migrate` and `Store::locate_auth`, before any background work,
    /// and with `spawn_blocking`. A transaction that was dropped rolls back on
    /// the runtime, which must stay free for that.
    ///
    /// # Errors
    /// When they have moved already, when the copy is not equal, or when a file
    /// cannot be written. Unless the copy was committed, all stays in the main Store.
    pub fn relocate(&self) -> Result<Vec<(&'static str, u64)>> {
        let mut main = self.open_main()?;
        ensure!(
            matches!(self.settle(&mut main)?, Ok(false)),
            "the sign-ins are not in the main Store"
        );
        ensure_not_locked(self.origins)?;
        let id = format!("{:032x}", rand::random::<u128>());
        let moved = self.copy(&mut main, &id);
        if moved.is_err() {
            // As the next start would. Its own error would only hide the first.
            if let Err(error) = self.settle(&mut main) {
                tracing::error!(error = %format!("{error:#}"), "a move of the sign-ins was not ended");
            }
        }
        moved
    }

    fn copy(&self, main: &mut Connection, id: &str) -> Result<Vec<(&'static str, u64)>> {
        self.write_auth_mark(main, Some(&Mark::Moving(id.to_owned())))?;
        (self.reached)(Step::Marked);
        self.create()?;
        (self.reached)(Step::Created);
        let mut db = self.open_file()?;
        db.execute("ATTACH ?1 AS old", [read_only_uri(&self.main)?])?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(SCHEMA)?;
        tx.execute_batch(
            "CREATE TABLE auth_file(
                 id INTEGER PRIMARY KEY CHECK(id=1), format INTEGER NOT NULL,
                 move_id TEXT NOT NULL, moved_at_ms INTEGER NOT NULL);
             -- What a commit here still owes the journal in the main Store.
             CREATE TABLE auth_owed(
                 owner_user_id TEXT NOT NULL, operation_id TEXT NOT NULL,
                 audit TEXT NOT NULL, PRIMARY KEY(owner_user_id, operation_id));",
        )?;
        tx.execute(
            "INSERT INTO auth_file VALUES(1,?1,?2,?3)",
            (FORMAT, id, chrono::Utc::now().timestamp_millis()),
        )?;
        let mut counts = Vec::with_capacity(TABLES.len());
        for table in TABLES {
            counts.push((table, copy_table(&tx, table)?));
        }
        ensure!(sound(&tx)?, "the new file has rows that refer to nothing");
        let observed = self.origins.observe_auth(&tx, true)?;
        (self.reached)(Step::Copied);
        tx.commit()?;
        (self.reached)(Step::Committed);
        self.origins.committed(DataFile::Auth, observed);
        self.write_auth_mark(main, Some(&Mark::Moved(id.to_owned())))?;
        (self.reached)(Step::Completed);
        tracing::info!(rows = ?counts, "The sign-ins moved to their own file; all tables are equal");
        Ok(counts)
    }

    /// Whether the file has them. Ends a move that was interrupted.
    fn settle(&self, main: &mut Connection) -> Result<Result<bool, Lost>> {
        let mark = mark(main)?;
        let found = match self.look() {
            Ok(found) => found,
            Err(lost) => return Ok(Err(lost)),
        };
        Ok(match (mark, found) {
            (Some(Mark::Moved(marked)), Found::Move(id)) if marked == id => Ok(true),
            (Some(Mark::Moving(marked)), Found::Move(id)) if marked == id => {
                self.write_auth_mark(main, Some(&Mark::Moved(id)))?;
                (self.reached)(Step::Completed);
                Ok(true)
            }
            (Some(_), Found::Move(_)) => Err(Lost::OtherMove),
            (None, Found::Move(_)) => Err(Lost::Unmarked),
            (Some(Mark::Moved(_)), _) => Err(Lost::Missing),
            (Some(Mark::Moving(_)), _) => {
                // Nobody could sign in or out meanwhile. The file goes first, so
                // that none is left without a mark.
                drop_unfinished_file(&self.path)?;
                (self.reached)(Step::Removed);
                self.write_auth_mark(main, None)?;
                Ok(false)
            }
            (None, _) => Ok(false),
        })
    }

    /// Open the file at a start: check it, find out whether it was restored, and
    /// then sign everybody out, in the commit that forgets that it was one.
    fn open(&self) -> Result<Option<Voided>, Lost> {
        let observe = || -> Result<Option<Voided>> {
            let mut db = self.open_file()?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let observed = self.origins.observe_auth(&tx, false)?;
            let voided = observed
                .restore()
                .map(|restore| void(&tx, restore.snapshot_taken_at_ms))
                .transpose()?;
            (self.reached)(Step::Voided);
            tx.commit()?;
            self.origins.committed(DataFile::Auth, observed);
            Ok(voided)
        };
        observe().map_err(|error| {
            tracing::error!(error = %format!("{error:#}"), "cannot tell where the file with the sign-ins comes from");
            Lost::UnknownOrigin
        })
    }

    /// What kind of file is there. Changes no row and no table.
    fn look(&self) -> Result<Found, Lost> {
        let metadata = match std::fs::symlink_metadata(&self.path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Found::Nothing);
            }
            Err(error) => return Err(unreadable(&error.into())),
        };
        let own = metadata.uid() == rustix::process::geteuid().as_raw();
        if !metadata.is_file() || !own || metadata.mode() & 0o077 != 0 {
            return Err(Lost::NotPrivate);
        }
        let read = || -> Result<Result<Found, Lost>> {
            let db = self.open_file()?;
            if !has_table(&db, "auth_file")? {
                let empty: bool = db.query_row(
                    "SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema)",
                    [],
                    |row| row.get(0),
                )?;
                return Ok(if empty {
                    Ok(Found::Unfinished)
                } else {
                    Err(Lost::Foreign)
                });
            }
            let row: Option<(i64, String)> = db
                .query_row("SELECT format, move_id FROM auth_file", [], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })
                .optional()?;
            let (format, id) = row.context("the file does not name its move")?;
            if format > FORMAT {
                return Ok(Err(Lost::NewerFormat));
            }
            ensure!(sound(&db)?, "SQLite finds damage in the file");
            Ok(Ok(Found::Move(id)))
        };
        read().unwrap_or_else(|error| Err(unreadable(&error)))
    }

    fn write_auth_mark(&self, main: &mut Connection, mark: Option<&Mark>) -> Result<()> {
        let tx = main.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM agent_api_operations
         WHERE owner_user_id=?1 AND parent_session_id='' AND operation_id=?2",
            [MARKS, NAME],
        )?;
        if let Some(mark) = mark {
            tx.execute(
                "INSERT INTO agent_api_operations
             (owner_user_id,parent_session_id,operation_id,request_hash,created_at_ms)
             VALUES(?1,'',?2,?3,0)",
                [MARKS, NAME, &mark.text()],
            )?;
        }
        match mark {
            Some(Mark::Moving(_)) => admin::remember_at_move(&tx, self.origins)?,
            Some(Mark::Moved(_)) => {}
            None => admin::forget_with_the_mark(&tx)?,
        }
        for table in TABLES {
            for change in fenced(table) {
                let trigger = format!("{table}_moved_{}", change.to_lowercase());
                tx.execute_batch(&if mark.is_some() {
                    format!(
                        "CREATE TRIGGER IF NOT EXISTS {trigger} BEFORE {change} ON {table}
                     BEGIN SELECT RAISE(ABORT,'the sign-ins have moved to auth.sqlite3'); END"
                    )
                } else {
                    format!("DROP TRIGGER IF EXISTS {trigger}")
                })?;
            }
        }
        Ok(tx.commit()?)
    }

    fn open_main(&self) -> Result<Connection> {
        // One SQLite library in the process, see `file_origin::observe_main`.
        let db = Connection::open_with_flags(&self.main, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .context("opening the main Store")?;
        db.busy_timeout(Duration::from_secs(15))?;
        db.execute_batch("PRAGMA synchronous=FULL")?;
        Ok(db)
    }

    /// Open the file that is there, as the main Store is opened.
    fn open_file(&self) -> Result<Connection> {
        let db = Connection::open_with_flags(
            &self.path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_URI
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.busy_timeout(Duration::from_secs(15))?;
        db.execute_batch("PRAGMA auto_vacuum=INCREMENTAL")?;
        let journal: String =
            db.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))?;
        ensure!(journal == "wal", "the file has no write-ahead log");
        db.execute_batch("PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON")?;
        Ok(db)
    }

    /// An empty file that only this user can read, also in its directory.
    fn create(&self) -> Result<()> {
        if matches!(self.look(), Ok(Found::Unfinished)) {
            drop_unfinished_file(&self.path)?;
        }
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&self.path)
            .and_then(|file| file.sync_all())
            .context("creating the file for the sign-ins")?;
        sync_auth_directory(&self.path)
    }
}

/// Only for a file without any table.
fn drop_unfinished_file(path: &Path) -> Result<()> {
    for suffix in ["-wal", "-shm", ""] {
        let mut name = path.to_owned().into_os_string();
        name.push(suffix);
        match std::fs::remove_file(name) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(error).context("removing the unfinished file");
            }
            _ => {}
        }
    }
    sync_auth_directory(path)
}

fn sync_auth_directory(path: &Path) -> Result<()> {
    let dir = path.parent().context("the file has no directory")?;
    Ok(std::fs::File::open(dir)?.sync_all()?)
}

fn unreadable(error: &anyhow::Error) -> Lost {
    tracing::error!(error = %format!("{error:#}"), "the file with the sign-ins cannot be read");
    Lost::Unreadable
}

fn read_only_uri(path: &Path) -> Result<String> {
    // The connection follows no link, for an attached file as well.
    let path = path.canonicalize()?;
    let mut uri = url::Url::from_file_path(path).map_err(|()| anyhow!("no path of a file"))?;
    uri.set_query(Some("mode=ro"));
    Ok(uri.into())
}

/// Without damage and without a row that refers to a missing one.
fn sound(db: &Connection) -> Result<bool> {
    let check: String = db.query_row("PRAGMA main.quick_check(1)", [], |row| row.get(0))?;
    let mut dangling = db.prepare("PRAGMA main.foreign_key_check")?;
    Ok(check == "ok" && !dangling.exists([])?)
}

fn mark(main: &Connection) -> Result<Option<Mark>> {
    // Before its first migration it has no table, and nothing has moved.
    if !has_table(main, "agent_api_operations")? {
        return Ok(None);
    }
    main.query_row(
        "SELECT request_hash FROM agent_api_operations
         WHERE owner_user_id=?1 AND parent_session_id='' AND operation_id=?2",
        [MARKS, NAME],
        |row| row.get::<_, String>(0),
    )
    .optional()?
    .map(|text| Mark::parse(&text))
    .transpose()
}

/// Not knowing where the main Store comes from counts as a restore, but a lock is
/// no sign of one. Then nothing is ended and nothing moves; the next start looks again.
fn ensure_not_locked(origins: &Origins) -> Result<()> {
    ensure!(
        !origins.main_was_locked(),
        "something else has the main Store locked, so the start cannot tell whether it \
         was restored; nothing was changed, end the other process and start again"
    );
    Ok(())
}

/// Which changes of the rows left behind are refused while the mark is there. A
/// user keeps a row with ID and name in the main Store, so one can still be added.
/// A deletion is never refused, and the audit loses its user by one.
fn fenced(table: &str) -> &'static [&'static str] {
    match table {
        "users" => &["UPDATE"],
        "auth_audit_events" => &["INSERT"],
        _ => &["INSERT", "UPDATE"],
    }
}

fn columns(db: &Connection, schema: &str, table: &str) -> Result<Vec<String>> {
    let mut statement =
        db.prepare("SELECT name FROM pragma_table_info(?1, ?2) ORDER BY pk=0, pk, name")?;
    let names = statement.query_map([table, schema], |row| row.get(0))?;
    Ok(names.collect::<Result<_, _>>()?)
}

/// Copy a table from the attached main Store and compare the result.
fn copy_table(tx: &Transaction<'_>, table: &str) -> Result<u64> {
    let names = columns(tx, "main", table)?;
    ensure!(
        !names.is_empty() && names == columns(tx, "old", table)?,
        "{table} has other columns in the main Store"
    );
    let list = names.join(",");
    tx.execute(
        &format!("INSERT INTO main.{table}({list}) SELECT {list} FROM old.{table}"),
        [],
    )
    .with_context(|| format!("copying {table}"))?;
    let (old, new) = (
        fingerprint(tx, "old", table, &list)?,
        fingerprint(tx, "main", table, &list)?,
    );
    ensure!(
        old == new,
        "{table} is not equal after the copy ({} and {} rows)",
        old.0,
        new.0
    );
    Ok(new.0)
}

/// How many rows, and a digest of all values with their types.
fn fingerprint(db: &Connection, schema: &str, table: &str, list: &str) -> Result<(u64, [u8; 32])> {
    use rusqlite::types::ValueRef;
    let mut rows = db.prepare(&format!(
        "SELECT {list} FROM {schema}.{table} ORDER BY {list}"
    ))?;
    let width = rows.column_count();
    let mut rows = rows.query([])?;
    let (mut count, mut digest) = (0, Sha256::new());
    while let Some(row) = rows.next()? {
        count += 1;
        for column in 0..width {
            let (kind, bytes) = match row.get_ref(column)? {
                ValueRef::Null => (0_u8, Vec::new()),
                ValueRef::Integer(value) => (1, value.to_be_bytes().to_vec()),
                ValueRef::Real(value) => (2, value.to_be_bytes().to_vec()),
                ValueRef::Text(value) => (3, value.to_vec()),
                ValueRef::Blob(value) => (4, value.to_vec()),
            };
            digest.update([kind]);
            digest.update((bytes.len() as u64).to_be_bytes());
            digest.update(bytes);
        }
    }
    Ok((count, digest.finalize().into()))
}

fn void(tx: &Transaction<'_>, backup_at_ms: Option<i64>) -> Result<Voided> {
    let rows = VOID
        .iter()
        .map(|(what, statement)| Ok((*what, tx.execute(statement, [])?)))
        .collect::<Result<_>>()?;
    tx.execute(
        "INSERT OR IGNORE INTO auth_owed VALUES('',?1,'')",
        [RESTORED],
    )?;
    Ok(Voided { backup_at_ms, rows })
}

#[cfg(test)]
#[path = "file_tests.rs"]
pub(super) mod tests;
