//! The side that only reads. One place here changes the file, whoever brings the
//! increment, and each increment is one transaction: a reader sees the state
//! before it or after it.
use super::feed::{Compared, Parts, group};
use super::pages::{self, Images, Increment, Page, Sum, short};
use super::{GROUP, LOCKED, PAGE};
use crate::Journal;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

const IMAGES: usize = 8 << 20;

pub struct Copy {
    journal: Journal,
    /// `State::at`, for whoever must not wait for an increment.
    at: AtomicU64,
    state: Mutex<State>,
}

struct State {
    db: Connection,
    side: PathBuf,
    /// 0 when nobody knows: then only a comparison helps.
    at: u64,
    sums: Vec<Sum>,
    sum: Sum,
    images: Images,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Applied {
    Now,
    /// Another way brought it before.
    Already,
    /// It begins after what is here.
    Gap,
}

/// The copy is another one than the ledger says. Nothing was written.
#[derive(Debug)]
pub struct Differs;
impl std::fmt::Display for Differs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the copy differs from the ledger")
    }
}
impl std::error::Error for Differs {}

fn index(number: u32) -> usize {
    number as usize - 1
}

/// Where the copy stands. Written after the commit, so it can be older than the
/// file. The sum tells.
#[derive(serde::Serialize, serde::Deserialize)]
struct Stands {
    at: u64,
    sum: String,
}

