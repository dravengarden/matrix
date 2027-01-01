//! Moves what was committed from the log file into the ledger file, on a
//! thread and a connection of its own. A commit only appends and never pays
//! for this.
use crate::line::Line;
use anyhow::Result;
use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// 4 MiB of log. So much is moved and synced at once.
pub(crate) const PAGES: i32 = 1024;
/// 32 MiB. Readers that overlap without a gap keep the log from starting again
/// at its beginning. From here on a writer's turn is used for that.
const LONG: i64 = 8192;
/// What is left to move may not take longer than one short commit.
const REST: i64 = 256;
const PAUSE: Duration = Duration::from_millis(20);
const AGAIN: Duration = Duration::from_millis(200);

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
    pub(crate) fn start(ledger: &Path, line: Arc<Line>) -> Result<Self> {
        let db = Connection::open_with_flags(
            ledger,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.busy_timeout(Duration::ZERO)?;
        db.execute_batch("PRAGMA synchronous=FULL; PRAGMA wal_autocheckpoint=0;")?;
        let bell = Arc::new(Bell::default());
        let hears = bell.clone();
        let thread = std::thread::Builder::new()
            .name("ledger-upkeep".into())
            .spawn(move || run(&db, &line, &hears))?;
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

impl Drop for Upkeep {
    fn drop(&mut self) {
        self.end();
    }
}

fn run(db: &Connection, line: &Line, bell: &Bell) {
    let mut again = false;
    loop {
        let asked = {
            let mut wish = bell.wish();
            while !wish.stop && !wish.fold && (again || wish.gone == wish.asked) {
                if again {
                    again = false;
                    wish = bell
                        .ring
                        .wait_timeout(wish, AGAIN)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0;
                } else {
                    wish = bell.ring.wait(wish).unwrap_or_else(PoisonError::into_inner);
                }
            }
            if wish.stop {
                return;
            }
            wish.fold = false;
            (wish.gone < wish.asked).then_some(wish.asked)
        };
        // Beside the writer and the readers. Nobody waits for it.
        let move_all = || checkpoint(db, "PASSIVE").unwrap_or((true, 0, i64::MIN));
        let (_, mut log, mut done) = move_all();
        if asked.is_some() || log >= LONG {
            // What came during the first pass must not be moved inside the turn.
            (_, log, done) = move_all();
        }
        let short = log.saturating_sub(done) <= REST;
        if asked.is_some() && !short {
            // A reader holds it. A turn would only make the writers wait.
            again = true;
        } else if asked.is_some() || (log >= LONG && short) {
            let turn = line.enter();
            let cut = matches!(checkpoint(db, "TRUNCATE"), Ok((false, ..)));
            drop(turn);
            if let Some(asked) = asked {
                if cut {
                    bell.wish().gone = asked;
                    bell.ring.notify_all();
                }
                again = !cut;
            }
        }
        std::thread::sleep(PAUSE);
    }
}
