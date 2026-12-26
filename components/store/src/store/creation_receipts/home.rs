//! The two sets of permanent operation keys. Offline moves only. No live
//! configuration selects either one. A return never removes other settings.
use std::path::Path;

use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension as _, params};
use serde_json::json;

use crate::{
    actor_ledger::{CoreTx, Ledger},
    ledger_format,
    store::{
        DomainPlace, StorageBackend, Store,
        ledger_place::{Back, Condition, Domain, MARKS, Place, Table, has, says},
        observed_sql as sql,
        session_marks::births::keyed::Keys,
        supply::dispatch::{Holds, registry_here},
    },
};

#[cfg(test)]
mod tests;

type Claims = Vec<(String, String, i64, i64)>;
type Reservations = Vec<(String, String, String, String)>;

impl Domain for Keys {
    const FORMAT: u32 = ledger_format::SESSION_BIRTHS;
    const REPEATS: bool = true;
    const PREPARE: bool = true;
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
        tx.execute("DELETE FROM core_birth_prepared", [])?;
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

impl Back for Keys {
    const PERMANENT_KEYS: bool = true;
    const TABLES: &'static [&'static str] = &["core_birth_receipts", "core_birth_moved"];
    fn for_main(db: &Connection) -> Result<Claims> {
        Self::read(db)
    }
    fn tables(rows: &Claims) -> Result<Vec<Table>> {
        Ok(vec![Table {
            name: "settings",
            key: &["key"],
            kept: &[],
            rows: rows
                .iter()
                .map(|(key, value, revision, at)| {
                    json!({
                        "key":key,"value":value,"revision":revision,"updated_at_ms":at
                    })
                })
                .collect(),
        }])
    }
}

impl Domain for Holds {
    const FORMAT: u32 = ledger_format::DISPATCH_HOLDS;
    const REPEATS: bool = true;
    const PREPARE: bool = true;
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
        tx.execute("DELETE FROM core_dispatch_prepared", [])?;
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

impl Back for Holds {
    const PERMANENT_KEYS: bool = true;
    const TABLES: &'static [&'static str] = &["core_dispatch_holds", "core_dispatch_moved"];
    fn for_main(db: &Connection) -> Result<Reservations> {
        Self::read(db)
    }
    fn tables(rows: &Reservations) -> Result<Vec<Table>> {
        Ok(vec![Table {
            name: "pi_dispatch_reservations", key: &["owner_user_id","operation_id"],kept:&[],
            rows: rows.iter().map(|(owner,op,recipient,proof)|json!({
                "owner_user_id":owner,"operation_id":op,"recipient_digest":recipient,"dispatch_digest":proof
            })).collect(),
        }])
    }
}

async fn fence_settings(store: &Store) -> Result<()> {
    let StorageBackend::Sqlite(db) = &store.backend else {
        bail!("SQLite only")
    };
    for (verb, predicate) in [
        ("INSERT", "NEW.key GLOB 'session-create:*'"),
        ("DELETE", "OLD.key GLOB 'session-create:*'"),
        (
            "UPDATE",
            "OLD.key GLOB 'session-create:*' OR NEW.key GLOB 'session-create:*'",
        ),
    ] {
        sql::query(&format!(
            "CREATE TRIGGER IF NOT EXISTS birth_lock_{verb} BEFORE {verb} ON settings
            WHEN ({predicate}) AND EXISTS(SELECT 1 FROM agent_api_operations
            WHERE owner_user_id='{MARKS}' AND parent_session_id='' AND operation_id='birth')
            BEGIN SELECT RAISE(ABORT,'creation receipts have moved'); END"
        ))
        .execute(&db.pool)
        .await?;
    }
    Ok(())
}

/// A restored main Store from before a completed return has no current
/// mark. Require the return generation as well, even for an empty set.
async fn check_return<D: Back>(store: &Store, ledger: &Ledger) -> Result<()> {
    let current = store.moved_mark::<D>().await?;
    let returned = store.mark(&format!("{}.returned", D::NAME)).await?;
    let ledger = ledger.clone();
    tokio::task::spawn_blocking(move || {
        ledger.read(|db| {
            let table = format!("core_{}_returned", D::NAME);
            if says(db, &format!("core_{}_moved", D::NAME))? == Some(true) {
                return Ok(());
            }
            if let Some(mark) = current
                && Some(&mark) != returned.as_ref()
            {
                let prepared: String = db.query_row(
                    &format!(
                        "SELECT generation FROM core_{}_prepared WHERE singleton=1",
                        D::NAME
                    ),
                    [],
                    |r| r.get(0),
                )?;
                ensure!(
                    mark == format!("moving:{prepared}"),
                    "unproven empty receipt ledger"
                );
            }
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
            ensure!(
                returned == last.map(|g| format!("moving:{g}")),
                "different receipt return generations"
            );
            Ok(())
        })
    })
    .await?
}

async fn locate<D: Back>(store: &Store, home: &Path, ledger: &Ledger) -> Result<DomainPlace> {
    ensure!(
        matches!(store.backend, StorageBackend::Sqlite(_)),
        "SQLite only"
    );
    let result = async {
        check_return::<D>(store, ledger).await?;
        store.locate_domain::<D>(Some(home.to_owned())).await?;
        store.connect_domain::<D>(ledger).await?;
        Ok(store.place_of::<D>().await)
    }
    .await;
    if result.is_err() {
        store
            .close_domain::<D>("cannot prove the receipt generation")
            .await;
    }
    result
}

async fn back<D: Back>(store: &Store, ledger: &Ledger) -> Result<()> {
    let returning = store.go_back::<D>().await?;
    let mark = store.moved_mark::<D>().await?.context("no receipt mark")?;
    let generation = mark
        .strip_prefix("moved:")
        .filter(|s| !s.is_empty())
        .context("unfinished move")?
        .to_owned();
    let check = move |db: &Connection| {
        ensure!(has::<D>(db)?, "receipt domain is missing");
        let found: String = db.query_row(
            &format!("SELECT generation FROM core_{}_moved", D::NAME),
            [],
            |r| r.get(0),
        )?;
        ensure!(found == generation, "different receipt generations");
        Ok(())
    };
    let look = ledger.clone();
    let before = check.clone();
    tokio::task::spawn_blocking(move || look.read(before)).await??;
    store
        .return_together(vec![returning], ledger, Box::new(check))
        .await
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
            Self::Births => {
                fence_settings(store).await?;
                store.move_domain::<Keys>(home, ledger, floor, writes).await
            }
            Self::Dispatch => {
                store
                    .fence_moved::<Holds>(
                        &["pi_dispatch_reservations"],
                        &["INSERT", "UPDATE", "DELETE"],
                    )
                    .await?;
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