impl Copy {
    /// None when there is none yet, see `Stage::finish`.
    pub fn open(directory: &Path) -> Result<Option<Self>> {
        let file = directory.join("ledger.sqlite");
        if !file.try_exists()? {
            return Ok(None);
        }
        let db = Connection::open_with_flags(
            &file,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.execute_batch("PRAGMA synchronous=NORMAL; PRAGMA cache_size=-4096;")?;
        let mode: String = db.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        ensure!(mode == "wal", "the copy needs a local disk");
        let size = pages::count(&db)?;
        let mut sums = Vec::with_capacity(size as usize);
        for number in 1..=size {
            sums.push(pages::sum(number, &pages::read(&db, number)?));
        }
        let sum = total(&sums);
        let side = directory.join("position");
        let stands = fs::read(&side)
            .ok()
            .and_then(|text| serde_json::from_slice::<Stands>(&text).ok());
        let at = stands.filter(|s| s.sum == format!("{sum:032x}"));
        let at = at.map_or(0, |s| s.at);
        Ok(Some(Self {
            journal: Journal::copied(file)?,
            at: AtomicU64::new(at),
            state: Mutex::new(State {
                db,
                side,
                at,
                sums,
                sum,
                images: Images::new(IMAGES),
            }),
        }))
    }

    /// For everything that reads. It has no writer.
    pub fn journal(&self) -> Journal {
        self.journal.clone()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn at(&self) -> u64 {
        self.at.load(Ordering::SeqCst)
    }

    /// The sums of each 64 pages, for `Feed::compare`.
    pub fn groups(&self) -> Vec<u64> {
        self.state().sums.chunks(GROUP).map(group).collect()
    }

    pub fn apply(&self, increment: &Increment) -> Result<Applied> {
        let mut state = self.state();
        if increment.to <= state.at {
            return Ok(Applied::Already);
        }
        if state.at == 0 || increment.from > state.at {
            return Ok(Applied::Gap);
        }
        let State {
            db, sums, images, ..
        } = &mut *state;
        let pages = increment.open(|number, name| {
            if sums
                .get(index(number))
                .is_some_and(|sum| short(*sum) == name)
            {
                return pages::read(db, number).ok();
            }
            images.named(number, name)
        })?;
        let Some(pages) = pages else {
            return Ok(Applied::Gap);
        };
        state.write(increment, pages.into_iter().map(Ok))?;
        self.at.store(state.at, Ordering::SeqCst);
        Ok(Applied::Now)
    }

    /// Ends a comparison: what was fetched, and what changed meanwhile.
    pub fn finish(&self, stage: Stage, last: &Increment) -> Result<()> {
        let newer = last.open(|_, _| None)?.context("a plain increment")?;
        let newer: BTreeMap<u32, Page> = newer.into_iter().collect();
        let mut state = self.state();
        let fetched: Vec<u32> = stage
            .have
            .keys()
            .filter(|n| **n <= last.size && !newer.contains_key(n))
            .copied()
            .collect();
        let fetched = fetched
            .into_iter()
            .map(|number| Ok((number, stage.page(number)?)));
        let newer = newer
            .iter()
            .map(|(number, page)| Ok((*number, page.clone())));
        state.write(last, fetched.chain(newer))?;
        self.at.store(state.at, Ordering::SeqCst);
        drop(state);
        stage.remove()
    }
}

fn total(sums: &[Sum]) -> Sum {
    sums.iter().fold(0, |all, one| all.wrapping_add(*one))
}

impl State {
    fn write(
        &mut self,
        last: &Increment,
        pages: impl Iterator<Item = Result<(u32, Page)>>,
    ) -> Result<()> {
        // The ledger never gives pages back. One that did needs a new copy.
        ensure!(
            last.size as usize >= self.sums.len(),
            "the ledger is smaller"
        );
        let mut sums = self.sums.clone();
        sums.resize(last.size as usize, 0);
        let mut old = Vec::new();
        let tx = self.db.transaction()?;
        {
            let mut put =
                tx.prepare("INSERT INTO sqlite_dbpage(pgno,data,schema) VALUES(?,?,'main')")?;
            for page in pages {
                let (number, data) = page?;
                if index(number) < self.sums.len() && old.len() < IMAGES / PAGE {
                    old.push((number, sums[index(number)], pages::read(&tx, number)?));
                }
                sums[index(number)] = pages::sum(number, &data);
                put.execute((number, data.as_slice()))?;
            }
        }
        if last.size >= LOCKED {
            sums[index(LOCKED)] = pages::sum(LOCKED, &[0; PAGE]);
        }
        if total(&sums) != last.sum {
            return Err(Differs.into());
        }
        tx.commit()?;
        for (number, sum, data) in old {
            self.images.keep(number, sum, self.at, data);
            self.images.end(number, last.to);
        }
        self.sums = sums;
        self.sum = last.sum;
        self.at = last.to;
        self.stands()
    }

    fn stands(&self) -> Result<()> {
        let text = serde_json::to_vec(&Stands {
            at: self.at,
            sum: format!("{:032x}", self.sum),
        })?;
        let new = self.side.with_extension("new");
        fs::write(&new, text)?;
        fs::rename(new, &self.side)?;
        Ok(())
    }
}

impl Copy {
    /// Empties the log file, which can still hold text that was erased since.
    pub fn fold(&self) -> Result<()> {
        let state = self.state();
        state
            .db
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        Ok(())
    }
}

/// Pages that were fetched and are not in the copy yet. They survive a restart.
pub struct Stage {
    file: File,
    path: PathBuf,
    have: BTreeMap<u32, u64>,
}

impl Stage {
    /// With what an interrupted fetching left.
    pub fn open(directory: &Path) -> Result<Self> {
        let path = directory.join("ledger.part");
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&path)?;
        let mut stage = Self {
            file,
            path,
            have: BTreeMap::new(),
        };
        let size = u32::try_from(stage.file.metadata()?.len() / PAGE as u64)?;
        for number in 1..=size {
            let page = stage.page(number)?;
            stage.have.insert(number, short(pages::sum(number, &page)));
        }
        Ok(stage)
    }

    fn page(&self, number: u32) -> Result<Page> {
        let mut data = vec![0; PAGE];
        match self
            .file
            .read_exact_at(&mut data, index(number) as u64 * PAGE as u64)
        {
            Err(e) if e.kind() != ErrorKind::UnexpectedEof => Err(e.into()),
            _ => Ok(Arc::new(data)),
        }
    }

    /// What is neither in the copy nor here. Drops here what is of no use.
    pub fn missing(&mut self, copy: Option<&Copy>, all: &Compared) -> Vec<u32> {
        let state = copy.map(Copy::state);
        let sums = state.as_ref().map_or(&[][..], |s| &s.sums);
        let mut wanted = Vec::new();
        let mut of_use = BTreeMap::new();
        for (number, names) in &all.groups {
            for (number, name) in (number * GROUP as u32 + 1..).zip(names) {
                if number == LOCKED || sums.get(index(number)).is_some_and(|s| short(*s) == *name) {
                    continue;
                }
                if self.have.get(&number) == Some(name) {
                    of_use.insert(number, *name);
                } else {
                    wanted.push(number);
                }
            }
        }
        self.have = of_use;
        wanted
    }

    pub fn add(&mut self, parts: &Parts) -> Result<()> {
        for (number, page) in parts.pages.open(|_, _| None)?.context("plain pages")? {
            self.file
                .write_all_at(&page, index(number) as u64 * PAGE as u64)?;
            self.have.insert(number, short(pages::sum(number, &page)));
        }
        Ok(())
    }

    /// Makes the first copy of a host.
    pub fn first(mut self, last: &Increment) -> Result<()> {
        self.add(&Parts {
            at: last.to,
            pages: last.clone(),
        })?;
        self.file.set_len(u64::from(last.size) * PAGE as u64)?;
        let mut sum: Sum = 0;
        for number in 1..=last.size {
            sum = sum.wrapping_add(pages::sum(number, &self.page(number)?));
        }
        if sum != last.sum {
            return Err(Differs.into());
        }
        self.file.sync_all()?;
        let directory = self.path.parent().context("directory")?;
        fs::write(
            directory.join("position"),
            serde_json::to_vec(&Stands {
                at: last.to,
                sum: format!("{sum:032x}"),
            })?,
        )?;
        fs::rename(&self.path, directory.join("ledger.sqlite"))?;
        File::open(directory)?.sync_all()?;
        Ok(())
    }

    fn remove(self) -> Result<()> {
        fs::remove_file(self.path)?;
        Ok(())
    }
}
