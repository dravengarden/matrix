//! Account registry storage. No release moves this domain. Until all readers
//! hold the place, an unlocked Main read could miss a disable or revocation.
//! Cross-store changes need a journal before activation. Take the Main lock
//! first. A ledger writer must never wait for Main.
use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx},
    ledger_format,
    store::{
        StorageBackend, Store,
        ledger_place::{Domain, Place, Return, Settle},
        observed_sql as sql,
    },
};
use anyhow::{Context as _, Result, bail, ensure};
use schema::TABLES;
use serde_json::Value;
use std::collections::BTreeMap;

mod browser;
mod handle;
mod identity;
mod operations;
mod schema;
mod settle;
#[cfg(test)]
mod tests;
mod transfer;

pub(in crate::store) struct Tables;

// Each cell is SQL text, an integer or NULL. Even when the text contains
// JSON, the snapshot never decodes it into a versioned application type.
pub(in crate::store) type Rows = BTreeMap<String, Vec<Vec<Value>>>;

impl Domain for Tables {
    const FORMAT: u32 = ledger_format::ACCOUNT_REGISTRY;
    const REPEATS: bool = true;
    const COPY_IN_DOUBT: bool = true;
    type Rows = Rows;

    const GUARDED: &'static [&'static str] = &schema::NAMES;

    fn place(store: &Store) -> &Place<Self> {
        &store.moved.account_registry
    }

    // Only the fake Store fixtures may exercise the generic move. This also
    // blocks a caller supplying its own writer list, even with test-support.
    #[cfg(not(test))]
    fn condition(
        _: &Store,
    ) -> impl Future<Output = Result<crate::store::ledger_place::Condition>> + Send {
        std::future::ready(Err(anyhow::anyhow!(
            "account registry readers and restore checks are not ready"
        )))
    }

    async fn read_main(store: &Store) -> Result<Rows> {
        transfer::main(store).await
    }

    fn read(db: &Connection) -> Result<Rows> {
        transfer::read(db)
    }

    fn write(tx: &CoreTx<'_, Self>, rows: &Rows, at_ms: i64) -> Result<()> {
        transfer::write(tx, rows, at_ms)
    }
}

impl Return for Tables {
    async fn write_main(store: &Store, rows: Rows) -> Result<()> {
        transfer::return_rows(store, &rows).await
    }

    fn clear(tx: &CoreTx<'_, Self>) -> Result<()> {
        transfer::without_supply(tx)?;
        transfer::clear(tx)
    }
}

// Exposed to the server's test-only settlement dispatch. There is no live command.
#[cfg(any(test, feature = "test-support"))]
impl Store {
    /// Preview the registry choice on a test Home.
    ///
    /// # Errors
    /// Returns an error if the evidence cannot be read.
    pub async fn account_registry_doubt(&self) -> Result<Option<Value>> {
        self.doubt::<Tables>(&()).await
    }

    /// Settle a test registry under exclusive ownership of both stores.
    ///
    /// # Errors
    /// A stale choice or a dependent Supply move prevents settlement.
    pub async fn settle_account_registry(
        &self,
        keep: crate::store::Keep,
        accept: &str,
    ) -> Result<()> {
        if keep == crate::store::Keep::Main {
            ensure!(
                self.mark("supply").await?.is_none(),
                "return Supply before the account registry"
            );
            if let Some(ledger) = Tables::place(self).opened() {
                tokio::task::spawn_blocking(move || ledger.read(transfer::without_supply))
                    .await??;
            } else {
                ensure!(
                    self.rows_in_ledger::<Tables>().await?.is_none(),
                    "open the Home before settlement"
                );
            }
        }
        self.settle::<Tables>(keep, accept, &()).await
    }
}
