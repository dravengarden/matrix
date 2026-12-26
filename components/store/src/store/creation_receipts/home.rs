//! The two sets of permanent operation keys. Offline moves only. No live
//! configuration selects either one. A return never removes other settings.
use std::path::Path;

use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension as _, params};

use crate::{
    actor_ledger::{CoreTx, Ledger},
    ledger_format,
    store::{
        DomainPlace, StorageBackend, Store,
        ledger_place::{Condition, Domain, Place, Return, Settle, UNREADABLE, says},
        observed_sql as sql,
        session_marks::births::keyed::Keys,
        supply::dispatch::{Holds, registry_here},
    },
};

pub(in crate::store) mod settle;
#[cfg(test)]
mod tests;

type Claims = Vec<(String, String, i64, i64)>;
type Reservations = Vec<(String, String, String, String)>;

impl Domain for Keys {
    const FORMAT: u32 = ledger_format::SESSION_BIRTHS;
    const REPEATS: bool = true;
    const GUARDED: &'static [&'static str] = &["settings"];
    const COPY_IN_DOUBT: bool = true;
    fn guard_rows(change: &str) -> Option<&'static str> {
        Some(match change {
            "INSERT" => "NEW.key GLOB 'session-create:*'",
            "DELETE" => "OLD.key GLOB 'session-create:*'",
            _ => "OLD.key GLOB 'session-create:*' OR NEW.key GLOB 'session-create:*'",
        })
    }
    type Rows = Claims;

    fn place(store: &Store) -> &Place<Self> {
        &store.moved.creations
    }

    async fn read_main(store: &Store) -> Result<Claims> {
        let StorageBackend::Sqlite(db) = &store.backend else {
            bail!("SQLite only")
        };
        Ok(sql::query_as(
            "SELECT key,value,revision,updated_at_ms FROM settings
            WHERE key GLOB 'session-create:*' ORDER BY key",
        )
        .fetch_all(&db.pool)
        .await?)
    }

    fn read(db: &Connection) -> Result<Claims> {
        let mut query = db.prepare(
            "SELECT key,value,revision,updated_at_ms FROM core_birth_receipts ORDER BY key",
        )?;
        Ok(query
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    fn write(tx: &CoreTx<'_, Self>, rows: &Claims, now: i64) -> Result<()> {
        let mut put = tx.prepare("INSERT INTO core_birth_receipts VALUES(?,?,?,?)")?;
        for (key, value, revision, at) in rows {
            put.execute(params![key, value, revision, at])?;
        }
        tx.execute(
            "INSERT INTO core_birth_moved(singleton,at_ms) VALUES(1,?)",
            [now],
        )?;
        Ok(())
    }
}

impl Domain for Holds {
    const FORMAT: u32 = ledger_format::DISPATCH_HOLDS;
    const REPEATS: bool = true;
    const GUARDED: &'static [&'static str] = &["pi_dispatch_reservations"];
    const COPY_IN_DOUBT: bool = true;
    type Rows = Reservations;
    fn place(store: &Store) -> &Place<Self> {
        &store.moved.dispatch_holds
    }

    async fn condition(store: &Store) -> Result<Condition> {
        registry_here(store).await
    }

    async fn read_main(store: &Store) -> Result<Reservations> {
        let StorageBackend::Sqlite(db) = &store.backend else {
            bail!("SQLite only")
        };
        Ok(sql::query_as(
            "SELECT owner_user_id,operation_id,recipient_digest,dispatch_digest
            FROM pi_dispatch_reservations ORDER BY owner_user_id,operation_id",
        )
        .fetch_all(&db.pool)
        .await?)
    }

    fn read(db: &Connection) -> Result<Reservations> {
        let mut query = db.prepare(
            "SELECT owner_user_id,operation_id,recipient_digest,dispatch_digest
            FROM core_dispatch_holds ORDER BY owner_user_id,operation_id",
        )?;
        Ok(query
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    fn write(tx: &CoreTx<'_, Self>, rows: &Reservations, now: i64) -> Result<()> {
        let mut put = tx.prepare("INSERT INTO core_dispatch_holds VALUES(?,?,?,?)")?;
        for (owner, op, recipient, proof) in rows {
            put.execute(params![owner, op, recipient, proof])?;
        }
        tx.execute(
            "INSERT INTO core_dispatch_moved(singleton,at_ms) VALUES(1,?)",
            [now],
        )?;
        Ok(())
    }
}

/// A restored main Store from before a completed return has no current
/// mark. Require the return generation as well, even for an empty set.
async fn last_return<D: Domain>(ledger: &Ledger) -> Result<Option<String>> {
    let ledger = ledger.clone();
    tokio::task::spawn_blocking(move || {
        ledger.read(|db| {
            let table = format!("core_{}_returned", D::NAME);
            let last: Option<String> = if says(db, &table)?.is_some() {
                db.query_row(
                    &format!("SELECT generation FROM {table} WHERE singleton=1"),
                    [],
                    |r| r.get(0),
                )
                .optional()?
            } else {
                None
            };
            Ok(last)
        })
    })
    .await?
}

pub(in crate::store) async fn locate<D: Domain>(
    store: &Store,
    home: &Path,
    ledger: &Ledger,
) -> Result<DomainPlace> {
    ensure!(
        matches!(store.backend, StorageBackend::Sqlite(_)),
        "SQLite only"
    );
    store.locate_domain::<D>(Some(home.to_owned())).await?;
    store.connect_domain::<D>(ledger).await?;
    let place = store.place_of::<D>().await;
    if place == DomainPlace::Main
        && let Some(generation) = last_return::<D>(ledger).await?
        && store.mark(&format!("{}.returned", D::NAME)).await? != Some(generation)
    {
        store
            .close_domain::<D>("different receipt return generations")
            .await;
        store.note_found::<D>(UNREADABLE).await?;
        bail!("different receipt return generations");
    }
    Ok(place)
}

pub(in crate::store) async fn back<D: Return>(store: &Store, ledger: &Ledger) -> Result<()> {
    let mark = store
        .moved_mark::<D>()
        .await?
        .context("missing receipt mark")?;
    let look = ledger.clone();
    let generation: String = tokio::task::spawn_blocking(move || {
        look.read(|db| {
            Ok(db.query_row(
                &format!("SELECT generation FROM core_{}_moved", D::NAME),
                [],
                |r| r.get(0),
            )?)
        })
    })
    .await??;
    ensure!(
        !generation.is_empty() && mark == format!("moved:{generation}"),
        "different receipt generations"
    );
    store.return_domain::<D>(ledger).await
}

#[derive(Clone, Copy)]
pub enum ReceiptDomain {
    Births,
    Dispatch,
}

impl ReceiptDomain {
    /// Locate at an exclusive start, before recovering any pending claims.
    ///
    /// # Errors
    /// Missing evidence leaves the domain closed for shared settlement.
    pub async fn locate(self, store: &Store, home: &Path, ledger: &Ledger) -> Result<DomainPlace> {
        match self {
            Self::Births => locate::<Keys>(store, home, ledger).await,
            Self::Dispatch => locate::<Holds>(store, home, ledger).await,
        }
    }

    /// Offline only. No release enables either writer.
    ///
    /// # Errors
    /// Refuses unverified rollback readers, incomplete prerequisites and ambiguous ownership.
    pub async fn move_home(
        self,
        store: &Store,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
    ) -> Result<()> {
        let writes = store.moved.writes();
        let format = match self {
            Self::Births => Keys::FORMAT,
            Self::Dispatch => Holds::FORMAT,
        };
        ensure!(
            writes.contains(&format) && ledger_format::reader_floor(floor) >= format,
            "rollback_release_unverified"
        );
        self.locate(store, home, ledger).await?;
        match self {
            Self::Births => store.move_domain::<Keys>(home, ledger, floor, writes).await,
            Self::Dispatch => {
                store
                    .move_domain::<Holds>(home, ledger, floor, writes)
                    .await
            }
        }
    }

    /// # Errors
    /// Refuses a different generation or an incomplete copy.
    pub async fn return_main(self, store: &Store, ledger: &Ledger) -> Result<()> {
        match self {
            Self::Births => back::<Keys>(store, ledger).await,
            Self::Dispatch => back::<Holds>(store, ledger).await,
        }
    }
}
