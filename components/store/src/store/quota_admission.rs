//! Startup-only moves of reset actions and admission policy. Neither is connected
//! to the running Controller. Call before the restore check, timers or admissions,
//! under exclusive startup ownership. A failure stops startup.
//!
//! Each domain uses the shared generation and fences. Both files retain a
//! witness after a return. An empty ledger alone never releases a mark.
//!
//! Acknowledgement records only the observed epochs. After a disagreement
//! the shared Settle::join withdraws both reset schedules from the chosen
//! snapshot, including Home. withdraw_resets_after_restore cannot delete
//! behind a Home fence. Settle::change_main deletes both when Main wins.
//! When Home wins the old Main rows stay fenced until return replaces them.
//! No choice runs timers, retries an action or resolves an uncertain result.
use std::path::Path;

use super::{
    StorageBackend, Store,
    ledger_place::{self, Back, Domain, Place, Settle, Table},
    observed_sql as sql,
};
use crate::{
    actor_ledger::{CoreTables, CoreTx, Ledger, WriteClass},
    file_origin::DataFile,
    ledger_format::{self, QUOTA_ADMISSION},
};
use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::Connection;
use sha2::{Digest as _, Sha256};

pub use super::ledger_place::Keep;
use serde_json::Value;

mod rows;
use rows::Rows;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug)]
pub enum Group {
    Resets,
    Admission,
}

#[derive(Default)]
pub(super) struct Places {
    resets: Place<Resets>,
    admission: Place<Admission>,
    startup: tokio::sync::Mutex<()>,
}

#[derive(Debug, PartialEq)]
pub enum Location {
    Main,
    Home(std::collections::BTreeMap<String, Vec<serde_json::Value>>),
}

