//! Offline Supply and Portolan moves. Their main rows remain a frozen copy:
//! foreign keys still name them and no release writes either ledger domain.
//! The operator must open the two databases exclusively for a move or repair.
use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx, Ledger},
    digest::hex_sha256,
    ledger_format,
    store::{
        DomainPlace, StorageBackend, Store,
        ledger_place::{Condition, Domain, Place, Return},
        observed_sql as sql,
    },
};
use anyhow::{Context as _, Result, bail, ensure};
use std::path::Path;

mod rows;
pub use rows::Rows;
use rows::Table;

#[cfg(test)]
mod tests;

/// These move independently. No release selects either one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Collection {
    Supply,
    Portolan,
}

trait Set: CoreTables + Send + Sync + Sized {
    const AFTER: &'static str;
    const TABLES: &'static [Table];
    fn slot(store: &Store) -> &Place<Self>;
}

pub(in crate::store) struct Supply;
pub(in crate::store) struct Portolan;

impl Set for Supply {
    // The registry mover is developed separately. Absent evidence refuses the move.
    const AFTER: &'static str = "account_registry";
    const TABLES: &'static [Table] = rows::SUPPLY;

    fn slot(store: &Store) -> &Place<Self> {
        &store.moved.supply
    }
}

impl Set for Portolan {
    const AFTER: &'static str = "catalog";
    const TABLES: &'static [Table] = rows::PORTOLAN;

    fn slot(store: &Store) -> &Place<Self> {
        &store.moved.portolan
    }
}

async fn prerequisite<D: Set>(store: &Store) -> Result<Condition> {
    let name = D::AFTER;
    let mark = store.mark(name).await?;
    let expected = mark
        .as_deref()
        .and_then(|s| s.strip_prefix("moved:"))
        .filter(|s| !s.is_empty() && !s.contains(':'))
        .with_context(|| format!("{name} must move before {}", D::NAME))?
        .to_owned();
    Ok(Box::new(move |db| {
        let query = format!("SELECT generation FROM core_{name}_moved WHERE singleton=1");
        let found: String = db.query_row(&query, [], |r| r.get(0))?;
        ensure!(found == expected, "{name} is from another move");
        if name == "catalog" {
            let owed: bool =
                db.query_row("SELECT EXISTS(SELECT 1 FROM core_catalog_owed)", [], |r| {
                    r.get(0)
                })?;
            ensure!(!owed, "finish the catalog writes before moving Portolan");
        }
        Ok(())
    }))
}

macro_rules! collection {
    ($part:ident, $name:literal) => {
        impl CoreTables for $part {
            const NAME: &'static str = $name;
            const STEPS: &'static [&'static str] = &[concat!(
                "CREATE TABLE core_",
                $name,
                "_rows(
                    source TEXT NOT NULL, position INTEGER NOT NULL, cells TEXT NOT NULL,
                    PRIMARY KEY(source,position)
                ) STRICT;
                CREATE TABLE core_",
                $name,
                "_moved(
                    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                    digest TEXT NOT NULL, at_ms INTEGER NOT NULL,
                    generation TEXT NOT NULL DEFAULT ''
                ) STRICT;"
            )];
        }

        impl Domain for $part {
            const FORMAT: u32 = ledger_format::SUPPLY_PORTOLAN;
            const REPEATS: bool = true;
            const CHOICE: bool = true;
            type Rows = Rows;

            fn place(store: &Store) -> &Place<Self> {
                Self::slot(store)
            }

            async fn read_main(store: &Store) -> Result<Rows> {
                rows::main::<Self>(store).await
            }

            async fn condition(store: &Store) -> Result<Condition> {
                prerequisite::<Self>(store).await
            }

            fn read(db: &Connection) -> Result<Rows> {
                rows::read::<Self>(db)
            }

            fn write(tx: &CoreTx<'_, Self>, rows: &Rows, at_ms: i64) -> Result<()> {
                rows::write::<Self>(tx, rows, at_ms)
            }
        }

        impl Return for $part {
            async fn write_main(store: &Store, rows: Rows) -> Result<()> {
                // The copy has never been editable. Never overwrite a different copy
                // during a normal return, even if an old backup has the same mark.
                check_copy::<Self>(store, rows).await
            }

            async fn check_main(store: &Store, rows: Rows) -> Result<()> {
                check_copy::<Self>(store, rows).await
            }

            fn clear(tx: &CoreTx<'_, Self>) -> Result<()> {
                tx.execute(concat!("DELETE FROM core_", $name, "_rows"), [])?;
                #[cfg(test)]
                crate::store::preferences::faults::hit("inside the collection return")?;
                tx.execute(concat!("DELETE FROM core_", $name, "_moved"), [])?;
                Ok(())
            }
        }
    };
}
collection!(Supply, "supply");
collection!(Portolan, "portolan");

