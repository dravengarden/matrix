//! Triggers of this connection only. They see every write, also those of the
//! journal itself, and leave nothing in the file that another release would find.
use crate::{Journal, Table};
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, Transaction, hooks::Action};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::panic::Location;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

/// Writes the statements that watch these tables, the journal's own included.
/// They run again when the shape of any table changed. Every trigger that is
/// there goes before that.
pub type Watch = fn(&[Table]) -> String;

#[derive(Default)]
pub(crate) struct Watched {
    watch: Option<Watch>,
    version: Option<i64>,
    shape: Vec<(String, Vec<String>)>,
    /// A temporary table `(key TEXT, version INTEGER)` of the watcher. Its rows
    /// are also told to the readers, whose connections do not have it.
    marks: Option<&'static str>,
}

/// The rows of that table as they are once a commit is done.
#[derive(Default)]
pub(crate) struct Marks {
    ready: bool,
    commit: u64,
    rows: HashMap<i64, String>,
    now: HashMap<String, (u64, u64)>,
}

/// The rows that the open change wrote.
pub(crate) type Touched = Arc<Mutex<BTreeSet<i64>>>;

thread_local! {
    static SEEN: RefCell<Option<(Arc<RwLock<Marks>>, u64)>> = const { RefCell::new(None) };
}

pub(crate) struct Seen;

impl Seen {
    /// Before the read has its snapshot.
    pub(crate) fn before(marks: &Arc<RwLock<Marks>>) -> Self {
        let commit = marks.read().unwrap_or_else(PoisonError::into_inner).commit;
        SEEN.set(Some((marks.clone(), commit)));
        Self
    }
}

impl Drop for Seen {
    fn drop(&mut self) {
        SEEN.set(None);
    }
}

/// Inside a read: the version of this key, never a newer one than what the read
/// sees. A change that may have come after its snapshot answers with a number
/// that is no longer good. None outside a read: ask the table itself.
pub fn mark(key: &str) -> Option<Option<u64>> {
    SEEN.with_borrow(|seen| {
        let (marks, commit) = seen.as_ref()?;
        let marks = marks.read().unwrap_or_else(PoisonError::into_inner);
        Some(
            marks
                .now
                .get(key)
                .filter(|_| marks.ready)
                .map(|(version, at)| version.wrapping_sub(u64::from(at > commit))),
        )
    })
}

impl Marks {
    /// After the commit, before the next one. `all` when the table began anew.
    pub(crate) fn publish(
        &mut self,
        db: &Connection,
        table: &str,
        touched: &BTreeSet<i64>,
        all: bool,
    ) -> Result<()> {
        self.commit += 1;
        let commit = self.commit;
        let row = |r: &rusqlite::Row<'_>| Ok((r.get(0)?, r.get(1)?, r.get(2)?));
        if all {
            self.ready = false;
            self.rows.clear();
            self.now.clear();
            let mut every = db.prepare(&format!("SELECT rowid,* FROM temp.\"{table}\""))?;
            for found in every.query_map([], row)? {
                let (id, key, version): (i64, String, u64) = found?;
                self.now.insert(key.clone(), (version, commit));
                self.rows.insert(id, key);
            }
            self.ready = true;
            return Ok(());
        }
        let mut one = db.prepare(&format!(
            "SELECT rowid,* FROM temp.\"{table}\" WHERE rowid=?"
        ))?;
        for id in touched {
            if let Some(key) = self.rows.remove(id) {
                self.now.remove(&key);
            }
            if let Some((id, key, version)) = one.query_row([id], row).optional()? {
                let (id, key, version): (i64, String, u64) = (id, key, version);
                self.now.insert(key.clone(), (version, commit));
                self.rows.insert(id, key);
            }
        }
        Ok(())
    }

    /// Nobody can say any more.
    pub(crate) fn lose(&mut self) {
        self.ready = false;
    }
}

pub(crate) fn touched(db: &mut Connection, followers: crate::follow::Followers) -> Result<Touched> {
    let touched = Touched::default();
    let rows = touched.clone();
    db.update_hook(Some(
        move |_: Action, schema: &str, table: &str, row: i64| {
            // The journal's own set, see `hold`, is no mark.
            if schema == "temp" && table != "unclaimed_effects" {
                rows.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(row);
            } else if schema == "main" {
                crate::follow::wrote(&followers, table, row);
            }
        },
    ))?;
    Ok(touched)
}

impl Journal {
    /// Begins with the next change, before that one is committed.
    /// `marks` names a temporary table of the watcher, see `mark`.
    #[track_caller]
    pub fn watch(&self, watch: Watch, marks: Option<&'static str>) -> Result<()> {
        self.turn(Location::caller(), |db| {
            db.watched.watch = Some(watch);
            db.watched.marks = marks;
            Ok(())
        })
    }
}

impl Watched {
    pub(crate) fn table(&self) -> Option<&'static str> {
        self.marks
    }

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
            marks: self.marks,
        }))
    }
}
