//! Pages, their checksums, and the form in which they travel.
use super::{LOCKED, PAGE};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::sync::Arc;

pub(super) type Page = Arc<Vec<u8>>;
pub(super) type Sum = u128;

/// SQLite counts its own commits in the first page, on each host for itself.
fn level(number: u32, data: &mut [u8]) {
    if number == 1 {
        data[24..28].fill(0);
        data[92..100].fill(0);
    }
}

pub(super) fn sum(number: u32, data: &[u8]) -> Sum {
    let mut hash = Sha256::new();
    hash.update(number.to_le_bytes());
    hash.update(data);
    let all = hash.finalize();
    Sum::from_le_bytes(all[..16].try_into().expect("16 bytes"))
}

/// Enough to find a page again. What counts in the end is the sum of all.
pub(super) fn short(sum: Sum) -> u64 {
    sum as u64
}

/// One page as the connection sees it now.
pub(super) fn read(db: &Connection, number: u32) -> Result<Page> {
    if number == LOCKED {
        return Ok(Arc::new(vec![0; PAGE]));
    }
    let mut data: Vec<u8> = db
        .prepare_cached("SELECT data FROM sqlite_dbpage WHERE pgno=?")?
        .query_row([number], |r| r.get(0))
        .optional()?
        .with_context(|| format!("no page {number}"))?;
    ensure!(data.len() == PAGE, "another page size");
    level(number, &mut data);
    Ok(Arc::new(data))
}

pub(super) fn count(db: &Connection) -> Result<u32> {
    Ok(db.query_row("PRAGMA page_count", [], |r| r.get(0))?)
}

struct Image {
    sum: Sum,
    /// The positions at which the page was so. Open while it still is.
    from: u64,
    until: Option<u64>,
    used: u64,
    data: Page,
}

/// Earlier versions of pages. A new one travels as the difference to one that
/// both sides have.
pub(super) struct Images {
    most: usize,
    clock: u64,
    count: usize,
    all: HashMap<u32, Vec<Image>>,
    /// Which one was not used for longest.
    order: BTreeMap<u64, u32>,
}

impl Images {
    pub(super) fn new(bytes: usize) -> Self {
        Self {
            most: bytes / PAGE,
            clock: 0,
            count: 0,
            all: HashMap::new(),
            order: BTreeMap::new(),
        }
    }

    pub(super) fn keep(&mut self, number: u32, sum: Sum, from: u64, data: Page) {
        self.clock += 1;
        let images = self.all.entry(number).or_default();
        if let Some(known) = images
            .iter_mut()
            .find(|i| i.sum == sum && i.until.is_none())
        {
            self.order.remove(&known.used);
            known.used = self.clock;
        } else {
            images.push(Image {
                sum,
                from,
                until: None,
                used: self.clock,
                data,
            });
            self.count += 1;
        }
        self.order.insert(self.clock, number);
        while self.count > self.most {
            let Some((used, number)) = self.order.pop_first() else {
                break;
            };
            if let Some(images) = self.all.get_mut(&number) {
                images.retain(|i| i.used != used);
                self.count -= 1;
                if images.is_empty() {
                    self.all.remove(&number);
                }
            }
        }
    }

    /// The page is another one from this position on.
    pub(super) fn end(&mut self, number: u32, at: u64) {
        for image in self.all.get_mut(&number).into_iter().flatten() {
            image.until.get_or_insert(at);
        }
    }

    pub(super) fn now(&self, number: u32, sum: Sum) -> Option<Page> {
        let images = self.all.get(&number)?;
        let image = images.iter().find(|i| i.sum == sum)?;
        Some(image.data.clone())
    }

    /// As the page was at that position.
    pub(super) fn then(&self, number: u32, at: u64) -> Option<(Sum, Page)> {
        let images = self.all.get(&number)?;
        let image = images
            .iter()
            .find(|i| i.from <= at && i.until.is_none_or(|until| at < until))?;
        Some((image.sum, image.data.clone()))
    }

    pub(super) fn named(&self, number: u32, name: u64) -> Option<Page> {
        let images = self.all.get(&number)?;
        let image = images.iter().find(|i| short(i.sum) == name)?;
        Some(image.data.clone())
    }
}

