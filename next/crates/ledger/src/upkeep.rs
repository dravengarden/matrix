//! Moves what was committed from the log file into the ledger file, on a
//! thread and a connection of its own. A commit only appends and never pays
//! for this.
use crate::copy::trail::Commits;
use crate::line::Line;
use crate::readers::{HOLD, Readers};
use crate::spent::{LONG_READ, Over, Record};
use anyhow::Result;
use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// 4 MiB of log. So much is moved and synced at once.
pub(crate) const PAGES: i32 = 1024;
/// 32 MiB. Reads that overlap without a gap keep the log from starting again at
/// its beginning. From here on new reads wait until the running ones are done.
const LONG: i64 = 8192;
/// 64 MiB. A read may now hold its state for `LONG_READ` only, and this is told.
const FAR: i64 = 2 * LONG;
/// 128 MiB. New reads wait as long as a running one may still take. A copy ends.
pub(crate) const FULL: i64 = 4 * LONG;
const PAGE: u64 = 4096;
/// How long new reads wait for a gap at each of these.
const GAPS: [(i64, Duration); 3] = [
    (FULL, Duration::from_millis(1100)),
    (FAR, Duration::from_millis(200)),
    (0, Duration::from_millis(50)),
];
const TOLD: Duration = Duration::from_secs(60);
/// What is left to move may not take longer than one short commit.
const REST: i64 = 256;
const PAUSE: Duration = Duration::from_millis(20);
const AGAIN: Duration = Duration::from_millis(200);

/// Bytes that the log may have before the copy for a backup gives up.
pub(crate) const COPY: u64 = FULL.unsigned_abs() * PAGE;

#[derive(Default)]
struct Wish {
    fold: bool,
    /// Erasures so far, and how many of them left the log file, too.
    asked: u64,
    gone: u64,
    stop: bool,
}

#[derive(Default)]
struct Bell {
    wish: Mutex<Wish>,
    ring: Condvar,
}

