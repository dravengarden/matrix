//! Account usage placement has its own durable owner, separate from auth settings.

use super::super::{PostgresStorage, SqliteStorage, StorageBackend, Store};
use crate::store::observed_sql as sql;
use anyhow::Result;
use std::collections::BTreeMap;

impl Store {
    pub async fn usage_execution_machines(&self) -> Result<BTreeMap<String, String>> {
        match &self.backend {
            StorageBackend::Postgres(db) => db.usage_execution_machines().await,
            StorageBackend::Sqlite(db) => db.usage_execution_machines().await,
        }
    }

    pub async fn set_usage_execution_machine(
        &self,
        account: &str,
        machine: Option<&str>,
    ) -> Result<()> {
        match &self.backend {
            StorageBackend::Postgres(db) => db.set_usage_execution_machine(account, machine).await,
            StorageBackend::Sqlite(db) => match db.usage_writer()? {
                Some(ledger) => super::home::access::set_execution(ledger, account, machine).await,
                None => db.set_usage_execution_machine(account, machine).await,
            },
        }
    }
}

macro_rules! implementation {
    ($storage:ty, $this:ident, $pool:expr) => {
        impl $storage {
            async fn usage_execution_machines(&$this) -> Result<BTreeMap<String, String>> {
                let rows: Vec<(String, String)> = sql::query_as("SELECT account, machine_id FROM usage_execution_machines")
                    .fetch_all($pool).await?;
                Ok(rows.into_iter().collect())
            }

            async fn set_usage_execution_machine(&self, account: &str, machine: Option<&str>) -> Result<()> {
                if let Some(machine) = machine {
                    sql::query("INSERT INTO usage_execution_machines (account, machine_id) VALUES ($1, $2) ON CONFLICT (account) DO UPDATE SET machine_id = EXCLUDED.machine_id")
                        .bind(account).bind(machine).execute(&self.pool).await?;
                } else {
                    sql::query("DELETE FROM usage_execution_machines WHERE account = $1")
                        .bind(account).execute(&self.pool).await?;
                }
                Ok(())
            }
        }
    };
}

implementation!(PostgresStorage, self, &self.pool);
implementation!(SqliteStorage, self, &self.usage_pool()?);
