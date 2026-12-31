//! Triggers of this connection only. They see every write, also those of the
//! journal itself, and leave nothing in the file that another release would find.
use crate::{Journal, Table};
use anyhow::Result;
use rusqlite::Transaction;

/// Writes the statements that watch these tables, the journal's own included.
/// They run again when the shape of any table changed. Every trigger that is
/// there goes before that.
pub type Watch = fn(&[Table]) -> String;

#[derive(Default)]
pub(crate) struct Watched {
    watch: Option<Watch>,
    version: Option<i64>,
    shape: Vec<(String, Vec<String>)>,
}

impl Journal {
    /// Begins with the next change, before that one is committed.
    pub fn watch(&self, watch: Watch) -> Result<()> {
        self.lock()?.watched.watch = Some(watch);
        Ok(())
    }
}

impl Watched {
    /// What is new here once the change is committed.
    pub(crate) fn follow(&self, tx: &Transaction<'_>) -> Result<Option<Self>> {
        let Some(watch) = self.watch else {
            return Ok(None);
        };
        let version = tx.query_row("PRAGMA main.schema_version", [], |r| r.get(0))?;
        if self.version == Some(version) {
            return Ok(None);
        }
        let tables = crate::erase::tables(tx, true)?;
        let shape = tables
            .iter()
            .map(|t| (t.name.clone(), t.columns.clone()))
            .collect();
        if self.shape != shape {
            let mut old = tx.prepare(
                "SELECT name FROM sqlite_temp_schema WHERE type='trigger' AND name NOT GLOB 'unclaimed_*'",
            )?;
            let old = old
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?;
            for name in old {
                tx.execute_batch(&format!("DROP TRIGGER temp.\"{name}\""))?;
            }
            tx.execute_batch(&watch(&tables))?;
        }
        Ok(Some(Self {
            watch: self.watch,
            version: Some(version),
            shape,
        }))
    }
}
