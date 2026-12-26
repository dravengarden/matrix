//! Dark reservation path for ordinary Pi. Caller resolves the offering before
//! preparation. A lost answer never permits another attempt at the same operation.
use anyhow::{Context as _, Result, ensure};
use rusqlite::{Connection, params};

use super::{Protocol, Store};
use crate::{
    actor_ledger::CoreTables,
    store::{ledger_place::Condition, provider_accounts::Registry},
};

pub(in crate::store) struct Holds;

impl CoreTables for Holds {
    const NAME: &'static str = "dispatch";
    const STEPS: &'static [&'static str] = &["CREATE TABLE core_dispatch_holds(
        owner_user_id TEXT NOT NULL, operation_id TEXT NOT NULL,
        recipient_digest TEXT NOT NULL CHECK(length(recipient_digest)=64),
        dispatch_digest TEXT NOT NULL CHECK(length(dispatch_digest)=64),
        PRIMARY KEY(owner_user_id,operation_id)
    ) STRICT;
    CREATE TABLE core_dispatch_moved(singleton INTEGER PRIMARY KEY CHECK(singleton=1),
        generation TEXT NOT NULL DEFAULT '', at_ms INTEGER NOT NULL) STRICT;
    CREATE TABLE core_dispatch_prepared(singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            generation TEXT NOT NULL) STRICT;
        CREATE TABLE core_dispatch_returned(singleton INTEGER PRIMARY KEY CHECK(singleton=1),
        generation TEXT NOT NULL) STRICT;
    CREATE TRIGGER core_dispatch_note_return AFTER DELETE ON core_dispatch_moved
    BEGIN INSERT OR REPLACE INTO core_dispatch_returned VALUES(1,OLD.generation); END;"];
}

pub struct Dispatch {
    pub provider: String,
    pub protocol: Protocol,
    pub backend: String,
    pub owner: String,
    pub registry_revision: i64,
    pub account: String,
    pub operation: String,
    pub recipient: String,
    pub proof: String,
}

impl Dispatch {
    fn check(&self) -> Result<()> {
        ensure!(
            self.provider == "matrix-pi"
                && matches!(
                    (self.protocol, self.backend.as_str()),
                    (Protocol::OpenaiChat, "pi.openai_chat")
                        | (Protocol::OpenaiResponses, "pi.openai_responses")
                ),
            "unsupported dispatch provider or protocol"
        );
        ensure!(
            !self.owner.is_empty() && !self.operation.is_empty() && self.operation.len() <= 256,
            "invalid dispatch identity"
        );
        Ok(())
    }
}

// The registry must be authoritative in this very ledger. The registry mover
// supplies this relation. No shadow, cached or caller-supplied registry is usable.
pub(in crate::store) async fn registry_here(store: &Store) -> Result<Condition> {
    let mark = store.mark("account_registry").await?;
    let expected = mark
        .as_deref()
        .and_then(|v| v.strip_prefix("moved:"))
        .filter(|v| !v.is_empty() && !v.contains(':'))
        .context("move the account registry first")?
        .to_owned();
    Ok(Box::new(move |db| {
        let generation: String = db.query_row(
            "SELECT generation FROM core_account_registry_moved WHERE singleton=1",
            [],
            |row| row.get(0),
        )?;
        ensure!(
            generation == expected,
            "another account registry generation"
        );
        db.prepare("SELECT revision,value FROM core_account_registry_rows WHERE owner_user_id=?")?;
        Ok(())
    }))
}

fn check_account(db: &Connection, request: &Dispatch) -> Result<()> {
    let (revision, value): (i64, String) = db.query_row(
        "SELECT revision,value FROM core_account_registry_rows WHERE owner_user_id=?",
        [&request.owner],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let registry: Registry = serde_json::from_str(&value)?;
    ensure!(
        revision == request.registry_revision
            && registry.revision == revision
            && registry
                .accounts
                .iter()
                .any(|a| a.id.as_str() == request.account
                    && a.provider_id == "matrix-pi"
                    && a.available()
                    && a.portable_credentials),
        "stale or unavailable Pi account"
    );
    Ok(())
}

impl Store {
    /// Called before preparation. Only a fresh reservation may proceed.
    ///
    /// # Errors
    /// Reject unknown routes, stale ownership, unavailable accounts, and all retries.
    pub async fn reserve_home_pi_dispatch(&self, request: Dispatch) -> Result<()> {
        request.check()?;
        let stay = self.stay::<Holds>().await?;
        let home = stay
            .home()
            .context("dispatch reservations have not moved")?;
        let registry = registry_here(self).await?;
        home.write::<Holds, _>(move |tx| {
            registry(tx)?;
            check_account(tx, &request)?;
            let inserted = tx.execute(
                "INSERT INTO core_dispatch_holds VALUES(?,?,?,?)
                 ON CONFLICT(owner_user_id,operation_id) DO NOTHING",
                params![
                    request.owner,
                    request.operation,
                    request.recipient,
                    request.proof
                ],
            )?;
            ensure!(inserted == 1, "Pi dispatch requires reconciliation");
            Ok(())
        })
        .await?;
        #[cfg(test)]
        crate::store::preferences::faults::hit("after dispatch reservation")?;
        Ok(())
    }
}
