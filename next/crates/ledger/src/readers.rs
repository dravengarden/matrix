//! Connections that only read. Each read sees one committed state, never waits
//! for the writer and never makes it wait. What was committed before a read
//! began is in it.
use crate::{Journal, attached::Access, spent, watch::Seen};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OpenFlags, Transaction, config::DbConfig};
use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};
use std::panic::Location;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// At once. More wait for a free one, and only reads wait here.
const MOST: usize = 32;
/// Stay open. Every open one keeps up to 2 MiB of pages.
const IDLE: usize = 8;
/// Each connection keeps so many planned statements, a few KiB each. A list of
/// sessions needs about sixty different ones.
const STATEMENTS: usize = 128;

/// A read ends with an error after so long, and sooner once the log is long.
/// Until then it keeps the log from starting again.
pub const HOLD: Duration = Duration::from_secs(5);

pub(crate) struct Reader {
    db: Connection,
    access: Access,
    /// When its present read began, in milliseconds of the pool's clock.
    since: Arc<AtomicU64>,
}

#[derive(Default)]
struct State {
    idle: Vec<Reader>,
    open: usize,
    /// No new read begins before this, so the running ones can all end.
    gap: Option<Instant>,
    running: BTreeMap<u64, (&'static Location<'static>, Instant)>,
    next: u64,
}

pub(crate) struct Readers {
    path: PathBuf,
    state: Mutex<State>,
    free: Condvar,
    closed: AtomicBool,
    clock: Instant,
    /// `HOLD`, or less while the log is long.
    most: Arc<AtomicU64>,
}

/// One place among the open ones. A panic gives it back without the connection.
struct Place<'a>(&'a Readers, Option<Reader>, u64);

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
        // Closing a connection takes time. Not under the lock.
        let mut close = self.1.take();
        let mut state = self.0.state();
        state.running.remove(&self.2);
        if state.idle.len() < IDLE
            && !self.0.closed.load(Ordering::Relaxed)
            && let Some(reader) = close.take()
        {
            state.idle.push(reader);
        } else {
            state.open -= 1;
        }
        drop(state);
        self.0.free.notify_all();
    }
}

/// Reads wait as long as this lives, or until its time is over.
pub(crate) struct Gap<'a>(&'a Readers, pub(crate) bool);

impl Drop for Gap<'_> {
    fn drop(&mut self) {
        self.0.state().gap = None;
        self.0.free.notify_all();
    }
}

fn millis(time: Duration) -> u64 {
    u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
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
            clock: Instant::now(),
            most: Arc::new(AtomicU64::new(millis(HOLD))),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// No new read. One that runs closes its connection at its end.
    pub(crate) fn close(&self) {
        self.closed.store(true, Ordering::Relaxed);
        let mut state = self.state();
        state.open -= state.idle.len();
        let idle = std::mem::take(&mut state.idle);
        drop(state);
        drop(idle);
        self.free.notify_all();
    }

    /// Also for reads that run already.
    pub(crate) fn hold_at_most(&self, most: Duration) {
        self.most.store(millis(most), Ordering::Relaxed);
    }

    /// The read that runs longest.
    pub(crate) fn oldest(&self) -> Option<(&'static Location<'static>, Duration)> {
        let state = self.state();
        let (place, since) = state.running.values().min_by_key(|(_, since)| *since)?;
        Some((place, since.elapsed()))
    }

    /// Reads that always overlap leave no moment without one. Holds new ones
    /// back for so long at most, until none runs. Writers go on.
    pub(crate) fn gap(&self, most: Duration) -> Gap<'_> {
        let until = Instant::now() + most;
        let mut state = self.state();
        state.gap = Some(until);
        while !state.running.is_empty() {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            state = self
                .free
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        let empty = state.running.is_empty();
        drop(state);
        Gap(self, empty)
    }

    fn take(&self, place: &'static Location<'static>) -> Result<Place<'_>> {
        let mut state = self.state();
        let reader = loop {
            ensure!(!self.closed.load(Ordering::Relaxed), "journal closed");
            let now = Instant::now();
            if let Some(until) = state.gap.filter(|until| *until > now) {
                state = self
                    .free
                    .wait_timeout(state, until - now)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
                continue;
            }
            if let Some(reader) = state.idle.pop() {
                break Some(reader);
            }
            if state.open < MOST {
                state.open += 1;
                break None;
            }
            state = self
                .free
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        };
        let number = state.next;
        state.next += 1;
        state.running.insert(number, (place, Instant::now()));
        drop(state);
        let mut place = Place(self, reader, number);
        if place.is_none() {
            let mut db = beside(&self.path)?;
            let access = Access::install(&mut db)?;
            // See `kept`. This one never writes, so no right can be passed on.
            db.set_prepared_statement_cache_capacity(STATEMENTS);
            // Otherwise a new value for a parameter plans a kept statement again.
            db.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_QPSG, true)?;
            let since = Arc::new(AtomicU64::new(0));
            let (clock, most, begun) = (self.clock, self.most.clone(), since.clone());
            // Each few thousand steps. What a read does outside SQL is not seen.
            db.progress_handler(
                4000,
                Some(move || {
                    millis(clock.elapsed()).saturating_sub(begun.load(Ordering::Relaxed))
                        > most.load(Ordering::Relaxed)
                }),
            )?;
            *place = Some(Reader { db, access, since });
        }
        if let Some(reader) = &*place {
            reader
                .since
                .store(millis(self.clock.elapsed()), Ordering::Relaxed);
        }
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
                spent::Call::wait(&self.0.strain, site, false, || self.0.readers.take(site))?;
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