impl Bell {
    fn wish(&self) -> MutexGuard<'_, Wish> {
        self.wish.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub(crate) struct Upkeep {
    bell: Arc<Bell>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

pub(crate) fn log_file(ledger: &Path) -> PathBuf {
    let mut name = ledger.as_os_str().to_os_string();
    name.push("-wal");
    name.into()
}

/// Busy, length of the log, and how much of it is in the ledger file.
fn checkpoint(db: &Connection, mode: &str) -> Result<(bool, i64, i64)> {
    Ok(
        db.query_row(&format!("PRAGMA wal_checkpoint({mode})"), [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?,
    )
}

impl Upkeep {
    pub(crate) fn start(
        ledger: &Path,
        line: Arc<Line>,
        readers: Arc<Readers>,
        strain: Arc<Record>,
        commits: Arc<Commits>,
    ) -> Result<Self> {
        let db = Connection::open_with_flags(
            ledger,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.busy_timeout(Duration::ZERO)?;
        db.execute_batch("PRAGMA synchronous=FULL; PRAGMA wal_autocheckpoint=0;")?;
        let pin = Pin(Connection::open_with_flags(
            ledger,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?);
        let bell = Arc::new(Bell::default());
        let hears = bell.clone();
        let thread = std::thread::Builder::new()
            .name("ledger-upkeep".into())
            .spawn(move || run((&db, &pin), &line, &readers, &strain, &commits, &hears))?;
        Ok(Self {
            bell,
            thread: Mutex::new(Some(thread)),
        })
    }

    pub(crate) fn fold(&self) {
        self.bell.wish().fold = true;
        self.bell.ring.notify_all();
    }

    /// The old text is also in the log file until that is cut. Waits so long at
    /// most. A reader or a copy that began before keeps it there until it ends.
    pub(crate) fn cut(&self, wait: Duration) -> bool {
        let until = Instant::now() + wait;
        let mut wish = self.bell.wish();
        wish.asked += 1;
        let mine = wish.asked;
        self.bell.ring.notify_all();
        while wish.gone < mine {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            wish = self
                .bell
                .ring
                .wait_timeout(wish, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        true
    }
}

impl Upkeep {
    /// Returns when its connection is closed.
    pub(crate) fn end(&self) {
        self.bell.wish().stop = true;
        self.bell.ring.notify_all();
        let mut thread = self.thread.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(thread) = thread.take() {
            let _ = thread.join();
        }
    }
}

impl crate::Journal {
    pub(crate) fn cut(&self, wait: Duration) -> bool {
        self.0.upkeep.as_ref().is_some_and(|u| u.cut(wait))
    }
}

impl Drop for Upkeep {
    fn drop(&mut self) {
        self.end();
    }
}

/// The log begins anew only when nobody reads in it and all of it was moved.
/// While this reads, what comes later stays, and is not moved. So whoever
/// follows the ledger for a copy can note first what the log says.
struct Pin(Connection);

impl Pin {
    fn hold<T>(&self, commits: &Commits, work: impl FnOnce() -> T) -> T {
        if !commits.followed() {
            return work();
        }
        // Without it a feed may have to look at the whole ledger once.
        let held = self
            .0
            .execute_batch("BEGIN; SELECT count(*) FROM sqlite_schema;");
        let done = work();
        commits.note();
        if held.is_ok() {
            let _ = self.0.execute_batch("COMMIT");
        }
        done
    }
}

fn run(
    (db, pin): (&Connection, &Pin),
    line: &Line,
    readers: &Readers,
    strain: &Record,
    commits: &Commits,
    bell: &Bell,
) {
    // When to try again what a read stopped.
    let mut again: Option<Duration> = None;
    let mut told: Option<Instant> = None;
    loop {
        let asked = {
            let mut wish = bell.wish();
            while !wish.stop && !wish.fold && (again.is_some() || wish.gone == wish.asked) {
                if let Some(pause) = again.take() {
                    wish = bell
                        .ring
                        .wait_timeout(wish, pause)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0;
                    break;
                }
                wish = bell.ring.wait(wish).unwrap_or_else(PoisonError::into_inner);
            }
            if wish.stop {
                return;
            }
            wish.fold = false;
            (wish.gone < wish.asked).then_some(wish.asked)
        };
        // Beside the writer and the readers. Nobody waits for it.
        let move_all = || {
            pin.hold(commits, || {
                checkpoint(db, "PASSIVE").unwrap_or((true, 0, i64::MIN))
            })
        };
        let (_, mut log, _) = move_all();
        readers.hold_at_most(if log >= FAR { LONG_READ } else { HOLD });
        if log >= FAR && told.is_none_or(|at| at.elapsed() >= TOLD) {
            told = Some(Instant::now());
            // The one that stands in the way, also when it never ends.
            if let Some((place, held)) = readers.oldest() {
                strain.tell(&Over {
                    place,
                    writes: false,
                    waited: Duration::ZERO,
                    held,
                });
            }
        }
        if asked.is_some() || log >= LONG {
            // What came during the first pass must not be moved inside the turn.
            let mut done;
            (_, log, done) = move_all();
            let short = |log: i64, done: i64| log.saturating_sub(done) <= REST;
            let cut = || {
                let _turn = line.enter();
                // Nobody writes now, and only little came since the last look.
                commits.note();
                matches!(checkpoint(db, "TRUNCATE"), Ok((false, ..)))
            };
            let mut is_cut = short(log, done) && cut();
            if !is_cut {
                let wait = GAPS
                    .iter()
                    .find(|(from, _)| log >= *from)
                    .map_or(AGAIN, |(_, wait)| *wait);
                let gap = readers.gap(wait);
                if gap.1 {
                    (_, log, done) = move_all();
                    is_cut = short(log, done) && cut();
                }
                drop(gap);
                // Reads are held up for a tenth of the time at most.
                again = (!is_cut).then_some(AGAIN.max(wait * 10));
            }
            if is_cut {
                readers.hold_at_most(HOLD);
                if let Some(asked) = asked {
                    bell.wish().gone = asked;
                    bell.ring.notify_all();
                }
            }
        }
        std::thread::sleep(PAUSE);
    }
}
