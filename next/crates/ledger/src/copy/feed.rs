//! The side of the ledger that decides. Everything here happens after a commit,
//! on a thread of whoever asks and through the ledger's own list of readers.
//! No writer ever waits for it, and nothing is packed while a state is held.
use super::pages::{self, Images, Increment, MOST, Page, Ready, Sum, short};
use super::{GROUP, LOCKED};
use crate::Journal;
use anyhow::{Result, bail, ensure};
use clock::Instant;
use std::collections::{BTreeMap, BTreeSet};
use std::panic::Location;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError, TryLockError};
use std::time::{Duration, UNIX_EPOCH};

/// A state is held for so long at most.
const HELD: Duration = Duration::from_millis(80);
/// Earlier versions of pages.
const IMAGES: usize = 16 << 20;
/// Pages in one increment. A message of a person changes about thirty.
const PAGES: usize = 256;
/// Pages that are read again in one go.
pub(super) const CHECKED: u32 = 256;

pub struct Feed {
    journal: Journal,
    /// The position of the commit with the number 0.
    began: AtomicU64,
    state: Mutex<State>,
}

struct State {
    /// Whether the ledger tells what it writes.
    follows: bool,
    /// Of an earlier position nobody knows what changed since.
    floor: u64,
    /// Every page is known as it was at this one.
    at: u64,
    /// For each page the position of its last change, and its checksum.
    changed: Vec<u64>,
    sums: Vec<Sum>,
    sum: Sum,
    /// Changed, and not read since.
    stale: BTreeSet<u32>,
    images: Images,
}

/// What came after a position.
#[derive(Debug)]
pub enum Answer {
    Nothing,
    All(Box<Increment>),
    /// Too much for one increment. Fetch these pages, then ask from `at` on.
    Many {
        at: u64,
        pages: Vec<u32>,
    },
    /// The position is not one of this service. Compare first.
    Unknown,
}

/// Some pages alone, each as it was at `at`.
pub struct Parts {
    pub at: u64,
    pub pages: Increment,
}

/// The checksums of the pages in the groups that differ.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Compared {
    pub at: u64,
    pub size: u32,
    pub groups: BTreeMap<u32, Vec<u64>>,
}

impl Journal {
    /// For copies on other hosts. Reads nothing before somebody asks.
    pub fn feed(&self) -> Result<Feed> {
        ensure!(!self.needs_review(), "review required");
        let now = clock::wall().duration_since(UNIX_EPOCH)?;
        // Room for a thousand commits in each millisecond, and far below the
        // largest number a page can hold.
        let began = u64::try_from(now.as_millis())? * 1024;
        Ok(Feed {
            journal: self.clone(),
            began: AtomicU64::new(began),
            state: Mutex::new(State {
                follows: false,
                floor: 0,
                at: 0,
                changed: Vec::new(),
                sums: Vec::new(),
                sum: 0,
                stale: BTreeSet::new(),
                images: Images::new(IMAGES),
            }),
        })
    }
}

fn index(number: u32) -> usize {
    number as usize - 1
}

impl State {
    fn everything(&mut self) {
        self.changed.clear();
        self.sums.clear();
        self.sum = 0;
        self.stale.clear();
        self.images = Images::new(IMAGES);
    }

    fn resize(&mut self, size: u32, at: u64) {
        for number in size + 1..=self.sums.len() as u32 {
            self.sum = self.sum.wrapping_sub(self.sums[index(number)]);
            self.images.end(number, at);
            self.stale.remove(&number);
        }
        for number in self.sums.len() as u32 + 1..=size {
            self.stale.insert(number);
        }
        self.sums.resize(size as usize, 0);
        self.changed.resize(size as usize, at);
    }

    fn size(&self) -> u32 {
        self.sums.len() as u32
    }
}

