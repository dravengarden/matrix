//! The way back of several domains at once, into the main Store. The main Store gets
//! every row in one commit and is read again. Then one ledger commit removes them all,
//! and only this one decides. Until then the ledger has the domains, whatever is
//! already written in the main Store.
use std::{path::PathBuf, pin::Pin};

use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::Connection;
use serde_json::{Value, json};
use tokio::{sync::RwLockWriteGuard, task::spawn_blocking};

#[cfg(any(test, feature = "test-support"))]
use super::faults;
use super::{
    Condition, DROP_MARK, Domain, MARKS, MOVED, MOVING, NOT_NOTED, PUT_MARK, Source, Store,
    Together, generation, has, move_mark, sql,
};
use crate::{
    actor_ledger::{CoreTx, Ledger, WriteClass},
    store::session_fence::MARK,
};

/// All rows of one table of the main Store, each as an object with every column.
pub(in crate::store) struct Table {
    pub name: &'static str,
    pub key: &'static [&'static str],
    /// Columns that a row which is still there keeps.
    pub kept: &'static [&'static str],
    pub rows: Vec<Value>,
}

impl Table {
    /// Apply additions and replacements in a shared settlement transaction.
    pub(in crate::store) async fn upsert(&self, db: &mut sqlx::SqliteConnection) -> Result<()> {
        put(db, self, false).await
    }

    /// During settlement keep the chosen Main rows and add missing evidence.
    pub(in crate::store) async fn insert_missing(
        &self,
        db: &mut sqlx::SqliteConnection,
    ) -> Result<()> {
        put(db, self, true).await
    }
}

/// A domain that goes back together with others.
pub(in crate::store) trait Back: Domain {
    /// Retain this second mark with the returned rows, even after `note_end`.
    const RETURN_RECEIPT: Option<&'static str> = None;
    /// Everything that `clear` empties, the row of the move included.
    const TABLES: &'static [&'static str];
    /// Insert missing rows only. The original table may keep rows without a reader.
    const IMMUTABLE: &'static [&'static str] = &[];
    /// The rows as `read_main` will find them. What only the ledger can say about a
    /// row that is over is left out. An error refuses the way back.
    fn for_main(db: &Connection) -> Result<Self::Rows>;
    /// Drop CAS references and record any return witness in the same commit
    /// as the rows, after the last comparison.
    fn before_clear(_tx: &CoreTx<'_, Self>) -> Result<()> {
        Ok(())
    }

    /// Archive evidence that cannot enter Main before writing any table.
    /// The final ledger comparison still uses the original, complete rows.
    fn prepare_return(
        _store: &Store,
        _home: Option<PathBuf>,
        rows: Self::Rows,
    ) -> impl Future<Output = Result<Self::Rows>> + Send {
        std::future::ready(Ok(rows))
    }
    /// The tables, those first that others refer to.
    fn tables(rows: &Self::Rows) -> Result<Vec<Table>>;
}

type OnMain<T> = Box<
    dyn for<'a> FnOnce(&'a Store) -> Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>> + Send,
>;
type Compare = OnMain<()>;
type Prepare = OnMain<(Restored, Compare)>;
type Clear = Box<dyn FnOnce(&CoreTx<'_, Together>) -> Result<()> + Send>;
type Restored = Vec<(Table, bool)>;
type Read = fn(&Connection) -> Result<(Prepare, Clear)>;

/// A domain on its way back. Nobody else reads or writes it.
pub(in crate::store) struct Returning<'a> {
    name: &'static str,
    receipt: Option<&'static str>,
    place: RwLockWriteGuard<'a, Source>,
    has: fn(&Connection) -> Result<bool>,
    read: Read,
}

fn prepared<D: Back>(main: D::Rows) -> Result<(Restored, Compare)> {
    let tables = D::tables(&main)?
        .into_iter()
        .map(|table| {
            let immutable = D::IMMUTABLE.contains(&table.name);
            (table, immutable)
        })
        .collect();
    let compare: Compare = Box::new(move |store| {
        Box::pin(async move {
            let stored = D::read_main(store).await?;
            ensure!(stored == main, "the returned {} differ", D::NAME);
            Ok(())
        })
    });
    Ok((tables, compare))
}

fn read_of<D: Back>(db: &Connection) -> Result<(Prepare, Clear)> {
    let last = D::for_main(db)?;
    let rows = last.clone();
    let prepare: Prepare = Box::new(move |store| {
        Box::pin(async move {
            let home = D::place(store).looked();
            let main = D::prepare_return(store, home, rows).await?;
            prepared::<D>(main)
        })
    });
    let clear: Clear = Box::new(move |tx| {
        let tx = tx.of::<D>();
        ensure!(
            D::for_main(&tx)? == last,
            "the ledger has other {}",
            D::NAME
        );
        D::before_clear(&tx)?;
        for table in D::TABLES {
            tx.execute(&format!("DELETE FROM {table}"), [])?;
        }
        Ok(())
    });
    Ok((prepare, clear))
}

