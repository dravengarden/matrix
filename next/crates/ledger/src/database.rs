//! A single writer owns the database and an independent generation witness.
use crate::{Journal, Shared, line::Turn, spent::Call};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::panic::Location;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::Duration;
use tempfile::TempPath;

/// SQLite still has to grow the file after the witness names both sides.
const FLOOR: u64 = 64 << 20;

fn room(at: &File) -> Result<u64> {
    #[cfg(test)]
    if let Some(bytes) = crate::tests::ROOM.get() {
        return Ok(bytes);
    }
    let disk = rustix::fs::fstatvfs(at)?;
    Ok(disk.f_bavail.saturating_mul(disk.f_frsize))
}

pub(crate) struct Database {
    pub(crate) db: Connection,
    pub(crate) access: crate::attached::Access,
    _dir: Held,
    pub(crate) ahead: crate::ahead::Ahead,
    witness: Witness,
    owners: crate::snapshots::Owners,
    pub(crate) blocked: bool,
    pub(crate) watched: crate::watch::Watched,
    marks: Arc<RwLock<crate::watch::Marks>>,
    touched: crate::watch::Touched,
    pub(crate) followers: crate::follow::Followers,
    review: Arc<AtomicBool>,
    /// Pages in the log file after the last commit.
    pub(crate) log: Arc<AtomicI32>,
    commits: Arc<crate::copy::trail::Commits>,
    owner: u32,
}

impl Drop for Database {
    /// Back to one file in the form of every earlier release, so a tool, a cold
    /// copy or an older service finds all of it there. After a kill the log
    /// file stays beside it and belongs to it.
    fn drop(&mut self) {
        if self.owner == std::process::id() {
            self.one_file();
        }
    }
}

impl Database {
    fn one_file(&self) {
        let _ = self.db.busy_timeout(Duration::from_millis(200));
        let _ = self
            .db
            .query_row("PRAGMA journal_mode=DELETE", [], |_| Ok(()));
    }
}

/// The writer's turn and the connection, given back in the other order.
pub(crate) struct Writer<'a> {
    db: MutexGuard<'a, Database>,
    _turn: Turn<'a>,
}

impl std::ops::Deref for Writer<'_> {
    type Target = Database;
    fn deref(&self) -> &Database {
        &self.db
    }
}

impl std::ops::DerefMut for Writer<'_> {
    fn deref_mut(&mut self) -> &mut Database {
        &mut self.db
    }
}

struct Witness {
    path: PathBuf,
    parent: File,
    _lock: Held,
}

impl Witness {
    fn locations(root: &Path, path: &Path, create: bool) -> Result<(PathBuf, PathBuf, PathBuf)> {
        let dir = path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("missing parent"))?;
        let dir = if dir.as_os_str().is_empty() {
            Path::new(".")
        } else {
            dir
        }
        .canonicalize()?;
        ensure!(!dir.starts_with(root), "witness must be outside");
        let name = path
            .file_name()
            .ok_or_else(|| anyhow::anyhow!("missing file name"))?;
        let path = dir.join(name);
        if path.try_exists()? {
            ensure!(!create, "witness exists");
            ensure!(path.symlink_metadata()?.is_file(), "invalid witness");
        }
        ensure!(!path.is_symlink(), "invalid witness");
        let mut lock_name = name.to_os_string();
        lock_name.push(".lock");
        let counter = dir.join(lock_name);
        if create {
            ensure!(
                !counter.try_exists()? && !counter.is_symlink(),
                "owner counter exists"
            );
        } else {
            ensure!(
                counter.symlink_metadata()?.is_file(),
                "invalid owner counter"
            );
        }
        Ok((dir, path, counter))
    }

    fn outside(root: &Path, path: &Path, create: bool) -> Result<Self> {
        let (dir, path, counter) = Self::locations(root, path, create)?;
        let lock = File::options()
            .write(true)
            .create_new(create)
            .truncate(false)
            .mode(0o600)
            .open(counter)?;
        let lock = Held::take(lock)?;
        let parent = File::open(dir)?;
        if create {
            lock.0.sync_all()?;
            parent.sync_all()?;
        }
        Ok(Self {
            path,
            parent,
            _lock: lock,
        })
    }

    fn publish(&self, bytes: &[u8]) -> Result<()> {
        self.replace(self.stage(bytes)?)
    }

    // Everything that needs space or a new descriptor. The witness is as before.
    fn stage(&self, bytes: &[u8]) -> Result<TempPath> {
        let mut f = tempfile::NamedTempFile::new_in(self.path.parent().unwrap())?;
        f.write_all(bytes)?;
        f.as_file().sync_all()?;
        Ok(f.into_temp_path())
    }

    fn replace(&self, staged: TempPath) -> Result<()> {
        staged.persist(&self.path)?;
        self.parent.sync_all()?;
        Ok(())
    }

    // A prepared pair is durable before SQLite commits. Only the database
    // can tell which of the two survived. Finish before returning any work.
    fn reconcile(&self, current: &[u8]) -> Result<bool> {
        let bytes = match fs::read(&self.path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e.into()),
        };
        if bytes == current {
            return Ok(true);
        }
        if bytes.len() == 64 && (bytes.starts_with(current) || bytes.ends_with(current)) {
            self.publish(current)?;
            return Ok(true);
        }
        Ok(false)
    }
}