// Scoped to one operator decision, including the final check under the moving fence.
tokio::task_local! { static KEEP_MAIN: String; }

async fn check_copy<D: Set + Domain<Rows = Rows>>(store: &Store, rows: Rows) -> Result<()> {
    let main = D::read_main(store).await?;
    let agrees = match KEEP_MAIN.try_with(Clone::clone) {
        Ok(accept) => rows::pair::<D>(&main, &rows)? == accept,
        Err(_) => main == rows,
    };
    ensure!(agrees, "the two copies of {} differ", D::NAME);
    Ok(())
}

async fn fence<D: Set + Domain>(store: &Store) -> Result<()> {
    let tables: Vec<_> = D::TABLES.iter().map(|t| t.0).collect();
    store
        .fence_moved::<D>(&tables, &["INSERT", "UPDATE", "DELETE"])
        .await
}

async fn inspect<D: Set + Domain<Rows = Rows>>(store: &Store) -> Result<Rows> {
    let stay = store.stay::<D>().await?;
    let main = D::read_main(store).await?;
    if let Some(home) = stay.home() {
        ensure!(
            store.is_of_last_move::<D>(home).await?,
            "another move of {}",
            D::NAME
        );
        let check = prerequisite::<D>(store).await?;
        let rows = home
            .read::<D, _>(move |db| {
                check(db)?;
                D::read(db)
            })
            .await?;
        ensure!(rows == main, "the two copies of {} differ", D::NAME);
        Ok(rows)
    } else {
        store.still_in_main::<D>().await?;
        Ok(main)
    }
}

async fn locate<D: Set + Domain<Rows = Rows>>(store: &Store, home: &Path) -> Result<DomainPlace> {
    store.locate_domain::<D>(Some(home.to_owned())).await?;
    if store.place_of::<D>().await == DomainPlace::Home {
        fence::<D>(store).await?;
    }
    inspect::<D>(store).await?;
    Ok(store.place_of::<D>().await)
}

async fn send<D: Set + Domain<Rows = Rows>>(
    store: &Store,
    home: &Path,
    ledger: &Ledger,
    floor: &Path,
    writes: &'static [u32],
) -> Result<()> {
    ensure!(
        writes.contains(&D::FORMAT) && ledger_format::reader_floor(floor) >= D::FORMAT,
        "rollback_release_unverified"
    );
    locate::<D>(store, home).await?;
    fence::<D>(store).await?;
    store.move_domain::<D>(home, ledger, floor, writes).await?;
    inspect::<D>(store).await?;
    Ok(())
}

async fn back<D: Set + Return<Rows = Rows>>(store: &Store, ledger: &Ledger) -> Result<()> {
    inspect::<D>(store).await?;
    verify_ledger::<D>(store, ledger).await?;
    store.return_domain::<D>(ledger).await
}

// Never clear a different ledger supplied by the caller.
async fn verify_ledger<D: Set + Domain<Rows = Rows>>(store: &Store, ledger: &Ledger) -> Result<()> {
    let stay = store.stay::<D>().await?;
    let home = stay
        .home()
        .context("the domain is still in the main Store")?;
    let generation = |db: &Connection| -> Result<String> {
        let query = format!("SELECT generation FROM core_{}_moved", D::NAME);
        Ok(db.query_row(&query, [], |r| r.get(0))?)
    };
    let expected = home.read::<D, _>(generation).await?;
    let ledger = ledger.clone();
    let found = tokio::task::spawn_blocking(move || ledger.read(generation)).await??;
    ensure!(
        !expected.is_empty() && found == expected,
        "different Home ledger"
    );
    Ok(())
}

