//! The directory is private to one open journal. Use a rollback journal so
//! the database has a single durable image between transactions.
use crate::{Journal, encode};
use actor_contract::{Outcome, Unknown, UnknownTag};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

pub(crate) struct Database {
    pub(crate) db: Connection,
    pub(crate) access: crate::attached::Access,
    dir: File,
    path: PathBuf,
    pub(crate) blocked: bool,
}

impl Journal {
    /// Create a new private directory. Never initialise an existing one.
    pub fn create(path: &Path) -> Result<Self> {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)?;
        let path = path.canonicalize()?;
        File::open(path.parent().unwrap())?.sync_all()?;
        Self::connect(&path, true)
    }

    pub fn open(path: &Path) -> Result<Self> {
        Self::connect(&path.canonicalize()?, false)
    }

    fn connect(path: &Path, create: bool) -> Result<Self> {
        let dir = File::open(path)?;
        dir.try_lock()?;
        let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        if create {
            flags |= OpenFlags::SQLITE_OPEN_CREATE;
        }
        let mut db = Connection::open_with_flags(path.join("ledger.sqlite"), flags)?;
        db.execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL; PRAGMA journal_mode=DELETE;",
        )?;
        if create {
            let tx = db.transaction()?;
            tx.execute_batch(include_str!("schema.sql"))?;
            tx.commit()?;
            publish(&dir, path, &generation(&db)?)?;
        }
        let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        ensure!(version == 1, "unrecognized format");
        let held: bool = db.query_row("SELECT blocked FROM home WHERE singleton=1", [], |r| {
            r.get(0)
        })?;
        let blocked = held || !matches(path, &generation(&db)?);
        let mut inner = Database {
            access: crate::attached::Access::install(&mut db)?,
            db,
            dir,
            path: path.to_owned(),
            blocked,
        };
        // The process that owned an outstanding reservation no longer exists.
        // On mismatch preserve the external evidence and latch the closure.
        let unknown = encode(&Outcome::Unknown(Unknown {
            tag: UnknownTag::Unknown,
        }))?;
        if blocked {
            let tx = inner.db.transaction()?;
            tx.execute("UPDATE home SET blocked=1", [])?;
            tx.execute(
                "UPDATE attempts SET outcome=? WHERE outcome IS NULL",
                [unknown],
            )?;
            tx.commit()?;
        } else if inner.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM attempts WHERE outcome IS NULL)",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            inner.write(|tx| {
                tx.execute(
                    "UPDATE attempts SET outcome=? WHERE outcome IS NULL",
                    [unknown],
                )?;
                Ok(())
            })?;
        }
        Ok(Self(Arc::new(Mutex::new(inner))))
    }

    pub fn needs_review(&self) -> bool {
        self.0.lock().map_or(true, |db| db.blocked)
    }

    pub(crate) fn lock(&self) -> Result<MutexGuard<'_, Database>> {
        self.0
            .lock()
            .map_err(|_| anyhow::anyhow!("journal unavailable"))
    }
}

fn generation(db: &Connection) -> Result<Vec<u8>> {
    let value: Vec<u8> =
        db.query_row("SELECT generation FROM home WHERE singleton=1", [], |r| {
            r.get(0)
        })?;
    ensure!(value.len() == 32, "invalid generation");
    Ok(value)
}

fn matches(path: &Path, expected: &[u8]) -> bool {
    fs::read(path.join("generation")).is_ok_and(|v| v == expected)
}

fn publish(dir: &File, path: &Path, stamp: &[u8]) -> Result<()> {
    let tmp = path.join("generation.new");
    let mut f = File::create(&tmp)?;
    f.write_all(stamp)?;
    f.sync_all()?;
    fs::rename(tmp, path.join("generation"))?;
    dir.sync_all()?;
    Ok(())
}

impl Database {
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
        let before = self.db.total_changes();
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !matches(&self.path, &generation(&tx)?) {
            self.blocked = true;
            anyhow::bail!("generation changed");
        }
        let value = change(&tx)?;
        if force || tx.total_changes() != before {
            // Publish first. If either durable step is uncertain, this handle
            // stays closed. A cut between files is detected at the next open.
            tx.execute("UPDATE home SET generation=randomblob(32)", [])?;
            self.blocked = true;
            #[cfg(test)]
            crate::tests::cut("before");
            publish(&self.dir, &self.path, &generation(&tx)?)?;
            #[cfg(test)]
            crate::tests::cut("published");
            tx.commit()?;
            #[cfg(test)]
            crate::tests::cut("after");
            self.blocked = false;
        }
        Ok(value)
    }
}
