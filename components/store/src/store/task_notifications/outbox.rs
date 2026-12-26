//! The startup-only handoff of accepted occurrences and route advice.
//! No caller requests a move in this release. Event and call transactions
//! must stop using INSERT_INTENT before enabling it. The fence aborts any
//! such transaction in full, never acknowledging an event without its intent.
use crate::{
    actor_ledger::{CoreTables, CoreTx, Ledger},
    ledger_format,
    store::{
        DomainPlace, StorageBackend, Store,
        ledger_place::{Back, Domain, Place, Table, says},
        observed_sql as sql,
    },
};
use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension as _};
use std::path::Path;

pub(super) mod access;
mod rows;
#[cfg(test)]
mod tests;

pub(in crate::store) struct Outbox;

impl CoreTables for Outbox {
    const NAME: &'static str = "outbox";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_outbox_intents(
            dedupe_key TEXT PRIMARY KEY, owner_user_id TEXT NOT NULL,
            session_id TEXT NOT NULL, category TEXT NOT NULL CHECK(category IN ('input','failure','completion')),
            destination TEXT NOT NULL, marker TEXT NOT NULL, due_at_ms INTEGER NOT NULL,
            expires_at_ms INTEGER NOT NULL, state TEXT NOT NULL CHECK(state IN ('pending','resolved','expired')),
            expanded_at_ms INTEGER, created_at_ms INTEGER NOT NULL
        ) STRICT;
        CREATE INDEX core_outbox_due ON core_outbox_intents(due_at_ms)
            WHERE state='pending' AND expanded_at_ms IS NULL;
        CREATE TABLE core_outbox_routes(
            execution_id TEXT PRIMARY KEY, parent_session_id TEXT NOT NULL, execution_kind TEXT NOT NULL,
            receipt_json TEXT NOT NULL, created_at_ms INTEGER NOT NULL
        ) STRICT;
        CREATE TABLE core_outbox_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            at_ms INTEGER NOT NULL, generation TEXT NOT NULL DEFAULT '', return_id TEXT
        ) STRICT;
        CREATE TABLE core_outbox_prepared(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1), generation TEXT NOT NULL
        ) STRICT;
        CREATE TABLE core_outbox_returned(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1), generation TEXT NOT NULL
        ) STRICT;
    "];
}

fn pool(store: &Store) -> Result<&sqlx::SqlitePool> {
    let StorageBackend::Sqlite(db) = &store.backend else {
        bail!("outbox move requires SQLite")
    };
    Ok(&db.pool)
}

fn generation(db: &Connection) -> Result<String> {
    let value: String = db.query_row("SELECT generation FROM core_outbox_moved", [], |row| {
        row.get(0)
    })?;
    ensure!(!value.is_empty(), "missing outbox generation");
    Ok(value)
}

fn return_id(db: &Connection) -> Result<String> {
    Ok(
        db.query_row("SELECT return_id FROM core_outbox_moved", [], |row| {
            row.get(0)
        })?,
    )
}

fn last_return(db: &Connection) -> Result<Option<String>> {
    Ok(db
        .query_row("SELECT generation FROM core_outbox_returned", [], |row| {
            row.get(0)
        })
        .optional()?)
}

async fn main_return(pool: &sqlx::SqlitePool) -> Result<Option<String>> {
    let installed: bool = sql::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='outbox_returned')",
    )
    .fetch_one(pool)
    .await?;
    if !installed {
        return Ok(None);
    }
    Ok(sql::query_scalar("SELECT generation FROM outbox_returned")
        .fetch_optional(pool)
        .await?)
}

fn ensure_empty(db: &Connection) -> Result<()> {
    let rows: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM core_outbox_intents)
        OR EXISTS(SELECT 1 FROM core_outbox_routes)",
        [],
        |row| row.get(0),
    )?;
    ensure!(!rows, "outbox rows without their generation");
    Ok(())
}