impl Drop for Witness {
    fn drop(&mut self) {
        // The name of the last commit alone, as an earlier release leaves it.
        let _ = self.parent.sync_all();
    }
}

enum Opening {
    Create,
    Open,
    Restore(fn(&Connection) -> Result<()>),
}

impl Journal {
    pub fn create(path: &Path, witness: &Path) -> Result<Self> {
        fs::DirBuilder::new().mode(0o700).create(path)?;
        let path = path.canonicalize()?;
        File::open(path.parent().unwrap())?.sync_all()?;
        Self::connect(&path, witness, Opening::Create)
    }

    pub fn open(path: &Path, witness: &Path) -> Result<Self> {
        Self::connect(&path.canonicalize()?, witness, Opening::Open)
    }

    /// First opening of a blocked backup in a fresh directory. Only the
    /// counter is initialized. Reopen with open() until a person releases it.
    pub fn restore(path: &Path, witness: &Path) -> Result<Self> {
        Self::restore_checked(path, witness, |_| Ok(()))
    }

    /// Check the inner schema before installing a verified image.
    pub fn restore_checked(
        path: &Path,
        witness: &Path,
        check: fn(&Connection) -> Result<()>,
    ) -> Result<Self> {
        Self::connect(&path.canonicalize()?, witness, Opening::Restore(check))
    }

    /// All prerequisites of restore that depend on the blocked image.
    pub fn check_backup(path: &Path, check: fn(&Connection) -> Result<()>) -> Result<()> {
        Self::check_image(path, check)
    }

    pub(super) fn check_image<T>(path: &Path, check: fn(&Connection) -> Result<T>) -> Result<T> {
        let source = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        let reader = check(&source)?;
        ensure!(is_blocked(&source)?, "restore requires a blocked copy");
        generation(&source)?;
        let found: String = source.query_row("PRAGMA integrity_check(1)", [], |r| r.get(0))?;
        ensure!(found == "ok", "damaged copy");
        Ok(reader)
    }

