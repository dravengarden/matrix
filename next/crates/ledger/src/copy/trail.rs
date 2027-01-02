//! Which pages a commit wrote, read from SQLite's log file after the commit.
//! The writer only counts. https://sqlite.org/fileformat2.html#walformat
use super::PAGE;
use anyhow::{Result, ensure};
use clock::Condvar;
use std::collections::BTreeMap;
use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// The last commit: its number since the start, its mark in the ledger, and how
/// many frames of the log file end with it.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Last {
    pub(super) count: u64,
    pub(super) mark: Vec<u8>,
    frames: u64,
}

/// Written by the writer, read by the feed.
#[derive(Default)]
pub(crate) struct Commits {
    count: AtomicU64,
    last: Mutex<Last>,
    ring: Condvar,
    /// None while nobody follows.
    notes: Mutex<Option<Notes>>,
}

/// For each page the first and the last commit that wrote it, by its number.
pub(super) type Wrote = BTreeMap<u32, (u64, u64)>;

/// What was read from the log file, and no feed has taken yet.
struct Notes {
    trail: Trail,
    pages: Wrote,
    lost: bool,
    /// The last commit whose end was found where the writer had left it.
    checked: u64,
}

impl Commits {
    /// From SQLite's own hook, so that none is missed.
    pub(crate) fn one(&self) {
        self.count.fetch_add(1, Ordering::SeqCst);
    }

    pub(crate) fn landed(&self, mark: &[u8], frames: i32) {
        let last = Last {
            count: self.count.load(Ordering::SeqCst),
            mark: mark.to_vec(),
            frames: u64::try_from(frames).unwrap_or(0),
        };
        *self.last.lock().unwrap_or_else(PoisonError::into_inner) = last;
        self.ring.notify_all();
    }

    pub(super) fn last(&self) -> Last {
        self.last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn notes(&self) -> MutexGuard<'_, Option<Notes>> {
        self.notes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Follows from the last commit on. None when one came in between.
    pub(super) fn follow(&self, log: PathBuf) -> Result<Option<u64>> {
        let trail = Trail::begin(log, self)?;
        let count = trail.as_ref().map(|t| t.count);
        *self.notes() = trail.map(|trail| Notes {
            trail,
            pages: Wrote::new(),
            lost: false,
            checked: count.unwrap_or(0),
        });
        Ok(count)
    }

    pub(crate) fn followed(&self) -> bool {
        self.notes().is_some()
    }

    /// Which log this is, for `Moved`. Ask while it cannot begin anew.
    pub(crate) fn log(&self) -> Option<Salt> {
        let notes = self.notes();
        let (_, salt) = salt(&notes.as_ref()?.trail.path).ok()??;
        Some(salt)
    }

    /// Reads on in the log file. Before that may begin anew, so that nothing in
    /// it is lost, however seldom a copy asks.
    pub(crate) fn note(&self) {
        self.note_moved(None);
    }

    /// The same, and all that was moved into the ledger file. SQLite shows a
    /// commit before its hook counts it, so the count alone can be too low.
    pub(crate) fn note_moved(&self, moved: Option<Moved>) {
        // Also the commit whose writer has not come back yet.
        let until = self.count.load(Ordering::SeqCst);
        if let Some(notes) = &mut *self.notes() {
            if !matches!(notes.trail.read(until, moved, &mut notes.pages), Ok(true)) {
                notes.lost = true;
            }
            // Something else than the writer wrote too: the count says nothing.
            let last = self.last();
            if notes.trail.count == last.count && notes.checked < last.count {
                notes.checked = last.count;
                notes.lost |= notes.trail.frames != last.frames;
            }
        }
    }

    /// Every page that was written since this was asked last. None when nobody
    /// can say: then a feed looks at all of them.
    pub(super) fn wrote(&self) -> Option<Wrote> {
        self.note();
        let mut notes = self.notes();
        match &mut *notes {
            Some(known) if !known.lost => Some(std::mem::take(&mut known.pages)),
            _ => {
                *notes = None;
                None
            }
        }
    }

    pub(super) fn is(&self, last: &Last) -> bool {
        self.count.load(Ordering::SeqCst) == last.count
    }

    /// Until there is a later commit than this one, or the time is over.
    pub(super) fn after(&self, count: u64, most: Duration) -> bool {
        let until = clock::Instant::now() + most;
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            let left = until.saturating_duration_since(clock::Instant::now());
            if last.count > count || left.is_zero() {
                return last.count > count;
            }
            last = self.ring.wait_at_most(last, left);
        }
    }
}

/// Two random numbers that change whenever the log begins anew.
pub(crate) type Salt = [u8; 8];

/// So many frames of this log are in the ledger file. They end with a commit.
#[derive(Clone, Copy)]
pub(crate) struct Moved {
    pub(crate) log: Salt,
    pub(crate) frames: u64,
}

/// How far the log file was read.
struct Trail {
    path: PathBuf,
    salt: Salt,
    frames: u64,
    count: u64,
}

const HEAD: u64 = 32;
const FRAME: u64 = 24 + PAGE as u64;

impl Trail {
    /// From the last commit on. None when another one came in between.
    fn begin(path: PathBuf, commits: &Commits) -> Result<Option<Self>> {
        let last = commits.last();
        let (salt, frames) = match salt(&path)? {
            Some((_, salt)) => (salt, last.frames),
            None => ([0; 8], 0),
        };
        Ok(
            (commits.is(&last) && commits.last() == last).then_some(Self {
                path,
                salt,
                frames,
                count: last.count,
            }),
        )
    }

    /// The pages of all commits up to this one, and of all that were moved.
    /// False if the log began anew before they were read: then nobody can say
    /// any more.
    fn read(&mut self, until: u64, moved: Option<Moved>, pages: &mut Wrote) -> Result<bool> {
        if self.count >= until && moved.is_none() {
            return Ok(true);
        }
        let Some((file, salt)) = salt(&self.path)? else {
            return Ok(self.count >= until);
        };
        if salt != self.salt {
            self.salt = salt;
            self.frames = 0;
        }
        // Of an earlier log everything was read before it ended.
        let moved = moved.filter(|m| m.log == salt).map_or(0, |m| m.frames);
        while self.count < until || self.frames < moved {
            let mut head = [0; 24];
            if file
                .read_exact_at(&mut head, HEAD + self.frames * FRAME)
                .is_err()
                || head[8..16] != self.salt
            {
                return Ok(false);
            }
            let number = |at: usize| u32::from_be_bytes(head[at..at + 4].try_into().expect("4"));
            let commit = self.count + 1;
            pages.entry(number(0)).or_insert((commit, commit)).1 = commit;
            self.frames += 1;
            // The last frame of a commit has the size of the file.
            self.count += u64::from(number(4) != 0);
        }
        Ok(true)
    }
}

fn salt(path: &PathBuf) -> Result<Option<(File, Salt)>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let mut head = [0; HEAD as usize];
    if file.read_exact_at(&mut head, 0).is_err() {
        return Ok(None);
    }
    ensure!(
        head[8..12] == (PAGE as u32).to_be_bytes(),
        "another page size"
    );
    Ok(Some((file, head[16..24].try_into().expect("8 bytes"))))
}
