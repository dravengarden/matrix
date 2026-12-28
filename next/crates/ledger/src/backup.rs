//! Online copies contain a single database. Always require review on restore.
use crate::Journal;
use anyhow::{Result, ensure};
use rusqlite::{
    Connection, OpenFlags,
    backup::{Backup, StepResult},
};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const BLOCKED: &str = "Ledger blocked. Nothing will be sent. A person must review the restored data, verify the previous service cannot send and release the ledger.";

impl Journal {
    pub fn blocked_message(&self) -> Option<&'static str> {
        self.needs_review().then_some(BLOCKED)
    }

    /// Last locally published copy, in Unix milliseconds. Never implies upload.
    pub fn last_backup_ms(&self) -> Result<Option<u64>> {
        let db = self.lock()?;
        let present: bool = db.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='backup_history')",
            [], |row| row.get(0))?;
        if !present {
            return Ok(None);
        }
        Ok(Some(db.db.query_row(
            "SELECT completed_ms FROM backup_history WHERE singleton=1",
            [],
            |r| r.get(0),
        )?))
    }

    /// Invoke from a blocking thread of the running owner. Give only the
    /// returned file to the external archive process.
    pub fn backup(&self, directory: &Path) -> Result<PathBuf> {
        self.backup_with(directory, || {})
    }

    pub(crate) fn backup_with(&self, directory: &Path, progress: impl FnMut()) -> Result<PathBuf> {
        let directory = directory.canonicalize()?;
        let (copying, path) = {
            let db = self.lock()?;
            ensure!(!db.blocked, BLOCKED);
            let path = PathBuf::from(
                db.db
                    .path()
                    .ok_or_else(|| anyhow::anyhow!("missing database path"))?,
            );
            ensure!(
                !directory.starts_with(path.parent().unwrap()),
                "choose a separate backup directory"
            );
            (db.copying.clone(), path)
        };
        let _guard = copying
            .try_lock()
            .map_err(|_| anyhow::anyhow!("backup already running"))?;
        let source = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        let file = tempfile::NamedTempFile::new_in(&directory)?;
        let mut target = Connection::open(file.path())?;
        copy_pages(&source, &mut target, progress)?;
        // Even the newest copy may replace the original before its next write.
        ensure!(
            target.execute(
                "UPDATE home SET blocked=1,generation=randomblob(32) WHERE singleton=1",
                []
            )? == 1,
            "missing generation"
        );
        target.execute_batch("DROP TABLE IF EXISTS backup_history")?;
        target.close().map_err(|(_, e)| e)?;
        file.as_file().sync_all()?;
        let suffix = file.path().file_name().unwrap().to_string_lossy();
        let path = directory.join(format!(
            "ledger-without-witness-{}-{}.sqlite",
            now_ms()?,
            suffix
        ));
        file.persist_noclobber(&path)?;
        File::open(&directory)?.sync_all()?;
        let completed = now_ms()?;
        self.lock()?.write(|tx| {
            tx.execute_batch(BACKUP_SCHEMA)?;
            tx.execute(
                "INSERT OR REPLACE INTO backup_history VALUES(1,?)",
                [completed],
            )?;
            Ok(())
        })?;
        Ok(path)
    }
}

fn now_ms() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_millis()
        .try_into()?)
}

fn copy_pages(
    source: &Connection,
    target: &mut Connection,
    mut progress: impl FnMut(),
) -> Result<()> {
    let copy = Backup::new(source, target)?;
    let start = Instant::now();
    loop {
        match copy.step(256)? {
            StepResult::Done => return Ok(()),
            StepResult::More => {
                progress();
                std::thread::yield_now();
            }
            _ => std::thread::sleep(Duration::from_millis(10)),
        }
        ensure!(
            start.elapsed() < Duration::from_secs(300),
            "backup timed out"
        );
    }
}

pub const BACKUP_SCHEMA: &str = "CREATE TABLE IF NOT EXISTS backup_history (
                singleton INTEGER PRIMARY KEY CHECK(singleton=1), completed_ms INTEGER NOT NULL
            ) STRICT";