    fn connect(path: &Path, witness: &Path, mode: Opening) -> Result<Self> {
        let dir = File::open(path)?;
        let dir = Held::take(dir)?;
        let create = matches!(mode, Opening::Create);
        let restore = matches!(mode, Opening::Restore(_));
        if let Opening::Restore(check) = mode {
            // Check the on-disk marker before a missing witness can cause
            // normal startup to set it. Hold the directory lock throughout.
            let target = path.join("ledger.sqlite");
            // Before anything reads the image or creates the witness.
            ensure!(
                !crate::upkeep::log_file(&target).try_exists()?,
                "restore requires a directory without the log of another ledger"
            );
            let staged = crate::packed::unpack(path)?;
            Self::check_backup(
                staged.as_ref().map_or(target.as_path(), |f| f.path()),
                check,
            )?;
            if let Some(file) = staged {
                Witness::locations(path, witness, true)?;
                for entry in fs::read_dir(path)? {
                    let name = entry?.path();
                    ensure!(
                        name == target || name == file.path(),
                        "restore requires a clean directory"
                    );
                }
                file.persist(target)?;
                dir.0.sync_all()?;
            }
        }
        let witness = Witness::outside(path, witness, create || restore)?;
        let file = path.join("ledger.sqlite");
        let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        if create {
            flags |= OpenFlags::SQLITE_OPEN_CREATE;
        }
        let mut db = Connection::open_with_flags(&file, flags)?;
        db.execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL; PRAGMA temp_store=MEMORY; PRAGMA recursive_triggers=ON;",
        )?;
        // Readers and the writer do not exclude each other. With FULL each
        // commit syncs the log, so what it accepted survives a power cut.
        let mode: String = db.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        ensure!(mode == "wal", "the ledger needs a local disk");
        db.execute_batch("PRAGMA wal_autocheckpoint=0; PRAGMA journal_size_limit=16777216;")?;
        // What a killed service left, also text it was told to erase.
        db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        let log = Arc::new(AtomicI32::new(0));
        let length = log.clone();
        let commits = Arc::<crate::copy::trail::Commits>::default();
        let counts = commits.clone();
        db.wal_hook(Some(move |_: &mut rusqlite::hooks::Wal, pages| {
            length.store(pages, Ordering::Relaxed);
            counts.one();
            Ok(())
        }))?;
        if create {
            let tx = db.transaction()?;
            tx.execute_batch(include_str!("schema.sql"))?;
            tx.commit()?;
            witness.publish(&generation(&db)?)?;
        }
        let held = is_blocked(&db)?;
        ensure!(!restore || held, "restore requires a blocked copy");
        let blocked = held || !witness.reconcile(&generation(&db)?)?;
        crate::hold::install(&db)?;
        let owners = crate::snapshots::Owners::default();
        let marks = Arc::<RwLock<crate::watch::Marks>>::default();
        let review = Arc::new(AtomicBool::new(blocked));
        let line = Arc::<crate::line::Line>::default();
        let followers = crate::follow::Followers::default();
        let mut inner = Database {
            marks: marks.clone(),
            touched: crate::watch::touched(&mut db, followers.clone())?,
            followers,
            review: review.clone(),
            log,
            commits: commits.clone(),
            owner: std::process::id(),
            owners: owners.clone(),
            access: crate::attached::Access::install(&mut db)?,
            db,
            _dir: dir,
            ahead: crate::ahead::Ahead::start(witness.path.clone(), line.clone())?,
            witness,
            blocked,
            watched: Default::default(),
        };
        if blocked {
            let tx = inner.db.transaction()?;
            // Each blocked opening gets a fresh review generation, even when
            // the identical backup has been restored and released before.
            tx.execute("UPDATE home SET blocked=1,generation=randomblob(32)", [])?;
            tx.execute(
                "UPDATE effects SET held=1 WHERE NOT EXISTS
                (SELECT 1 FROM attempts WHERE attempt_id=effect_id)",
                [],
            )?;
            tx.execute("UPDATE deliveries SET parked=1,reason=coalesce(reason,'review required') WHERE consumed IS NULL",[])?;
            crate::attempts::recover(&tx)?;
            tx.commit()?;
        } else {
            inner.write(crate::attempts::recover)?;
            inner.prepare(generation(&inner.db)?);
        }
        inner.landed(&generation(&inner.db)?);
        let readers = Arc::new(crate::readers::Readers::new(file.clone()));
        let strain = Arc::<crate::spent::Record>::default();
        Ok(Self(
            Arc::new(Shared {
                upkeep: Some(crate::upkeep::Upkeep::start(
                    &file,
                    line.clone(),
                    readers.clone(),
                    strain.clone(),
                    commits.clone(),
                )?),
                commits,
                readers,
                marks,
                strain,
                line,
                review,
                copying: Mutex::default(),
                db: Some(Mutex::new(inner)),
            }),
            owners,
            std::process::id(),
        ))
    }

    /// A copy that others keep, for reading alone.
    pub(crate) fn copied(file: PathBuf) -> Result<Self> {
        let readers = Arc::new(crate::readers::Readers::new(file));
        Ok(Self(
            Arc::new(Shared {
                upkeep: None,
                readers,
                marks: Arc::default(),
                strain: Arc::default(),
                line: Arc::default(),
                review: Arc::new(AtomicBool::new(false)),
                copying: Mutex::default(),
                commits: Arc::default(),
                db: None,
            }),
            crate::snapshots::Owners::default(),
            std::process::id(),
        ))
    }

    /// Whether this is such a copy.
    pub fn is_copy(&self) -> bool {
        self.0.db.is_none()
    }

    pub(crate) fn poisoned(&self) -> bool {
        self.0.db.as_ref().is_some_and(Mutex::is_poisoned)
    }

    pub fn needs_review(&self) -> bool {
        self.poisoned() || self.0.review.load(Ordering::Acquire)
    }

    /// Only after authenticated human review. Supply a verified upper bound
    /// for numbers issued on all copies. Never re-enable old pending effects.
    #[track_caller]
    pub fn release(&self, reviewer: &str, floor: u64) -> Result<()> {
        self.release_with(reviewer, floor, |_| Ok(()))
    }

    /// As above. In the same commit the callback closes what the attached
    /// tables hold. Its refusal leaves the ledger blocked and unchanged.
    #[track_caller]
    pub fn release_with(
        &self,
        reviewer: &str,
        floor: u64,
        close: impl FnOnce(&Transaction<'_>) -> Result<()>,
    ) -> Result<()> {
        crate::id(reviewer)?;
        ensure!(floor <= crate::MAX, "invalid floor");
        self.turn(Location::caller(), |inner| {
            ensure!(
                inner.blocked
                    && inner
                        .db
                        .query_row("SELECT blocked FROM home", [], |r| r.get::<_, bool>(0))?,
                "reopen before review"
            );
            let Database {
                db,
                witness,
                access,
                ..
            } = &mut *inner;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            ensure!(highest(&tx)?.0 <= floor, "low floor");
            access.extension(|| close(&tx))?;
            tx.execute(
                "INSERT INTO reviews VALUES(randomblob(32),?1,?2)",
                rusqlite::params![reviewer, floor],
            )?;
            crate::snapshots::restrict(&tx)?;
            tx.execute("UPDATE home SET blocked=0,generation=randomblob(32)", [])?;
            let stamp = generation(&tx)?;
            // Do not publish a trusted witness for the old, unreviewed image.
            tx.commit()?;
            witness.publish(&stamp)?;
            inner.landed(&stamp);
            inner.blocked = false;
            inner.review.store(false, Ordering::Release);
            Ok(())
        })
    }

    /// The highest number that this copy knows of, whoever issued it. A lost
    /// service can have issued higher ones after the copy was made.
    #[track_caller]
    pub fn highest(&self) -> Result<u64> {
        self.look(Location::caller(), |db, _| {
            let (last, hold) = highest(db)?;
            Ok(last.max(hold))
        })
    }

    /// The same end for a service that leaves while some of its work still holds
    /// the journal. That work gets errors from here on.
    #[track_caller]
    pub fn close(&self) -> Result<()> {
        let Some(upkeep) = &self.0.upkeep else {
            self.0.readers.close();
            return Ok(());
        };
        upkeep.end();
        self.0.readers.close();
        self.turn(Location::caller(), |db| {
            db.blocked = true;
            drop(db.ahead.take(&[]));
            db.one_file();
            Ok(())
        })
    }

    /// The one way to the writer. Before the next one comes in, the readers
    /// know what this one committed.
    pub(crate) fn turn<T>(
        &self,
        place: &'static Location<'static>,
        work: impl FnOnce(&mut Database) -> Result<T>,
    ) -> Result<T> {
        aside::aside(|| {
            let mut db = self.enter(place)?;
            let before = db.log.load(Ordering::Relaxed);
            let value = work(&mut db);
            let log = db.log.load(Ordering::Relaxed);
            drop(db);
            if log != before
                && log >= crate::upkeep::PAGES
                && let Some(upkeep) = &self.0.upkeep
            {
                upkeep.fold();
            }
            value
        })
    }

    /// The committed state of now, and a hold that keeps it so until the caller
    /// has acted on it. It reads in the turn of a writer, so it waits for no
    /// free reader, and may only read a few rows by their key.
    #[track_caller]
    pub fn still_with<T>(
        &self,
        read: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<T>,
    ) -> Result<(T, crate::Still)> {
        let place = Location::caller();
        aside::aside(|| {
            ensure!(
                !crate::attached::reentered(),
                "journal callback cannot re-enter"
            );
            ensure!(self.2 == std::process::id(), "process changed");
            let writer = self.0.db.as_ref();
            let writer = writer.ok_or_else(|| anyhow::anyhow!("a copy changes nothing"))?;
            let asked = clock::Instant::now();
            let still = crate::Still::enter(self.0.line.clone());
            self.0.strain.waited(place, asked.elapsed());
            let mut all = writer
                .lock()
                .map_err(|_| anyhow::anyhow!("journal unavailable"))?;
            let access = all.access.clone();
            let connection = &mut all.db;
            let tx = connection.transaction()?;
            let value = access.extension(|| read(&tx))?;
            tx.rollback()?;
            Ok((value, still))
        })
    }

    #[cfg(test)]
    #[track_caller]
    pub(crate) fn lock(&self) -> Result<Call<'_, Writer<'_>>> {
        self.enter(Location::caller())
    }

    fn enter(&self, place: &'static Location<'static>) -> Result<Call<'_, Writer<'_>>> {
        ensure!(
            !crate::attached::reentered(),
            "journal callback cannot re-enter"
        );
        ensure!(self.2 == std::process::id(), "process changed");
        let writer = self.0.db.as_ref();
        let writer = writer.ok_or_else(|| anyhow::anyhow!("a copy changes nothing"))?;
        Call::wait(&self.0.strain, place, true, || {
            let _turn = self.0.line.enter();
            let db = writer
                .lock()
                .map_err(|_| anyhow::anyhow!("journal unavailable"))?;
            Ok(Writer { db, _turn })
        })
    }
}