// The row with the generation contains the complete snapshot. The return keeps
// only its generation, so a main Store from before the move cannot answer.
macro_rules! domain {
    ($kind:ident,$field:ident,$name:literal) => {
        struct $kind;
        impl CoreTables for $kind {
            const NAME: &'static str = $name;
            const STEPS: &'static [&'static str] = &[
                concat!(
                    "CREATE TABLE core_",
                    $name,
                    "_moved(
                    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                    generation TEXT NOT NULL DEFAULT '',
                    entries TEXT NOT NULL,
                    digest TEXT NOT NULL
                ) STRICT;
                CREATE TABLE core_",
                    $name,
                    "_returned(
                    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                    generation TEXT NOT NULL
                ) STRICT;"
                ),
                concat!(
                    "CREATE TABLE core_",
                    $name,
                    "_prepared(
                    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                    generation TEXT NOT NULL
                ) STRICT;"
                ),
                concat!(
                    "ALTER TABLE core_",
                    $name,
                    "_moved ADD COLUMN restored INTEGER;"
                ),
            ];
        }

        impl Domain for $kind {
            const FORMAT: u32 = QUOTA_ADMISSION;
            const REPEATS: bool = true;
            const COPY_IN_DOUBT: bool = true;
            const GUARDED: &'static [&'static str] =
                &Group::$kind.table_names::<{ Group::$kind.definitions().len() }>();
            type Rows = Rows;
            fn place(store: &Store) -> &Place<Self> {
                &store.quota_admission.$field
            }
            async fn read_main(store: &Store) -> Result<Rows> {
                let StorageBackend::Sqlite(db) = &store.backend else {
                    bail!("SQLite required")
                };
                let mut connection = db.pool.acquire().await?;
                Group::$kind.read(&mut connection).await
            }
            fn read(db: &Connection) -> Result<Rows> {
                let (text, digest): (String, String) = db.query_row(
                    concat!("SELECT entries,digest FROM core_", $name, "_moved"),
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                ensure!(
                    format!("{:x}", Sha256::digest(&text)) == digest,
                    "damaged domain"
                );
                let rows: Rows = serde_json::from_str(&text)?;
                let expected = Group::$kind.definitions();
                ensure!(
                    rows.len() == expected.len()
                        && expected.iter().all(|(name, _)| rows.contains_key(*name)),
                    "incomplete domain"
                );
                Ok(rows)
            }
            fn write(tx: &CoreTx<'_, Self>, rows: &Rows, _at_ms: i64) -> Result<()> {
                let text = serde_json::to_string(rows)?;
                let digest = format!("{:x}", Sha256::digest(&text));
                tx.execute(
                    concat!(
                        "INSERT INTO core_",
                        $name,
                        "_moved(singleton,entries,digest) VALUES(1,?,?)"
                    ),
                    [text, digest],
                )?;
                tx.execute(concat!("DELETE FROM core_", $name, "_prepared"), [])?;
                checkpoint("inside the ledger commit")
            }
        }

        impl Settle for $kind {
            type With = ();
            const AFTER: &'static str = Group::$kind.after();

            fn join(mut kept: Rows, _: Option<&Rows>, _: &()) -> Result<Rows> {
                for &name in Group::$kind.schedules() {
                    kept.get_mut(name)
                        .context("missing schedule table")?
                        .clear();
                }
                Ok(kept)
            }

            fn facts(rows: &Rows) -> Value {
                Group::$kind.describe(rows, None)
            }

            fn loses(joined: &Rows, sides: &[&Rows]) -> Value {
                Value::Array(
                    sides
                        .iter()
                        .map(|rows| Group::$kind.describe(rows, Some(joined)))
                        .collect(),
                )
            }

            // Schedules carry authority and admission records contain keys.
            fn copy(rows: &Rows) -> Result<Value> {
                Ok(Self::facts(rows))
            }

            async fn change_main(db: &mut sqlx::SqliteConnection, rows: &Rows) -> Result<()> {
                for &name in Group::$kind.schedules() {
                    ensure!(rows[name].is_empty(), "cannot restore a schedule");
                    sql::query(&format!("DELETE FROM {name}"))
                        .execute(&mut *db)
                        .await?;
                }
                Ok(())
            }

            fn clear(tx: &CoreTx<'_, Self>) -> Result<()> {
                tx.execute(concat!("DELETE FROM core_", $name, "_moved"), [])?;
                tx.execute(concat!("DELETE FROM core_", $name, "_prepared"), [])?;
                Ok(())
            }
        }

        impl Back for $kind {
            const TABLES: &'static [&'static str] = &[concat!("core_", $name, "_moved")];
            fn for_main(db: &Connection) -> Result<Rows> {
                Self::read(db)
            }
            fn tables(rows: &Rows) -> Result<Vec<Table>> {
                Group::$kind.tables(rows)
            }
        }
    };
}
domain!(Resets, resets, "quota_actions");
domain!(Admission, admission, "admission_policy");

fn witness<D: Domain>() -> String {
    format!("{}_returned", D::NAME)
}

fn generation(db: &Connection, table: &str) -> Result<Option<String>> {
    if ledger_place::says(db, table)? != Some(true) {
        return Ok(None);
    }
    let value: String = db.query_row(&format!("SELECT generation FROM {table}"), [], |row| {
        row.get(0)
    })?;
    uuid::Uuid::parse_str(&value)?;
    Ok(Some(value))
}

fn checkpoint(_point: &str) -> Result<()> {
    #[cfg(test)]
    super::preferences::faults::hit(_point)?;
    Ok(())
}

fn preparation<D: Domain>() -> String {
    format!("{}_prepared", D::NAME)
}

