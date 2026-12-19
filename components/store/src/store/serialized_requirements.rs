//! Sticky account admission requirements survive Machine and Controller rollback.
//! Only this explicit removal API clears a requirement; hello only adds rows.

use super::{PostgresStorage, SqliteStorage, StorageBackend, Store};
use crate::store::observed_sql as sql;
use anyhow::Result;
use matrix_wire::machine_protocol::account_admission::SerializedAccount;

impl Store {
    /// Add every positively advertised account and return the full durable
    /// requirement set for this Machine, as one transaction.
    pub async fn latch_serialized_accounts(
        &self,
        machine: &str,
        accounts: &[SerializedAccount],
    ) -> Result<Vec<SerializedAccount>> {
        match &self.backend {
            StorageBackend::Postgres(db) => db.latch_serialized_accounts(machine, accounts).await,
            StorageBackend::Sqlite(db) => db.latch_serialized_accounts(machine, accounts).await,
        }
    }

    pub async fn remove_serialized_account_requirement(
        &self,
        machine: &str,
        account: &SerializedAccount,
    ) -> Result<()> {
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.remove_serialized_account_requirement(machine, account)
                    .await
            }
            StorageBackend::Sqlite(db) => {
                db.remove_serialized_account_requirement(machine, account)
                    .await
            }
        }
    }
}

macro_rules! requirements {
    ($backend:ty) => {
        impl $backend {
            async fn latch_serialized_accounts(
                &self,
                machine: &str,
                accounts: &[SerializedAccount],
            ) -> Result<Vec<SerializedAccount>> {
                let mut tx = sql::begin(&self.pool).await?;
                for account in accounts {
                    sql::query("INSERT INTO serialized_account_requirements (machine_id, provider, account_id) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING")
                        .bind(machine)
                        .bind(&account.provider)
                        .bind(account.account_id.as_str())
                        .execute(&mut *tx)
                        .await?;
                }
                let rows: Vec<(String, String)> = sql::query_as("SELECT provider, account_id FROM serialized_account_requirements WHERE machine_id = $1 ORDER BY provider, account_id")
                    .bind(machine)
                    .fetch_all(&mut *tx)
                    .await?;
                let result = rows.into_iter().map(|(provider, account)| {
                    Ok(SerializedAccount {
                        provider,
                        account_id: account.try_into().map_err(anyhow::Error::msg)?,
                    })
                }).collect::<Result<Vec<_>>>()?;
                sql::commit(tx).await?;
                Ok(result)
            }

            async fn remove_serialized_account_requirement(
                &self,
                machine: &str,
                account: &SerializedAccount,
            ) -> Result<()> {
                sql::query("DELETE FROM serialized_account_requirements WHERE machine_id = $1 AND provider = $2 AND account_id = $3")
                    .bind(machine)
                    .bind(&account.provider)
                    .bind(account.account_id.as_str())
                    .execute(&self.pool)
                    .await?;
                Ok(())
            }
        }
    };
}

requirements!(PostgresStorage);
requirements!(SqliteStorage);

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_wire::machine_protocol::{
        SERIALIZED_ACCOUNT_ADMISSION_PROTOCOL_VERSION as VERSION, account_admission::Capabilities,
    };

    async fn exercise(url: &str) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::connect(url, dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let account = SerializedAccount::new(
            "antigravity",
            &"11111111-1111-4111-8111-111111111111".parse().unwrap(),
        );
        let accounts = vec![account.clone()];
        assert_eq!(
            store
                .latch_serialized_accounts("fixture", &accounts)
                .await
                .unwrap(),
            accounts
        );
        // Idempotent repeat, missing report, downgraded report and other Machines.
        assert_eq!(
            store
                .latch_serialized_accounts("fixture", &accounts)
                .await
                .unwrap(),
            accounts
        );
        assert!(
            store
                .latch_serialized_accounts("other", &[])
                .await
                .unwrap()
                .is_empty()
        );
        let latched = store
            .latch_serialized_accounts("fixture", &[])
            .await
            .unwrap();
        assert_eq!(latched, accounts);
        assert!(
            Capabilities::new(latched.clone(), vec![])
                .check(VERSION, &account.provider, &account.account_id)
                .is_err()
        );
        assert!(
            Capabilities::new(latched.clone(), accounts.clone())
                .check(VERSION - 1, &account.provider, &account.account_id)
                .is_err()
        );
        assert!(
            Capabilities::new(latched, accounts)
                .check(VERSION, &account.provider, &account.account_id)
                .is_ok()
        );
        store
            .remove_serialized_account_requirement("fixture", &account)
            .await
            .unwrap();
        assert!(
            store
                .latch_serialized_accounts("fixture", &[])
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn account_admission_sqlite_latch() {
        exercise("sqlite::memory:").await;
    }

    #[tokio::test]
    #[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
    async fn postgres_account_admission_latch() {
        exercise(&std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap()).await;
    }
}
