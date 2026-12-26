//! A sorted, private scratch index. The URL already contains the object digest.
//! Keep only the count and a commitment to the ordered names in the choice token.
use super::{Arc, Connection, Result, ensure};
use sha2::{Digest as _, Sha256};
use std::io::{Read, Write};

pub(super) fn stream(mut input: impl Read, expected: &str, mut output: impl Write) -> Result<()> {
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
    ensure!(
        format!("{:x}", hash.finalize()) == expected,
        "image digest mismatch"
    );
    Ok(())
}

pub(super) struct Index(Connection);

impl Index {
    pub(super) fn add(&self, name: &str) -> Result<bool> {
        Ok(self
            .0
            .prepare_cached("INSERT OR IGNORE INTO inventory VALUES(?)")?
            .execute([name])?
            == 1)
    }

    fn visit(&self, mut f: impl FnMut(&str) -> Result<()>) -> Result<()> {
        let mut query = self.0.prepare("SELECT name FROM inventory ORDER BY name")?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            f(row.get_ref(0)?.as_str()?)?;
        }
        Ok(())
    }
}

#[derive(Clone, serde::Serialize)]
pub(super) struct Inventory {
    pub(super) count: usize,
    digest: String,
    #[serde(skip)]
    index: Arc<parking_lot::Mutex<Index>>,
}

impl PartialEq for Inventory {
    fn eq(&self, other: &Self) -> bool {
        self.count == other.count && self.digest == other.digest
    }
}

impl Inventory {
    pub(super) fn build(fill: impl FnOnce(&Index) -> Result<()>) -> Result<Self> {
        // An empty SQLite filename is a private temporary database, removed on close.
        let index = Index(Connection::open("")?);
        index.0.execute_batch(
            "PRAGMA cache_size=-512;
            CREATE TABLE inventory(name TEXT PRIMARY KEY) WITHOUT ROWID; BEGIN",
        )?;
        fill(&index)?;
        index.0.execute_batch("COMMIT")?;
        let mut count = 0;
        let mut hash = Sha256::new();
        index.visit(|name| {
            count += 1;
            hash.update(name.as_bytes());
            hash.update([0]);
            Ok(())
        })?;
        Ok(Self {
            count,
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

    pub(super) fn visit(&self, f: impl FnMut(&str) -> Result<()>) -> Result<()> {
        self.index.lock().visit(f)
    }
}
