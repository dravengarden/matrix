//! Connections that only read. Each read sees one committed state, never waits
//! for the writer and never makes it wait. What was committed before a read
//! began is in it.
use crate::{Journal, attached::Access, spent, watch::Seen};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OpenFlags, Transaction};
use std::ops::{Deref, DerefMut};
use std::panic::Location;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

/// At once. More wait for a free one, and only reads wait here.
const MOST: usize = 32;
/// Stay open. Every open one keeps up to 2 MiB of pages.
const IDLE: usize = 8;

pub(crate) struct Reader {
    db: Connection,
    access: Access,
}

pub(crate) struct Readers {
    path: PathBuf,
    state: Mutex<(Vec<Reader>, usize)>,
    free: Condvar,
    closed: AtomicBool,
}

/// One place among the open ones. A panic gives it back without the connection.
struct Place<'a>(&'a Readers, Option<Reader>);

impl Deref for Place<'_> {
    type Target = Option<Reader>;
    fn deref(&self) -> &Option<Reader> {
        &self.1
    }
}

impl DerefMut for Place<'_> {
    fn deref_mut(&mut self) -> &mut Option<Reader> {
        &mut self.1
    }
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap_or_else(PoisonError::into_inner);
        match self.1.take() {
            Some(reader) if state.0.len() < IDLE && !self.0.closed.load(Ordering::Relaxed) => {
                state.0.push(reader);
            }
            _ => state.1 -= 1,
        }
        self.0.free.notify_one();
    }
}

/// A connection that reads the file beside the writer.
pub(crate) fn beside(path: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(Duration::from_secs(1))?;
    db.execute_batch("PRAGMA temp_store=MEMORY; PRAGMA query_only=ON;")?;
    Ok(db)
}

impl Readers {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self {
            path,
            state: Mutex::default(),
            free: Condvar::new(),
            closed: AtomicBool::new(false),
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// No new read. One that runs closes its connection at its end.
    pub(crate) fn close(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        self.closed.store(true, Ordering::Relaxed);
        state.1 -= state.0.len();
        state.0.clear();
        self.free.notify_all();
    }

    fn take(&self) -> Result<Place<'_>> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            ensure!(!self.closed.load(Ordering::Relaxed), "journal closed");
            if let Some(reader) = state.0.pop() {
                return Ok(Place(self, Some(reader)));
            }
            if state.1 < MOST {
                state.1 += 1;
                break;
            }
            state = self
                .free
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        drop(state);
        let mut place = Place(self, None);
        let mut db = beside(&self.path)?;
        let access = Access::install(&mut db)?;
        place.1 = Some(Reader { db, access });
        Ok(place)
    }
}

impl Journal {
    /// Of one committed state. `inside` wraps the work in the permission guard.
    pub(crate) fn look<T>(
        &self,
        site: &'static Location<'static>,
        read: impl FnOnce(&Transaction<'_>, &Access) -> Result<T>,
    ) -> Result<T> {
        ensure!(
            !crate::attached::reentered(),
            "journal callback cannot re-enter"
        );
        ensure!(self.2 == std::process::id(), "process changed");
        ensure!(!self.0.db.is_poisoned(), "journal unavailable");
        aside::aside(|| {
            let _seen = Seen::before(&self.0.marks);
            let mut place =
                spent::Call::wait(&self.0.strain, site, false, || self.0.readers.take())?;
            let mut reader = place.take().expect("a reader");
            let result = (|| {
                let tx = reader.db.transaction()?;
                let value = read(&tx, &reader.access);
                tx.rollback()?;
                value
            })();
            if reader.db.is_autocommit() {
                *place = Some(reader);
            }
            result
        })
    }
}