/// Bind a repair decision to the copies shown to the operator.
async fn difference<D: Set + Domain<Rows = Rows>>(store: &Store) -> Result<String> {
    let main = D::read_main(store).await?;
    if store.place_of::<D>().await == DomainPlace::Lost {
        let mark = store.mark(D::NAME).await?.context("missing move mark")?;
        return Ok(hex_sha256(&serde_json::to_vec(&(D::NAME, mark, main))?));
    }
    let stay = store.stay::<D>().await?;
    let home = stay
        .home()
        .context("the domain is still in the main Store")?;
    let rows = home.read::<D, _>(D::read).await?;
    rows::pair::<D>(&main, &rows)
}

async fn settle<D: Set + Return<Rows = Rows>>(
    store: &Store,
    ledger: &Ledger,
    keep: DomainPlace,
    accept: &str,
) -> Result<()> {
    ensure!(difference::<D>(store).await? == accept, "choice expired");
    if store.place_of::<D>().await == DomainPlace::Lost {
        ensure!(keep == DomainPlace::Main, "only the main Store remains");
        return store.leave_lost_domain::<D>().await;
    }
    verify_ledger::<D>(store, ledger).await?;
    match keep {
        DomainPlace::Main => {
            KEEP_MAIN
                .scope(accept.to_owned(), store.refuse_ledger::<D>(ledger))
                .await
        }
        DomainPlace::Home => {
            let check = prerequisite::<D>(store).await?;
            let stay = store.stay::<D>().await?;
            let home = stay.home().context("no ledger")?;
            let (rows, generation) = home
                .read::<D, _>(move |db| {
                    check(db)?;
                    let query = format!("SELECT generation FROM core_{}_moved", D::NAME);
                    let generation: String = db.query_row(&query, [], |r| r.get(0))?;
                    ensure!(!generation.is_empty(), "missing move generation");
                    Ok((D::read(db)?, generation))
                })
                .await?;
            rows::restore::<D>(store, &rows, &generation, accept).await
        }
        _ => bail!("choose the main Store or Home"),
    }
}

macro_rules! run {
    ($which:expr, $operation:ident, $($arg:expr),+) => {
        match $which {
            Collection::Supply => $operation::<Supply>($($arg),+).await,
            Collection::Portolan => $operation::<Portolan>($($arg),+).await,
        }
    };
}

impl Collection {
    /// Locate and verify the source before use, including after a restart.
    ///
    /// # Errors
    /// Unreadable or inconsistent copies require recovery before serving.
    pub async fn locate(self, store: &Store, home: &Path) -> Result<DomainPlace> {
        run!(self, locate, store, home)
    }

    /// Read the selected source after location.
    ///
    /// # Errors
    /// A missing generation, changed dependency or copy disagreement refuses the read.
    pub async fn read(self, store: &Store) -> Result<Rows> {
        run!(self, inspect, store)
    }

    /// Move under the release's writer policy.
    ///
    /// # Errors
    /// Refused until the reader floor, writer release and predecessor all agree.
    pub async fn move_to_home(
        self,
        store: &Store,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
    ) -> Result<()> {
        run!(
            self,
            send,
            store,
            home,
            ledger,
            floor,
            ledger_format::WRITES
        )
    }

    /// Give a verified frozen copy back to the main Store.
    ///
    /// # Errors
    /// Refuses a different generation or changed rows.
    pub async fn return_to_main(self, store: &Store, ledger: &Ledger) -> Result<()> {
        run!(self, back, store, ledger)
    }

    /// Token for an explicit choice after a failed location.
    ///
    /// # Errors
    /// An unreadable source cannot be compared.
    pub async fn difference(self, store: &Store) -> Result<String> {
        run!(self, difference, store)
    }

    /// Only on a person's explicit selection of the surviving copy.
    ///
    /// # Errors
    /// Refuses a stale choice or a restore that cannot satisfy all constraints.
    pub async fn settle(
        self,
        store: &Store,
        ledger: &Ledger,
        keep: DomainPlace,
        accept: &str,
    ) -> Result<()> {
        run!(self, settle, store, ledger, keep, accept)
    }
}
