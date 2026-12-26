//! A sorted, private scratch index. The URL already contains the object digest.
//! Keep only the count and a commitment to the ordered names in the choice token.
use super::{Arc, Connection, Result};
use sha2::{Digest as _, Sha256};
use std::io::{Read, Write};

pub(super) fn stream(mut input: impl Read, mut output: impl Write) -> Result<String> {
    let mut buffer = [0_u8; 8192];
    let mut hash = Sha256::new();
    loop {
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
        output.write_all(&buffer[..count])?;
    }
    Ok(format!("{:x}", hash.finalize()))
}

pub(super) struct Index(Connection);

impl Index {
    pub(super) fn add(&self, name: &str) -> Result<bool> {
        Ok(self
            .0
            .prepare_cached("INSERT OR IGNORE INTO inventory(name) VALUES(?)")?
            .execute([name])?
            == 1)
    }

    pub(super) fn problem(&self, name: &str, observed: &str) -> Result<()> {
        self.0.execute(
            "UPDATE inventory SET problem=? WHERE name=?",
            [observed, name],
        )?;
        Ok(())
    }

    fn scan(&self, mut f: impl FnMut(&str, Option<&str>) -> Result<()>) -> Result<()> {
        let mut query = self
            .0
            .prepare("SELECT name,problem FROM inventory ORDER BY name")?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            f(row.get_ref(0)?.as_str()?, row.get_ref(1)?.as_str_or_null()?)?;
        }
        Ok(())
    }
}

#[derive(Clone, serde::Serialize)]
pub(super) struct Inventory {
    pub(super) count: usize,
    digest: String,
    pub(super) missing: Vec<String>,
    pub(super) missing_count: usize,
    pub(super) damage: Option<String>,
    #[serde(skip)]
    index: Arc<parking_lot::Mutex<Index>>,
}

impl PartialEq for Inventory {
    fn eq(&self, other: &Self) -> bool {
        self.count == other.count && self.digest == other.digest && self.damage == other.damage
    }
}

impl Inventory {
    pub(super) fn build(fill: impl FnOnce(&Index) -> Result<()>) -> Result<Self> {
        // An empty SQLite filename is a private temporary database, removed on close.
        let index = Index(Connection::open("")?);
        index.0.execute_batch(
            "PRAGMA cache_size=-512;
            CREATE TABLE inventory(name TEXT PRIMARY KEY, problem TEXT) WITHOUT ROWID; BEGIN",
        )?;
        fill(&index)?;
        index.0.execute_batch("COMMIT")?;
        let mut count = 0;
        let mut hash = Sha256::new();
        let mut missing = Vec::new();
        let mut missing_count = 0;
        let mut damaged = Sha256::new();
        index.scan(|name, problem| {
            if let Some(observed) = problem {
                damaged.update(name.as_bytes());
                damaged.update([0]);
                damaged.update(observed.as_bytes());
                damaged.update([0]);
                missing_count += 1;
                if missing.len() < 64 {
                    missing.push(name.to_owned());
                }
            }
            count += 1;
            hash.update(name.as_bytes());
            hash.update([0]);
            Ok(())
        })?;
        Ok(Self {
            count,
            missing,
            missing_count,
            damage: (missing_count > 0).then(|| format!("{:x}", damaged.finalize())),
            digest: format!("{:x}", hash.finalize()),
            index: Arc::new(parking_lot::Mutex::new(index)),
        })
    }

    pub(super) fn contains(&self, name: &str) -> Result<bool> {
        Ok(self
            .index
            .lock()
            .0
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM inventory WHERE name=?)")?
            .query_row([name], |r| r.get(0))?)
    }

    pub(super) fn scan(&self, f: impl FnMut(&str, Option<&str>) -> Result<()>) -> Result<()> {
        self.index.lock().scan(f)
    }

    pub(super) fn visit(&self, mut f: impl FnMut(&str) -> Result<()>) -> Result<()> {
        self.scan(|name, _| f(name))
    }
}