/// Remove the rows that the ledger does not have any more.
async fn remove(db: &mut sqlx::SqliteConnection, table: &Table) -> Result<()> {
    let keys: Vec<Vec<&Value>> = table
        .rows
        .iter()
        .map(|row| table.key.iter().map(|column| &row[*column]).collect())
        .collect();
    let parts: Vec<_> = (0..table.key.len())
        .map(|at| format!("json_extract(value,'$[{at}]')"))
        .collect();
    let query = format!(
        "DELETE FROM {} WHERE ({}) NOT IN (SELECT {} FROM json_each($1))",
        table.name,
        table.key.join(","),
        parts.join(",")
    );
    sql::query(&query)
        .bind(serde_json::to_string(&keys)?)
        .execute(db)
        .await?;
    Ok(())
}

async fn put(db: &mut sqlx::SqliteConnection, table: &Table, immutable: bool) -> Result<()> {
    let columns: Vec<String> = sql::query_scalar("SELECT name FROM pragma_table_info($1)")
        .bind(table.name)
        .fetch_all(&mut *db)
        .await?;
    let values: Vec<_> = columns
        .iter()
        .map(|name| format!("json_extract($1,'$.{name}')"))
        .collect();
    let changes: Vec<_> = columns
        .iter()
        .filter(|name| !table.key.contains(&name.as_str()) && !table.kept.contains(&name.as_str()))
        .map(|name| format!("{name}=excluded.{name}"))
        .collect();
    let action = if immutable {
        "NOTHING".to_owned()
    } else {
        format!("UPDATE SET {}", changes.join(","))
    };
    let query = format!(
        "INSERT INTO {} ({}) VALUES ({}) ON CONFLICT ({}) DO {action}",
        table.name,
        columns.join(","),
        values.join(","),
        table.key.join(","),
    );
    for row in &table.rows {
        let given = row.as_object().context("a row is an object")?;
        // A column that a later migration adds must not be forgotten here.
        let complete =
            given.len() == columns.len() && columns.iter().all(|column| given.contains_key(column));
        ensure!(complete, "a row for {} has other columns", table.name);
        sql::query(&query)
            .bind(row.to_string())
            .execute(&mut *db)
            .await
            .with_context(|| format!("write a row of {}", table.name))?;
    }
    Ok(())
}