/// All pages that changed after `from`, as they are at `to`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Increment {
    pub from: u64,
    pub to: u64,
    /// Pages of the whole file at `to`, and the sum of their checksums.
    pub(super) size: u32,
    pub(super) sum: Sum,
    /// A number, and the version it is the difference to.
    pub(super) pages: Vec<(u32, Option<u64>)>,
    packed: Vec<u8>,
}

/// The first byte of every increment. A copy refuses another one.
const FORMAT: u8 = 1;
const LEVEL: i32 = 3;
/// What one side takes at once into memory.
pub(super) const MOST: usize = 4096;

pub(super) struct Ready {
    pub(super) number: u32,
    pub(super) data: Page,
    pub(super) base: Option<(Sum, Page)>,
}

pub(super) fn pack(from: u64, to: u64, size: u32, sum: Sum, ready: &[Ready]) -> Result<Increment> {
    let before: Vec<u8> = ready
        .iter()
        .filter_map(|p| p.base.as_ref())
        .flat_map(|(_, data)| data.iter().copied())
        .collect();
    let mut out = zstd::stream::write::Encoder::with_ref_prefix(Vec::new(), LEVEL, &before)?;
    for page in ready {
        out.write_all(&page.data)?;
    }
    Ok(Increment {
        from,
        to,
        size,
        sum,
        pages: ready
            .iter()
            .map(|p| (p.number, p.base.as_ref().map(|(sum, _)| short(*sum))))
            .collect(),
        packed: out.finish()?,
    })
}

struct Take<'a>(&'a [u8]);

impl Take<'_> {
    fn some<const N: usize>(&mut self) -> Result<[u8; N]> {
        let (head, rest) = self.0.split_first_chunk().context("cut increment")?;
        self.0 = rest;
        Ok(*head)
    }
}

impl Increment {
    pub fn bytes(&self) -> Vec<u8> {
        let mut out = vec![FORMAT];
        out.extend(self.from.to_le_bytes());
        out.extend(self.to.to_le_bytes());
        out.extend(self.size.to_le_bytes());
        out.extend(self.sum.to_le_bytes());
        out.extend((self.pages.len() as u32).to_le_bytes());
        for (number, base) in &self.pages {
            out.extend(number.to_le_bytes());
            out.push(u8::from(base.is_some()));
            out.extend(base.iter().flat_map(|name| name.to_le_bytes()));
        }
        out.extend(&self.packed);
        out
    }

    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mut take = Take(bytes);
        ensure!(take.some::<1>()? == [FORMAT], "unknown form of increment");
        let from = u64::from_le_bytes(take.some()?);
        let to = u64::from_le_bytes(take.some()?);
        let size = u32::from_le_bytes(take.some()?);
        let sum = Sum::from_le_bytes(take.some()?);
        let count = u32::from_le_bytes(take.some()?) as usize;
        ensure!(count <= MOST && from <= to, "invalid increment");
        let mut pages = Vec::with_capacity(count);
        for _ in 0..count {
            let number = u32::from_le_bytes(take.some()?);
            let base = match take.some::<1>()? {
                [0] => None,
                _ => Some(u64::from_le_bytes(take.some()?)),
            };
            ensure!(
                number > 0 && number <= size && number != LOCKED,
                "invalid page"
            );
            pages.push((number, base));
        }
        Ok(Self {
            from,
            to,
            size,
            sum,
            pages,
            packed: take.0.to_vec(),
        })
    }

    /// `base` finds the version that a page is the difference to.
    pub(super) fn open(
        &self,
        mut base: impl FnMut(u32, u64) -> Option<Page>,
    ) -> Result<Option<Vec<(u32, Page)>>> {
        let mut before = Vec::new();
        for (number, name) in &self.pages {
            if let Some(name) = name {
                let Some(page) = base(*number, *name) else {
                    return Ok(None);
                };
                before.extend_from_slice(&page);
            }
        }
        let mut from =
            zstd::stream::read::Decoder::with_ref_prefix(self.packed.as_slice(), &before)?;
        let mut all = Vec::with_capacity(self.pages.len());
        for (number, _) in &self.pages {
            let mut page = vec![0; PAGE];
            from.read_exact(&mut page)?;
            all.push((*number, Arc::new(page)));
        }
        ensure!(from.read(&mut [0])? == 0, "too long an increment");
        Ok(Some(all))
    }
}