fn is_blocked(db: &Connection) -> Result<bool> {
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    ensure!(version == 3, "unrecognized format");
    let marker: i64 = db.query_row("SELECT blocked FROM home WHERE singleton=1", [], |r| {
        r.get(0)
    })?;
    ensure!(matches!(marker, 0 | 1), "invalid review marker");
    Ok(marker == 1)
}

/// An earlier review skipped numbers that no attempt shows, and an account
/// keeps those of its handovers, holds and sign-ins.
fn highest(db: &Connection) -> Result<(u64, u64)> {
    let rows: u64 = db.query_row(
        "SELECT max((SELECT coalesce(max(number),0) FROM attempts),
         (SELECT coalesce(max(floor),0) FROM reviews))",
        [],
        |r| r.get(0),
    )?;
    let (last, hold) = crate::snapshots::highest(db)?;
    Ok((rows.max(last), hold))
}

pub(crate) fn generation(db: &Connection) -> Result<Vec<u8>> {
    let value: Vec<u8> =
        db.query_row("SELECT generation FROM home WHERE singleton=1", [], |r| {
            r.get(0)
        })?;
    ensure!(value.len() == 32, "invalid generation");
    Ok(value)
}

impl Database {
    /// What the feed of the copies needs of a commit.
    fn landed(&self, mark: &[u8]) {
        self.commits.landed(mark, self.log.load(Ordering::Relaxed));
    }

