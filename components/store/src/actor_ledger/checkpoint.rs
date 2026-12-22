use anyhow::{Result, ensure};
use parking_lot::Mutex;
use rusqlite::{Connection, OpenFlags};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::LocalCas;

#[derive(Debug, Default, Clone, Copy)]
pub struct Checkpoint {
    pub total_frames: u64,
    pub checkpointed_frames: u64,
    pub uncheckpointed_frames: u64,
    pub background_writes_paused: bool,
}

/// Retry this background transition after the last backup guard drops.
#[derive(Debug, PartialEq, Eq)]
pub struct BackgroundWritesPaused;

impl std::fmt::Display for BackgroundWritesPaused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WAL cap reached during backup; retry after backup")
    }
}

impl std::error::Error for BackgroundWritesPaused {}

#[derive(Default)]
struct State {
    backups: usize,
    last: Checkpoint,
}

/// Drive from the writer's maintenance tick. Backup connections never enter
/// the ordinary reader pool or its cancellation path.
#[derive(Clone)]
pub struct CheckpointController {
    state: Arc<Mutex<State>>,
    cap: u64,
    path: PathBuf,
    cas: LocalCas,
    readers: Arc<Mutex<Vec<Connection>>>,
}

/// Keep this guard through the CAS copy, including the interval between
/// VACUUM finishing and enumeration of the snapshot's object table.
pub struct BackupReader {
    controller: CheckpointController,
    pub(super) db: Connection,
    _pin: File,
}

/// A copy at full speed fills the disk's queue, and each commit then waits
/// tens of milliseconds for its fsync.
const BACKUP_BYTES_PER_SECOND: u64 = 128 * 1024 * 1024;
/// Written back at once, so that no burst builds up either.
const BACKUP_SYNC_BYTES: u64 = 1024 * 1024;

/// Called every few hundred rows of a copy to `target`. Never stops it.
fn pace(target: PathBuf) -> impl FnMut() -> bool + Send + 'static {
    let started = Instant::now();
    let mut synced = 0;
    move || {
        let Ok(file) = File::open(&target) else {
            return false;
        };
        let written = file.metadata().map_or(0, |meta| meta.len());
        if written >= synced + BACKUP_SYNC_BYTES {
            // Only for the pace. SQLite itself syncs the finished copy.
            let _ = file.sync_data();
            synced = written;
        }
        let due = Duration::from_millis(written * 1000 / BACKUP_BYTES_PER_SECOND);
        std::thread::sleep(due.saturating_sub(started.elapsed()));
        false
    }
}

impl BackupReader {
    /// Copy the ledger, slowly enough to leave the disk to the writer.
    pub fn vacuum_into(&mut self, target: &Path) -> Result<()> {
        self.db.progress_handler(500, Some(pace(target.into())))?;
        let copied = self.copy_into(target);
        self.db.progress_handler(0, None::<fn() -> bool>)?;
        copied
    }

    pub(super) fn copy_into(&self, target: &Path) -> Result<()> {
        let path = target
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("non-UTF8 backup path"))?;
        self.db.execute("VACUUM INTO ?1", [path])?;
        Connection::open(target)?.pragma_update(
            None,
            "application_id",
            super::ledger::SNAPSHOT_ID,
        )?;
        Ok(())
    }
}

impl Drop for BackupReader {
    fn drop(&mut self) {
        let mut state = self.controller.state.lock();
        state.backups -= 1;
        if state.backups == 0 {
            state.last.background_writes_paused = false;
        }
    }
}

impl CheckpointController {
    pub(super) fn new(path: PathBuf, cap: u64, cas: LocalCas) -> Self {
        Self {
            path,
            cap,
            cas,
            state: Default::default(),
            readers: Default::default(),
        }
    }

    /// Install after disabling SQLite auto-checkpoints. The WAL hook runs
    /// synchronously at commit, including writes outside K1. A backup can
    /// pin the WAL even when PASSIVE has already copied an earlier prefix.
    pub(super) fn observe_commits(&self, db: &mut Connection) -> Result<()> {
        let state = self.state.clone();
        let cap = self.cap;
        db.wal_hook(Some(move |_: &mut rusqlite::hooks::Wal, frames: i32| {
            let mut state = state.lock();
            let total = frames as u64;
            let last = state.last;
            let done = if total < last.total_frames || last.uncheckpointed_frames == 0 {
                0
            } else {
                last.checkpointed_frames
            };
            state.last = Checkpoint {
                total_frames: total,
                checkpointed_frames: done,
                uncheckpointed_frames: total - done,
                background_writes_paused: state.backups > 0 && total >= cap,
            };
            Ok(())
        }))?;
        Ok(())
    }

    /// A connection that copies the WAL beside the writer.
    pub(super) fn open_checkpointer(&self) -> Result<Connection> {
        let db = Connection::open(&self.path)?;
        super::ledger::configure(&db, true)?;
        Ok(db)
    }

    fn open_reader(&self) -> Result<Connection> {
        let db = Connection::open_with_flags(&self.path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        super::ledger::configure(&db, false)?;
        Ok(db)
    }

    pub fn with_reader<T>(&self, read: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let cached = self.readers.lock().pop();
        let db = match cached {
            Some(db) => db,
            None => self.open_reader()?,
        };
        let result = read(&db);
        let mut pool = self.readers.lock();
        if db.is_autocommit() && pool.len() < 16 {
            pool.push(db);
        }
        result
    }

    pub fn backup(&self) -> Result<BackupReader> {
        let db = self.open_reader()?;
        let pin = self.cas.snapshot_pin()?;
        let mut state = self.state.lock();
        state.backups += 1;
        state.last.background_writes_paused = state.last.total_frames >= self.cap;
        Ok(BackupReader {
            controller: self.clone(),
            db,
            _pin: pin,
        })
    }

    pub fn status(&self) -> Checkpoint {
        self.state.lock().last
    }

    pub(super) fn passive(&self, db: &Connection) -> Result<Checkpoint> {
        let (busy, total, done): (bool, i64, i64) =
            db.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?;
        if busy {
            // Another connection is at it.
            return Ok(self.status());
        }
        // SQLite reports -1 when there is no applicable WAL.
        let total = u64::try_from(total)?;
        let done = u64::try_from(done)?;
        ensure!(done <= total, "checkpoint unavailable");
        let mut state = self.state.lock();
        // Beside the writer, frames it added meanwhile are still to be copied.
        let total = total.max(state.last.total_frames);
        state.last = Checkpoint {
            total_frames: total,
            checkpointed_frames: done,
            uncheckpointed_frames: total - done,
            background_writes_paused: state.backups > 0 && total >= self.cap,
        };
        Ok(state.last)
    }
}