impl Feed {
    fn began(&self) -> u64 {
        self.began.load(Ordering::SeqCst)
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether there is anything after this position, now or within that time.
    pub fn wait(&self, after: u64, most: Duration) -> bool {
        let count = after.saturating_sub(self.began());
        after < self.began() || self.journal.0.commits.after(count, most)
    }

    /// Brings all that is known here to the last commit.
    fn advance(&self, state: &mut State) -> Result<()> {
        let commits = &self.journal.0.commits;
        for turn in 0..2000 {
            if turn > 20 {
                clock::block(Duration::from_millis(1));
            }
            let last = commits.last();
            let at = self.began() + last.count;
            if !state.follows {
                let log = crate::upkeep::log_file(self.journal.0.readers.path());
                state.everything();
                if let Some(count) = commits.follow(log)? {
                    state.follows = true;
                    state.floor = self.began() + count;
                }
                continue;
            }
            let Some(wrote) = commits.wrote() else {
                state.follows = false;
                continue;
            };
            // Some can be of a commit after `last`, whose turn is the next one.
            for (number, (first, then)) in wrote {
                if number <= state.size() {
                    state.changed[index(number)] = self.began() + then;
                    state.images.end(number, self.began() + first);
                    state.stale.insert(number);
                }
            }
            if state.stale.is_empty() && state.at == at {
                return Ok(());
            }
            let stale: Vec<u32> = state.stale.iter().copied().collect();
            let known = state.size();
            let read = self.journal.look(Location::caller(), |tx, _| {
                let since = Instant::now();
                // The names and this state have to be of the same commit.
                if crate::database::generation(tx)? != last.mark || !commits.is(&last) {
                    return Ok(None);
                }
                let size = pages::count(tx)?;
                let mut read = Vec::new();
                for number in stale.into_iter().chain(known + 1..=size) {
                    if number <= size {
                        read.push((number, pages::read(tx, number)?));
                    }
                    if since.elapsed() > HELD || read.len() >= MOST {
                        break;
                    }
                }
                Ok(Some((size, read)))
            })?;
            let Some((size, read)) = read else {
                continue;
            };
            state.resize(size, at);
            let few = read.len() <= PAGES;
            for (number, data) in read {
                let sum = pages::sum(number, &data);
                let old = std::mem::replace(&mut state.sums[index(number)], sum);
                state.sum = state.sum.wrapping_sub(old).wrapping_add(sum);
                state.stale.remove(&number);
                if few {
                    let from = state.changed[index(number)];
                    state.images.keep(number, sum, from, data);
                }
            }
            if state.stale.is_empty() {
                state.at = at;
                return Ok(());
            }
            // The next ones in a state of their own, and time for others.
            clock::block(Duration::from_millis(5));
        }
        bail!("the ledger changes too fast to follow")
    }

    /// These pages as they are at `state.at`. None when one changed since.
    fn contents(&self, state: &State, numbers: &[u32]) -> Result<Option<Vec<Page>>> {
        let here = |number: &u32| state.images.now(*number, state.sums[index(*number)]);
        let mut all: Vec<Option<Page>> = numbers.iter().map(here).collect();
        if all.iter().any(Option::is_none) {
            self.journal.look(Location::caller(), |tx, _| {
                let size = pages::count(tx)?;
                for (number, page) in numbers.iter().zip(&mut all) {
                    if page.is_none() && *number <= size {
                        *page = Some(pages::read(tx, *number)?);
                    }
                }
                Ok(())
            })?;
        }
        Ok(numbers
            .iter()
            .zip(all)
            .map(|(number, page)| {
                page.filter(|data| pages::sum(*number, data) == state.sums[index(*number)])
            })
            .collect())
    }

    fn take(
        &self,
        state: &mut State,
        pick: impl Fn(&State) -> Result<Vec<u32>, Answer>,
    ) -> Result<Result<Vec<(u32, Page)>, Answer>> {
        for _ in 0..50 {
            self.advance(state)?;
            let numbers = match pick(state) {
                Ok(numbers) => numbers,
                Err(answer) => return Ok(Err(answer)),
            };
            if let Some(pages) = self.contents(state, &numbers)? {
                return Ok(Ok(numbers.into_iter().zip(pages).collect()));
            }
        }
        bail!("the ledger changes too fast to follow")
    }

    /// Everything after this position, in one piece or not at all. `plain` for a
    /// copy that does not have the versions of `from`.
    pub fn after(&self, from: u64, plain: bool) -> Result<Answer> {
        self.answer(self.state(), from, plain)
    }

    /// For the answer of a command, which does not wait for it.
    pub fn after_now(&self, from: u64, most: Duration) -> Result<Option<Answer>> {
        let until = Instant::now() + most;
        let state = loop {
            match self.state.try_lock() {
                Ok(state) => break state,
                Err(TryLockError::Poisoned(state)) => break state.into_inner(),
                Err(TryLockError::WouldBlock) if Instant::now() < until => {
                    clock::block(Duration::from_millis(1));
                }
                Err(TryLockError::WouldBlock) => return Ok(None),
            }
        };
        // The first look at all pages takes long, and its copy is not one yet.
        if from < state.floor || !state.follows {
            return Ok(None);
        }
        self.answer(state, from, false).map(Some)
    }

    fn answer(
        &self,
        mut state: std::sync::MutexGuard<'_, State>,
        from: u64,
        plain: bool,
    ) -> Result<Answer> {
        let picked = self.take(&mut state, |state| {
            if from < state.floor || from > state.at {
                return Err(Answer::Unknown);
            }
            if from == state.at {
                return Err(Answer::Nothing);
            }
            let changed = (1..).zip(&state.changed);
            let pages: Vec<u32> = changed
                .filter(|(number, at)| **at > from && *number != LOCKED)
                .map(|(number, _)| number)
                .collect();
            if pages.len() > PAGES {
                return Err(Answer::Many {
                    at: state.at,
                    pages,
                });
            }
            Ok(pages)
        })?;
        let pages = match picked {
            Ok(pages) => pages,
            Err(answer) => return Ok(answer),
        };
        let ready: Vec<Ready> = pages
            .into_iter()
            .map(|(number, data)| Ready {
                number,
                base: (!plain).then(|| state.images.then(number, from)).flatten(),
                data,
            })
            .collect();
        let (to, size, sum) = (state.at, state.size(), state.sum);
        drop(state);
        let increment = pages::pack(from, to, size, sum, &ready)?;
        Ok(Answer::All(Box::new(increment)))
    }

    /// `groups` are the sums of each 64 pages of a copy.
    pub fn compare(&self, groups: &[u64]) -> Result<Compared> {
        let mut state = self.state();
        self.advance(&mut state)?;
        let mut all = BTreeMap::new();
        for (number, sums) in (0..).zip(state.sums.chunks(GROUP)) {
            if groups.get(number as usize) != Some(&group(sums)) {
                all.insert(number, sums.iter().copied().map(short).collect());
            }
        }
        Ok(Compared {
            at: state.at,
            size: state.size(),
            groups: all,
        })
    }

    /// Where the ledger is now.
    pub fn at(&self) -> u64 {
        self.began() + self.journal.0.commits.last().count
    }

    /// Whether the file still is what the copies were told. Every page is read
    /// again, a few in one state and with pauses, so nobody waits for it. If
    /// not, no position is known from here on, and each copy compares.
    pub fn check(&self) -> Result<bool> {
        let (mut next, mut tries) = (1, 0);
        loop {
            let mut state = self.state();
            self.advance(&mut state)?;
            let last = self.journal.0.commits.last();
            let same = self.journal.look(Location::caller(), |tx, _| {
                if self.began() + last.count != state.at
                    || crate::database::generation(tx)? != last.mark
                    || !self.journal.0.commits.is(&last)
                {
                    return Ok(None);
                }
                let size = state.size();
                let end = size.min(next + CHECKED - 1);
                for number in next..=end {
                    if pages::sum(number, &pages::read(tx, number)?) != state.sums[index(number)] {
                        return Ok(Some((false, true)));
                    }
                }
                Ok(Some((pages::count(tx)? == size, end == size)))
            })?;
            match same {
                // The writer was faster.
                None => {
                    tries += 1;
                    ensure!(tries < 2000, "the ledger changes too fast to check");
                }
                Some((false, _)) => {
                    // A copy with the number of now has something else.
                    self.began.fetch_add(1, Ordering::SeqCst);
                    state.follows = false;
                    return Ok(false);
                }
                Some((true, true)) => return Ok(true),
                Some((true, false)) => next += CHECKED,
            }
            drop(state);
            clock::block(Duration::from_millis(5));
        }
    }

    /// Single pages for a copy that lacks many.
    pub fn parts(&self, numbers: &[u32]) -> Result<Parts> {
        ensure!(numbers.len() <= PAGES, "too many pages");
        let mut state = self.state();
        let Ok(pages) = self.take(&mut state, |state| {
            let here = |n: &&u32| **n > 0 && **n <= state.size() && **n != LOCKED;
            Ok(numbers.iter().filter(here).copied().collect())
        })?
        else {
            bail!("no answer")
        };
        let (at, size, sum) = (state.at, state.size(), state.sum);
        drop(state);
        let ready: Vec<Ready> = pages
            .into_iter()
            .map(|(number, data)| Ready {
                number,
                data,
                base: None,
            })
            .collect();
        Ok(Parts {
            at,
            pages: pages::pack(at, at, size, sum, &ready)?,
        })
    }
}

pub(super) fn group(sums: &[Sum]) -> u64 {
    short(sums.iter().fold(0, |all, one| all.wrapping_add(*one)))
}