// Neither moving nor returning may schedule an audience again. An interrupted
// handoff has to be reconciled by the delivery owner before changing places.
fn ready(db: &Connection) -> Result<()> {
    ensure!(
        says(db, "core_notifications_moved")? == Some(true),
        "move notification deliveries first"
    );
    let claimed: Option<String> = db
        .query_row(
            "SELECT push FROM core_notifications_deliveries WHERE push IS NOT NULL LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(push) = claimed {
        bail!("uncertain notification push {push} requires reconciliation");
    }
    let taken: Option<String> = db
        .query_row(
            "SELECT i.dedupe_key FROM core_outbox_intents i JOIN core_notifications_intents n
         ON n.dedupe_key=i.dedupe_key WHERE i.state='pending' AND i.expanded_at_ms IS NULL LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(key) = taken {
        bail!("uncertain notification handoff {key} requires reconciliation");
    }
    Ok(())
}

impl Store {
    /// Called before producers or delivery start. A stale copy must never offer
    /// an old pending occurrence, even after a completed return emptied Home.
    pub async fn locate_outbox(&self, home: &Path, ledger: &Ledger) -> Result<DomainPlace> {
        if let Err(error) = self.check_outbox(home, ledger).await {
            self.close_domain::<Outbox>("outbox evidence needs reconciliation")
                .await;
            return Err(error);
        }
        Ok(self.place_of::<Outbox>().await)
    }

    async fn check_outbox(&self, home: &Path, ledger: &Ledger) -> Result<()> {
        let returned = main_return(pool(self)?).await?;
        let mark = self.moved_mark::<Outbox>().await?;
        let look = ledger.clone();
        tokio::task::spawn_blocking(move || {
            look.read(|db| {
                match says(db, "core_outbox_moved")? {
                    None => ensure!(
                        returned.is_none() && mark.is_none(),
                        "missing outbox ledger"
                    ),
                    Some(true) => {
                        let active = generation(db)?;
                        ensure!(
                            mark.as_deref().and_then(|s| s.split_once(':')).is_some_and(
                                |(step, id)| matches!(step, "moving" | "moved") && id == active
                            ),
                            "outbox generation mismatch"
                        );
                        ready(db)?;
                    }
                    Some(false) => {
                        ensure_empty(db)?;
                        ensure!(
                            last_return(db)? == returned,
                            "outbox return generation mismatch"
                        );
                        if let Some(mark) = mark {
                            let prepared: String = db.query_row(
                                "SELECT generation FROM core_outbox_prepared",
                                [],
                                |row| row.get(0),
                            )?;
                            ensure!(
                                !prepared.is_empty()
                                    && mark.strip_prefix("moving:") == Some(prepared.as_str()),
                                "empty ledger for a different outbox move"
                            );
                        }
                        if returned.is_some() {
                            ready(db)?;
                        }
                    }
                }
                Ok(())
            })
        })
        .await??;
        self.locate_domain::<Outbox>(Some(home.to_owned())).await?;
        self.connect_domain::<Outbox>(ledger).await
    }

    /// Only at startup, with delivery stopped. The production writer list
    /// deliberately excludes this domain.
    pub async fn move_outbox(&self, home: &Path, ledger: &Ledger, floor: &Path) -> Result<()> {
        self.move_outbox_as(home, ledger, floor, self.moved.writes())
            .await
    }

    async fn move_outbox_as(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
        writes: &'static [u32],
    ) -> Result<()> {
        ensure!(
            writes.contains(&Outbox::FORMAT)
                && ledger_format::reader_floor(floor) >= Outbox::FORMAT,
            "rollback_release_unverified"
        );
        if self.locate_outbox(home, ledger).await? == DomainPlace::Home {
            return Ok(());
        }
        // This witness is installed only by a future writer, never by a reader.
        sql::query(
            "CREATE TABLE IF NOT EXISTS outbox_returned(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1), generation TEXT NOT NULL) STRICT",
        )
        .execute(pool(self)?)
        .await?;
        self.fence_moved::<Outbox>(
            &[
                "notification_intents",
                "route_receipts",
                "outbox_returned",
                "notification_deliveries",
            ],
            &["INSERT", "UPDATE", "DELETE"],
        )
        .await?;
        let Some(mut leaving) = self.leave::<Outbox>(ledger).await? else {
            return Ok(());
        };
        // An empty schema from an unrelated attempt cannot settle a moving mark.
        let prepared = ledger
            .core::<Outbox, _>(crate::actor_ledger::WriteClass::Control, |tx| {
                let id = uuid::Uuid::new_v4().simple().to_string();
                tx.execute(
                    "INSERT OR REPLACE INTO core_outbox_prepared VALUES(1,?)",
                    [&id],
                )?;
                Ok(id)
            })
            .await?;
        leaving.prepared = Some(prepared);
        self.move_together(vec![leaving], home, ledger, floor, writes, None)
            .await
    }

    /// The ledger relinquishes the rows only after verifying the entire main
    /// commit. The witness is deliberately outside the set of cleared tables.
    pub async fn return_outbox(&self, home: &Path, ledger: &Ledger) -> Result<()> {
        self.return_outbox_as(home, ledger, self.moved.writes())
            .await
    }

    async fn return_outbox_as(&self, home: &Path, ledger: &Ledger, writes: &[u32]) -> Result<()> {
        ensure!(
            writes.contains(&Outbox::FORMAT),
            "rollback_release_unverified"
        );
        if self.locate_outbox(home, ledger).await? == DomainPlace::Main {
            return Ok(());
        }
        let back = self.go_back::<Outbox>().await?;
        // A backup made after an abandoned main commit must not match a retry.
        ledger
            .core::<Outbox, _>(crate::actor_ledger::WriteClass::Control, |tx| {
                let id = uuid::Uuid::new_v4().simple().to_string();
                ensure!(
                    tx.execute("UPDATE core_outbox_moved SET return_id=?", [id])? == 1,
                    "missing outbox generation"
                );
                Ok(())
            })
            .await?;
        self.return_together(
            vec![back],
            ledger,
            Box::new(|db| {
                db.execute(
                    "INSERT OR REPLACE INTO core_outbox_returned VALUES(1,?)",
                    [return_id(db)?],
                )?;
                Ok(())
            }),
        )
        .await
    }
}