// The shared mover chooses its own generation. Pair these files first so that
// a moving mark can be released even if that generation never committed.
// The import consumes the evidence in the same commit as the rows.
async fn prepare<D: Domain>(
    store: &Store,
    ledger: &Ledger,
    floor: &Path,
    writes: &'static [u32],
) -> Result<()> {
    let install = ledger.clone();
    tokio::task::spawn_blocking(move || install.install_core::<D>()).await??;
    let token = uuid::Uuid::new_v4().simple().to_string();
    let prepared = token.clone();
    let floor = floor.to_owned();
    ledger
        .core::<D, _>(WriteClass::Control, move |tx| {
            ledger_format::mark_as(tx, &floor, D::FORMAT, writes)?;
            tx.execute(
                &format!(
                    "INSERT OR REPLACE INTO core_{}_prepared VALUES(1,?)",
                    D::NAME
                ),
                [prepared],
            )?;
            Ok(())
        })
        .await?;
    checkpoint("before pairing")?;
    store.set_mark(&preparation::<D>(), Some(&token)).await
}

fn observed(store: &Store) -> Result<(Option<i64>, Option<i64>)> {
    ensure!(
        matches!(store.backend, StorageBackend::Sqlite(_)),
        "SQLite required"
    );
    ensure!(
        !store.reset_timers_may_run(),
        "reset timers already started"
    );
    let epoch = |file| {
        store
            .origins
            .last_restore(file)
            .context("unobserved database")
    };
    Ok((epoch(DataFile::Main)?, epoch(DataFile::Ledger)?))
}

fn restore_key<D: Domain>() -> String {
    format!("{}_restore", D::NAME)
}

type Epochs = (Option<i64>, Option<i64>);

async fn reviewed<D: Domain>(store: &Store) -> Result<Epochs> {
    let current = observed(store)?;
    let recorded = store.mark(&restore_key::<D>()).await?;
    let reviewed: (Option<i64>, Option<i64>) = recorded
        .as_deref()
        .map(serde_json::from_str)
        .transpose()?
        .unwrap_or_default();
    ensure!(
        current == reviewed,
        "restored database requires operator reconciliation"
    );
    Ok(current)
}

struct Generations {
    moved: Option<String>,
    returned: Option<String>,
    prepared: Option<String>,
}

impl Generations {
    fn home<D: Back>(db: &Connection) -> Result<Self> {
        let moved = generation(db, D::TABLES[0])?;
        let returned = generation(db, &format!("core_{}_returned", D::NAME))?;
        let prepared = generation(db, &format!("core_{}_prepared", D::NAME))?;
        if moved.is_some() || returned.is_some() || prepared.is_some() {
            ensure!(
                ledger_format::required_reader(db)?.is_some_and(|n| n >= D::FORMAT),
                "missing ledger format"
            );
        }
        Ok(Self {
            moved,
            returned,
            prepared,
        })
    }

    fn verify(&self, main: &Self) -> Result<()> {
        if let Some(generation) = &self.moved {
            ensure!(
                main.moved
                    .as_ref()
                    .is_some_and(|m| m == &format!("moved:{generation}")
                        || m == &format!("moving:{generation}")),
                "another move owns the rows"
            );
        } else {
            ensure!(main.returned == self.returned, "another return");
            if let Some(mark) = &main.moved {
                let moving = mark.strip_prefix("moving:").context("not a pending move")?;
                uuid::Uuid::parse_str(moving)?;
                if self.returned.as_deref() != Some(moving) {
                    ensure!(
                        self.prepared.is_some() && self.prepared == main.prepared,
                        "unproven generation"
                    );
                }
            }
        }
        Ok(())
    }
}