    /// The readers' copy of the watcher's table, after the commit it came with.
    fn tell(&self, anew: bool) {
        let Some(table) = self.watched.table() else {
            return;
        };
        let touched = std::mem::take(&mut *self.touched.lock().expect("touched rows"));
        let mut marks = self.marks.write().expect("marks");
        if marks.publish(&self.db, table, &touched, anew).is_err() {
            marks.lose();
        }
    }

    // One byte of length per takeover in the external, exclusively locked
    // file. Sync before issuing a number, including after a directory restore.
    pub(crate) fn next_owner(&self) -> Result<u64> {
        let file = &self.witness._lock.0;
        let owner = file
            .metadata()?
            .len()
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("owner exhausted"))?;
        file.set_len(owner)?;
        file.sync_all()?;
        self.witness.parent.sync_all()?;
        Ok(owner)
    }

    /// What the commit after this generation needs on the disk.
    fn prepare(&self, old: Vec<u8>) {
        let new = self.db.query_row("SELECT randomblob(32)", [], |r| r.get(0));
        if let Ok(new) = new {
            self.ahead.wish(crate::ahead::Stamps { old, new });
        }
    }

    pub(crate) fn write<T>(
        &mut self,
        change: impl FnOnce(&Transaction<'_>) -> Result<T>,
    ) -> Result<T> {
        self.transact(false, change)
    }

    pub(crate) fn transact<T>(
        &mut self,
        force: bool,
        change: impl FnOnce(&Transaction<'_>) -> Result<T>,
    ) -> Result<T> {
        ensure!(!self.blocked, "review required");
        self.touched.lock().expect("touched rows").clear();
        let result = self.apply_change(force, change);
        if self.blocked {
            self.owners.clear();
            self.review.store(true, Ordering::Release);
        }
        result
    }

    fn apply_change<T>(
        &mut self,
        force: bool,
        change: impl FnOnce(&Transaction<'_>) -> Result<T>,
    ) -> Result<T> {
        let before = self.db.total_changes();
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let old = generation(&tx)?;
        if !self.witness.reconcile(&old).unwrap_or(false) {
            self.blocked = true;
            anyhow::bail!("generation changed");
        }
        let value = change(&tx)?;
        let watched = self.watched.follow(&tx)?;
        if force || tx.total_changes() != before {
            // A lack of space or descriptors has to refuse this change here. Once
            // the pair is published, only a restart can tell which side survived.
            let (new, pair, next) = if let Some(ready) = self.ahead.take(&old) {
                tx.execute("UPDATE home SET generation=?", [&ready.stamps.new])?;
                (ready.stamps.new, ready.pair, ready.next)
            } else {
                tx.execute("UPDATE home SET generation=randomblob(32)", [])?;
                let new = generation(&tx)?;
                let pair = self.witness.stage(&[old, new.clone()].concat())?;
                let next = self.witness.stage(&new)?;
                (new, pair, next)
            };
            ensure!(room(&self.witness.parent)? >= FLOOR, "storage full");
            #[cfg(test)]
            crate::tests::cut("before");
            // Files made ahead say nothing about the directory of now. Without
            // the new name the witness is as before, so this only refuses.
            pair.persist(&self.witness.path)?;
            self.blocked = true;
            self.witness.parent.sync_all()?;
            #[cfg(test)]
            crate::tests::cut("published");
            tx.commit()?;
            #[cfg(test)]
            crate::tests::cut("committed");
            // The pair names this commit, too. If a power cut brings it back, the
            // ledger says which one it is. So this needs no wait for the disk.
            next.persist(&self.witness.path)?;
            #[cfg(test)]
            crate::tests::cut("after");
            self.blocked = false;
            self.landed(&new);
            self.prepare(new);
            let anew = watched.is_some();
            if let Some(watched) = watched {
                self.watched = watched;
            }
            self.tell(anew);
        }
        Ok(value)
    }
}

// A descriptor inherited between fork and exec can outlive its owner.
struct Held(File, u32);

impl Held {
    fn take(file: File) -> Result<Self> {
        file.try_lock()?;
        Ok(Self(file, std::process::id()))
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        if self.1 == std::process::id() {
            let _ = self.0.unlock();
        }
    }
}

#[test]
fn release_even_with_an_inherited_descriptor() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("journal");
    let stamp = tmp.path().join("stamp");
    let db = Journal::create(&path, &stamp).unwrap();
    let dir = db.lock().unwrap()._dir.0.try_clone().unwrap();
    let lock = db.lock().unwrap().witness._lock.0.try_clone().unwrap();
    drop(db);
    let reopened = Journal::open(&path, &stamp).unwrap();
    assert!(!reopened.needs_review());
    drop((dir, lock));
}