impl Store {
    pub(in crate::store) async fn go_back<D: Back>(&self) -> Result<Returning<'_>> {
        let place = D::place(self).source.write().await;
        ensure!(
            matches!(&*place, Source::Home(_)),
            "{} are not in the ledger",
            D::NAME
        );
        self.fence::<D>().await?;
        Ok(Returning {
            name: D::NAME,
            receipt: D::RETURN_RECEIPT,
            place,
            has: has::<D>,
            read: read_of::<D>,
        })
    }

    /// Write all rows into the main Store, in one commit. It has two fences around
    /// them, one for the domains and one for each session with an actor. Both are away
    /// inside this transaction only.
    async fn write_back(
        &self,
        tables: &[(Table, bool)],
        names: &[&str],
        receipts: &[&str],
        moving: &str,
    ) -> Result<()> {
        let db = self.sqlite();
        let mut tx = sql::immediate(&db.pool, "ledger_place::write_back").await?;
        let sessions: Vec<(String, String)> =
            sql::query_as("SELECT key, value FROM settings WHERE substr(key, 1, length($1)) = $1")
                .bind(MARK)
                .fetch_all(&mut *tx)
                .await?;
        sql::query("DELETE FROM settings WHERE substr(key, 1, length($1)) = $1")
            .bind(MARK)
            .execute(&mut *tx)
            .await?;
        for name in names {
            sql::query(DROP_MARK)
                .bind(MARKS)
                .bind(name)
                .execute(&mut *tx)
                .await?;
        }
        for (table, immutable) in tables.iter().rev() {
            if !immutable {
                remove(&mut tx, table).await?;
            }
        }
        for (table, immutable) in tables {
            put(&mut tx, table, *immutable).await?;
        }
        for name in names {
            sql::query(PUT_MARK)
                .bind(MARKS)
                .bind(name)
                .bind(moving)
                .execute(&mut *tx)
                .await?;
        }
        for name in receipts {
            let (_, generation) = moving
                .split_once(':')
                .context("missing return generation")?;
            sql::query(PUT_MARK)
                .bind(MARKS)
                .bind(name)
                .bind(generation)
                .execute(&mut *tx)
                .await?;
        }
        for (key, value) in sessions {
            sql::query("INSERT INTO settings (key, value) VALUES ($1, $2)")
                .bind(key)
                .bind(value)
                .execute(&mut *tx)
                .await?;
        }
        sql::commit(tx).await?;
        Ok(())
    }

    /// Everything until the ledger has decided. `last` is asked in its commit, and
    /// `moving` is the mark until then.
    async fn export(
        &self,
        all: &[Returning<'_>],
        ledger: &Ledger,
        last: Condition,
        moving: &str,
    ) -> Result<()> {
        let reads: Vec<Read> = all.iter().map(|one| one.read).collect();
        let look = ledger.clone();
        let read = spawn_blocking(move || {
            look.read(|db| {
                reads
                    .iter()
                    .map(|read| read(db))
                    .collect::<Result<Vec<_>>>()
            })
        });
        let (mut tables, mut compares, mut clears) = (Vec::new(), Vec::new(), Vec::new());
        for (prepare, clear) in read.await?? {
            let (own, compare) = prepare(self).await?;
            tables.extend(own);
            compares.push(compare);
            clears.push(clear);
        }
        let names: Vec<_> = all.iter().map(|one| one.name).collect();
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("before the main commit")?;
        let receipts: Vec<_> = all.iter().filter_map(|one| one.receipt).collect();
        self.write_back(&tables, &names, &receipts, moving).await?;
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the main commit")?;
        for compare in compares {
            compare(self).await?;
        }
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("before the ledger commit")?;
        ledger
            .core::<Together, _>(WriteClass::Control, move |tx| {
                last(tx)?;
                clears.into_iter().try_for_each(|clear| clear(tx))
            })
            .await?;
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the ledger commit")?;
        Ok(())
    }

    /// Move all of them back, or none. A failure leaves every one in the ledger. If the
    /// main Store cannot note how it ended, nobody can use them until the next start.
    pub(in crate::store) async fn return_together(
        &self,
        mut all: Vec<Returning<'_>>,
        ledger: &Ledger,
        last: Condition,
    ) -> Result<()> {
        let names: Vec<_> = all.iter().map(|one| one.name).collect();
        let (look, asked) = (ledger.clone(), names.clone());
        // The one that they came with, so that only this ledger answers for them.
        let came = spawn_blocking(move || {
            look.read(|db| {
                let all = asked.iter().map(|name| generation(db, name));
                let all = all.collect::<Result<Vec<_>>>()?;
                ensure!(all.windows(2).all(|two| two[0] == two[1]), "half a move");
                all.into_iter().next().context("nothing goes back")
            })
        });
        let came = came.await??;
        let moving = move_mark(MOVING, &came);
        let failure = self.export(&all, ledger, last, &moving).await.err();
        let looks: Vec<_> = all.iter().map(|one| one.has).collect();
        let look = ledger.clone();
        let there = spawn_blocking(move || {
            look.read(|db| {
                let there = looks.iter().map(|has| has(db));
                let there = there.collect::<Result<Vec<_>>>()?;
                ensure!(there.iter().all(|one| *one == there[0]), "half a move");
                Ok(there[0])
            })
        });
        // If the look itself breaks off, nobody knows, as with an error of the ledger.
        let there = there.await.map_err(anyhow::Error::from).flatten();
        if let Ok(there) = &there {
            let mark = there.then(|| move_mark(MOVED, &came));
            if let Err(error) = self.note_end(&names, mark.as_deref()).await {
                for one in &mut all {
                    *one.place = Source::Lost(NOT_NOTED.into());
                }
                return Err(error);
            }
        }
        match (there, failure) {
            (Ok(false), failure) => {
                if let Some(error) = failure {
                    tracing::warn!(%error, "the domains went back, but the answer was lost");
                }
                for one in &mut all {
                    *one.place = Source::Main;
                }
                Ok(())
            }
            (Ok(true), failure) => Err(failure.context("the domains did not leave the ledger")?),
            (Err(error), _) => {
                for one in &mut all {
                    let home = match &*one.place {
                        Source::Home(home) => home.path.clone(),
                        _ => bail!("{} are not in the ledger", one.name),
                    };
                    *one.place = Source::Unreadable {
                        home,
                        reason: format!("{error:#}").into(),
                    };
                }
                Err(error)
            }
        }
    }
}

/// `row` as an object with these columns too.
pub(in crate::store) fn with(row: impl serde::Serialize, more: &Value) -> Result<Value> {
    let mut row = serde_json::to_value(row)?;
    let (Some(all), Some(more)) = (row.as_object_mut(), more.as_object()) else {
        bail!("a row is an object");
    };
    all.extend(more.clone());
    Ok(json!(all))
}