async fn locate<D: Back<Rows = Rows>>(store: &Store, ledger: &Ledger) -> Result<Location> {
    let epochs = reviewed::<D>(store).await?;
    let look = ledger.clone();
    let (path, home) = tokio::task::spawn_blocking(move || {
        look.read(|db| {
            let path = Path::new(db.path().context("missing ledger path")?)
                .parent()
                .context("missing Home")?
                .to_owned();
            let tx = db.unchecked_transaction()?;
            anyhow::Ok((path, Generations::home::<D>(&tx)?))
        })
    })
    .await??;
    let main = Generations {
        moved: store.moved_mark::<D>().await?,
        returned: store.mark(&witness::<D>()).await?,
        prepared: store.mark(&preparation::<D>()).await?,
    };
    // Only attach a conflicting ledger for an explicitly reviewed restore.
    // Otherwise a probe of a foreign file could bind this Store to it.
    if let Err(error) = home.verify(&main) {
        if epochs == (None, None) {
            if main.moved.is_none() {
                store.locate_domain::<D>(Some(path)).await?;
            }
            return Err(error);
        }
        // Even an empty ledger can disagree about a previous return. Keep
        // that doubt durable before the shared reader could release a mark.
        if home.moved.is_none() && main.moved.as_deref() != Some(ledger_place::UNREADABLE) {
            fence::<D>(store).await?;
            store
                .set_moved_mark::<D>(Some(ledger_place::UNREADABLE))
                .await?;
        }
    }
    store.locate_domain::<D>(Some(path)).await?;
    let there = home.moved;
    store.connect_domain::<D>(ledger).await?;
    let stay = store.stay::<D>().await?;
    match stay.home() {
        Some(home) => {
            ensure!(there.is_some(), "ledger disagreement");
            Ok(Location::Home(home.read::<D, _>(D::read).await?))
        }
        None => {
            ensure!(there.is_none(), "missing domain");
            Ok(Location::Main)
        }
    }
}

async fn fence<D: Domain>(store: &Store) -> Result<()> {
    store
        .fence_moved::<D>(D::GUARDED, &["INSERT", "UPDATE", "DELETE"])
        .await
}

async fn move_rows<D: Back<Rows = Rows>>(
    store: &Store,
    ledger: &Ledger,
    home: &Path,
    floor: &Path,
    writes: &'static [u32],
) -> Result<()> {
    ledger_place::may_move::<D>(floor, writes)?;
    ensure!(
        locate::<D>(store, ledger).await? == Location::Main,
        "already moved"
    );
    fence::<D>(store).await?;
    checkpoint("after fences")?;
    prepare::<D>(store, ledger, floor, writes).await?;
    store.move_domain::<D>(home, ledger, floor, writes).await
}

async fn give_back<D: Back<Rows = Rows>>(store: &Store, ledger: &Ledger) -> Result<()> {
    ensure!(
        matches!(locate::<D>(store, ledger).await?, Location::Home(_)),
        "already in main"
    );
    // Older copies may lack some triggers. Reinstate all three before
    // publishing even the first witness of the return.
    fence::<D>(store).await?;
    checkpoint("after return fences")?;
    let mark = store
        .moved_mark::<D>()
        .await?
        .context("missing generation")?;
    let came = mark.strip_prefix("moved:").context("not moved")?.to_owned();
    // A witness by itself never passes the reader. Only the matching
    // ledger decision AND the main commit of the shared return do.
    store.set_mark(&witness::<D>(), Some(&came)).await?;
    checkpoint("after return witness")?;
    let last = Box::new(move |db: &Connection| {
        ensure!(
            generation(db, D::TABLES[0])?.as_ref() == Some(&came),
            "another generation"
        );
        db.execute(
            &format!(
                "INSERT OR REPLACE INTO core_{}_returned VALUES(1,?)",
                D::NAME
            ),
            [came],
        )?;
        checkpoint("inside the ledger commit")
    });
    let returning = store.go_back::<D>().await?;
    store.return_together(vec![returning], ledger, last).await
}

async fn choose<D: Back + Settle<With = ()>>(
    store: &Store,
    floor: &Path,
    keep: Keep,
    accept: &str,
    writes: &[u32],
) -> Result<()> {
    ledger_place::may_move::<D>(floor, writes)?;
    ensure!(
        reviewed::<D>(store).await? != (None, None),
        "no reviewed restore"
    );
    store.settle::<D>(keep, accept, &()).await?;
    if keep == Keep::Main {
        // Keep the paired return witness even when the files came from
        // different return cycles. A kill before this leaves a disagreement.
        let look = D::place(store).opened().context("missing ledger")?;
        let returned = tokio::task::spawn_blocking(move || {
            look.read(|db| generation(db, &format!("core_{}_returned", D::NAME)))
        })
        .await??;
        store.set_mark(&witness::<D>(), returned.as_deref()).await?;
    }
    Ok(())
}

