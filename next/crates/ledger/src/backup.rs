//! Online copies contain a single database. Always require review on restore.
use crate::packed;
use crate::{BackupReader, Journal};
use anyhow::{Result, ensure};
use rusqlite::{
    Connection,
    backup::{Backup, StepResult},
};
use std::fs::File;
use std::panic::Location;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// 1 MiB, then a pause: at most 25 MiB a second.
const PAGES: std::ffi::c_int = 256;
const PAUSE: Duration = Duration::from_millis(40);

const BLOCKED: &str = "Ledger blocked. Nothing will be sent. A person must review the restored data, verify the previous service cannot send and release the ledger.";

impl Journal {
    pub fn blocked_message(&self) -> Option<&'static str> {
        self.needs_review().then_some(BLOCKED)
    }

    /// Last locally published copy, in Unix milliseconds. Never implies upload.
    pub fn last_backup_ms(&self) -> Result<Option<u64>> {
        self.look(Location::caller(), |db, _| {
        let present: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='backup_history')",
            [], |row| row.get(0))?;
        if !present {
            return Ok(None);
        }
        Ok(Some(db.query_row(
            "SELECT completed_ms FROM backup_history WHERE singleton=1",
            [],
            |r| r.get(0),
        )?))
        })
    }

    /// Invoke from a blocking thread of the running owner. Give only the
    /// returned file to the external archive process.
    pub fn backup(&self, directory: &Path) -> Result<PathBuf> {
        self.backup_while(directory, || true)
    }

    /// Samples after each unfinished step. A copy that stops leaves no file.
    pub fn backup_while(&self, directory: &Path, go_on: impl FnMut() -> bool) -> Result<PathBuf> {
        self.publish_copy(directory, go_on, false, None)
    }

    /// The service publishes only a packed, fully read-back copy.
    pub fn backup_zstd_while(
        &self,
        directory: &Path,
        go_on: impl FnMut() -> bool,
    ) -> Result<PathBuf> {
        self.publish_copy(directory, go_on, true, None)
    }

    /// Publish even when a newer service is needed to interpret some rows.
    pub fn backup_checked(
        &self,
        directory: &Path,
        go_on: impl FnMut() -> bool,
        check: fn(&Connection) -> Result<BackupReader>,
    ) -> Result<PathBuf> {
        self.publish_copy(directory, go_on, true, Some(check))
    }

    fn publish_copy(
        &self,
        directory: &Path,
        mut go_on: impl FnMut() -> bool,
        packed: bool,
        check: Option<fn(&Connection) -> Result<BackupReader>>,
    ) -> Result<PathBuf> {
        let directory = directory.canonicalize()?;
        ensure!(!self.needs_review(), BLOCKED);
        let path = self.0.readers.path().to_owned();
        ensure!(
            !directory.starts_with(path.parent().unwrap()),
            "choose a separate backup directory"
        );
        let _guard = (self.0.copying)
            .try_lock()
            .map_err(|_| anyhow::anyhow!("backup already running"))?;
        // One committed state for the whole copy. Without the open transaction
        // every commit would start it again, and a slow one would never end.
        let source = crate::readers::beside(&path)?;
        source.execute_batch("BEGIN; SELECT count(*) FROM home;")?;
        // The log grows until the copy ends. One that would let it grow further
        // gives up, and the next one tries again.
        let log = crate::upkeep::log_file(&path);
        let mut go_on = || {
            go_on()
                && log
                    .metadata()
                    .is_ok_and(|log| log.len() < crate::upkeep::COPY)
        };
        let file = tempfile::NamedTempFile::new_in(&directory)?;
        let mut target = Connection::open(file.path())?;
        // A cut copy keeps its temporary name. Only the whole one is synced and named.
        target.execute_batch("PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF")?;
        Self::copy_pages(&source, &mut target, file.as_file(), &mut go_on)?;
        drop(source);
        // The copy names its way of writing like the original. Every reader of
        // copies, older ones too, expects a single plain file.
        target.execute_batch("PRAGMA journal_mode=DELETE; PRAGMA journal_mode=OFF")?;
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
        let (file, format, proof) = if packed {
            let (output, expected) = packed::pack(file.path(), &directory, &mut go_on)?;
            // Reuse the raw snapshot's space for the private restore image.
            file.close()?;
            let before = packed::digest(output.path())?;
            let expanded = packed::read_back(output.path(), &directory, expected, &mut go_on)?;
            let reader = Self::check_image(
                expanded.path(),
                check.unwrap_or(|_| Ok(BackupReader::Current)),
            )?;
            ensure!(
                expected == packed::digest(expanded.path())?,
                "expanded ledger changed during check"
            );
            ensure!(
                before == packed::digest(output.path())?,
                "packed backup changed during check"
            );
            if crate::growth::record(&directory, expanded.path(), now_ms()? / 86_400_000).is_err() {
                eprintln!("Could not record daily ledger sizes");
            }
            let proof = if check.is_some() {
                use std::fmt::Write;
                let mut name = String::from(match reader {
                    BackupReader::Current => ".checked2-",
                    BackupReader::NewerRelease => ".needs-newer.checked2-",
                });
                for byte in before {
                    write!(name, "{byte:02x}")?;
                }
                name
            } else {
                String::new()
            };
            (output, ".zst1", proof)
        } else {
            Self::check_backup(file.path(), |_| Ok(()))?;
            (file, "", String::new())
        };
        let suffix = file.path().file_name().unwrap().to_string_lossy();
        let path = directory.join(format!(
            "ledger-without-witness-{}-{suffix}{proof}{format}P{:020}.sqlite",
            now_ms()?,
            next_publication(&directory)?
        ));
        file.persist_noclobber(&path)?;
        File::open(&directory)?.sync_all()?;
        let completed = now_ms()?;
        self.turn(Location::caller(), |db| {
            db.write(|tx| {
                tx.execute_batch(
                    "CREATE TABLE IF NOT EXISTS backup_history (
                singleton INTEGER PRIMARY KEY CHECK(singleton=1), completed_ms INTEGER NOT NULL
            ) STRICT",
                )?;
                tx.execute(
                    "INSERT OR REPLACE INTO backup_history VALUES(1,?)",
                    [completed],
                )?;
                Ok(())
            })
        })?;
        Ok(path)
    }

    /// Slow on purpose: a large copy shares the disk with other services and
    /// the commits of the running one. Neither waits for more than one step.
    fn copy_pages(
        source: &Connection,
        target: &mut Connection,
        file: &File,
        mut go_on: impl FnMut() -> bool,
    ) -> Result<()> {
        let copy = Backup::new(source, target)?;
        let start = Instant::now();
        loop {
            match copy.step(PAGES)? {
                StepResult::Done => return Ok(()),
                StepResult::More => {
                    ensure!(go_on(), "backup stopped");
                    file.sync_data()?;
                    std::thread::sleep(PAUSE);
                }
                _ => std::thread::sleep(Duration::from_millis(10)),
            }
            ensure!(
                start.elapsed() < Duration::from_secs(1200),
                "backup timed out"
            );
        }
    }
}

// The single writer holds copying through publication. Keep the number in
// the final name so a cut cannot separate a copy from its order. Only the
// order among surviving files matters. Pruning may leave gaps.
fn next_publication(directory: &Path) -> Result<u64> {
    let mut last = 0;
    for entry in std::fs::read_dir(directory)? {
        let name = entry?.file_name();
        let Some((_, number)) = name
            .to_str()
            .and_then(|name| name.strip_prefix("ledger-without-witness-"))
            .and_then(|name| name.strip_suffix(".sqlite"))
            .and_then(|name| name.rsplit_once('P'))
        else {
            continue;
        };
        if number.len() == 20 && number.bytes().all(|byte| byte.is_ascii_digit()) {
            last = last.max(number.parse::<u64>()?);
        }
    }
    last.checked_add(1)
        .ok_or_else(|| anyhow::anyhow!("backup publication number exhausted"))
}

fn now_ms() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_millis()
        .try_into()?)
}
