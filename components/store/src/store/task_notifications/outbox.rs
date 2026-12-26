//! The startup-only handoff of accepted occurrences and route advice.
//! While Home owns the outbox, Main transactions owe it the occurrences
//! of their committed causes. No caller requests a move in this release.
use crate::{
    actor_ledger::{CoreTables, CoreTx, Ledger},
    ledger_format,
    store::{
        DomainPlace, Store,
        ledger_place::{Back, Domain, Place, Table, says},
        observed_sql as sql,
    },
};
use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension as _};
use std::path::Path;

pub(super) mod access;
mod calls;
pub use calls::{AwaitingChoice, CallOutbox};
#[cfg(any(test, feature = "test-support"))]
mod fixtures;
pub(in crate::store) mod handover;
mod rows;
mod settle;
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
            at_ms INTEGER NOT NULL, generation TEXT NOT NULL DEFAULT '', return_id TEXT, restored INTEGER
        ) STRICT;
        CREATE TABLE core_outbox_returned(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1), generation TEXT NOT NULL
        ) STRICT;
    "];
}

const RETURN_TABLE: &str = "CREATE TABLE IF NOT EXISTS outbox_returned(
    singleton INTEGER PRIMARY KEY CHECK(singleton=1), generation TEXT NOT NULL) STRICT";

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

// A claim is owned by the delivery actor. It can delay a transfer, never
// startup or unrelated occurrences. No outbox operation releases a claim.
fn delivery_present(db: &Connection) -> Result<()> {
    ensure!(
        says(db, "core_notifications_moved")? == Some(true),
        "move notification deliveries first"
    );
    Ok(())
}

fn delivery_ready(db: &Connection) -> Result<()> {
    delivery_present(db)?;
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
    Ok(())
}

// Take commits the audience before the outbox acknowledges it. Finish
// only that acknowledgement, never run Take or a push on recovery.
fn acknowledge_taken(tx: &CoreTx<'_, Outbox>) -> Result<()> {
    delivery_present(tx)?;
    tx.execute(
        "UPDATE core_outbox_intents AS i SET expanded_at_ms=coalesce(
        (SELECT n.taken_at_ms FROM core_notifications_intents n
         WHERE n.dedupe_key=i.dedupe_key AND n.owner=i.owner_user_id AND n.session=i.session_id
        ), ?1)
        WHERE i.state='pending' AND i.expanded_at_ms IS NULL AND EXISTS(
        SELECT 1 FROM core_notifications_intents n WHERE n.dedupe_key=i.dedupe_key)",
        [settle::UNCERTAIN],
    )?;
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
        self.locate_domain::<Outbox>(Some(home.to_owned())).await?;
        self.connect_domain::<Outbox>(ledger).await?;
        // The shared generation check covers the active move. Even after a
        // return has cleared it, a backup must match the committed return.
        let returned = main_return(&self.sqlite().pool).await?;
        let look = ledger.clone();
        tokio::task::spawn_blocking(move || {
            look.read(|db| {
                match says(db, "core_outbox_moved")? {
                    None => ensure!(returned.is_none(), "missing outbox ledger"),
                    Some(true) => delivery_present(db)?,
                    Some(false) => {
                        ensure_empty(db)?;
                        ensure!(
                            last_return(db)? == returned,
                            "outbox return generation mismatch"
                        );
                        if returned.is_some() {
                            delivery_present(db)?;
                        }
                    }
                }
                Ok(())
            })
        })
        .await??;
        if let Some(home) = self.stay::<Outbox>().await?.home() {
            handover::prepare(&self.sqlite().pool).await?;
            handover::complete(&self.sqlite().pool, home).await?;
            home.write::<Outbox, _>(acknowledge_taken).await?;
        }
        Ok(())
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
        handover::prepare(&self.sqlite().pool).await?;
        sql::query(RETURN_TABLE)
            .execute(&self.sqlite().pool)
            .await?;
        let look = ledger.clone();
        tokio::task::spawn_blocking(move || look.read(delivery_ready)).await??;
        self.move_domain::<Outbox>(home, ledger, floor, writes)
            .await?;
        self.stay::<Outbox>()
            .await?
            .home()
            .context("outbox not connected")?
            .write::<Outbox, _>(acknowledge_taken)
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
        sql::query(RETURN_TABLE)
            .execute(&self.sqlite().pool)
            .await?;
        let back = self.go_back::<Outbox>().await?;
        self.require_work_in_main(ledger).await?;
        // A backup made after an abandoned main commit must not match a retry.
        ledger
            .core::<Outbox, _>(crate::actor_ledger::WriteClass::Control, |tx| {
                delivery_ready(tx)?;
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