impl Group {
    /// After locate has attached both files, show the shared review.
    pub async fn difference(self, store: &Store) -> Result<Option<Value>> {
        let _guard = store.quota_admission.startup.lock().await;
        match self {
            Self::Resets => {
                reviewed::<Resets>(store).await?;
                store.doubt::<Resets>(&()).await
            }
            Self::Admission => {
                reviewed::<Admission>(store).await?;
                store.doubt::<Admission>(&()).await
            }
        }
    }

    pub async fn settle(self, store: &Store, floor: &Path, keep: Keep, accept: &str) -> Result<()> {
        self.settle_as(store, floor, keep, accept, ledger_format::WRITES)
            .await
    }

    async fn settle_as(
        self,
        store: &Store,
        floor: &Path,
        keep: Keep,
        accept: &str,
        writes: &[u32],
    ) -> Result<()> {
        let _guard = store.quota_admission.startup.lock().await;
        match self {
            Self::Resets => choose::<Resets>(store, floor, keep, accept, writes).await,
            Self::Admission => choose::<Admission>(store, floor, keep, accept, writes).await,
        }
    }

    /// Explicit operator acknowledgement after reconciling this group's rows.
    /// Both epochs must still match the files reviewed. This records evidence
    /// only. It never changes a schedule, the timer gate or the independent
    /// withdrawal check in `restored_resets`. Ownership must still be verified.
    pub async fn acknowledge_restore(
        self,
        store: &Store,
        main: Option<i64>,
        ledger: Option<i64>,
    ) -> Result<()> {
        let _guard = store.quota_admission.startup.lock().await;
        ensure!(
            main.is_some() || ledger.is_some(),
            "no restore to acknowledge"
        );
        ensure!(observed(store)? == (main, ledger), "restore epochs changed");
        let key = match self {
            Self::Resets => restore_key::<Resets>(),
            Self::Admission => restore_key::<Admission>(),
        };
        let value = serde_json::to_string(&(main, ledger))?;
        store.set_mark(&key, Some(&value)).await
    }

    /// Read the committed owner before any timer or admission. Refuse a
    /// restored or unobserved file until a person reconciles it.
    pub async fn locate(self, store: &Store, ledger: &Ledger) -> Result<Location> {
        let _guard = store.quota_admission.startup.lock().await;
        match self {
            Self::Resets => locate::<Resets>(store, ledger).await,
            Self::Admission => locate::<Admission>(store, ledger).await,
        }
    }

    /// Only a later release may put this format in use.
    pub async fn move_home(
        self,
        store: &Store,
        ledger: &Ledger,
        home: &Path,
        floor: &Path,
    ) -> Result<()> {
        self.import(store, ledger, home, floor, ledger_format::WRITES)
            .await
    }

    async fn import(
        self,
        store: &Store,
        ledger: &Ledger,
        home: &Path,
        floor: &Path,
        writes: &'static [u32],
    ) -> Result<()> {
        let _guard = store.quota_admission.startup.lock().await;
        match self {
            Self::Resets => move_rows::<Resets>(store, ledger, home, floor, writes).await,
            Self::Admission => move_rows::<Admission>(store, ledger, home, floor, writes).await,
        }
    }

    /// Only at a quiescent start of a release which writes this format.
    pub async fn return_main(self, store: &Store, ledger: &Ledger) -> Result<()> {
        ensure!(
            ledger_format::WRITES.contains(&QUOTA_ADMISSION),
            "rollback_release_unverified"
        );
        self.export(store, ledger).await
    }

    async fn export(self, store: &Store, ledger: &Ledger) -> Result<()> {
        let _guard = store.quota_admission.startup.lock().await;
        match self {
            Self::Resets => give_back::<Resets>(store, ledger).await,
            Self::Admission => give_back::<Admission>(store, ledger).await,
        }
    }
}
