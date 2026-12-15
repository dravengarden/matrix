//! Controller-private receipts. These keys are deliberately outside the Hub
//! setting allowlist. A pending operation never becomes a fresh write on TTL.
use super::{StorageBackend, Store, observed_sql as sql};
use anyhow::Result;
use serde_json::Value;

fn key(scope: &str) -> String {
    format!(
        "session-create:{}",
        crate::digest::hex_sha256(scope.as_bytes())
    )
}

impl Store {
    pub async fn claim_creation(&self, scope: &str) -> Result<bool> {
        let key = key(scope);
        let pending = serde_json::json!({"pending":true});
        let inserted = match &self.backend {
            StorageBackend::Postgres(db) => {
                let statement = "INSERT INTO settings(key,value,updated_at) VALUES ($1,$2,now()) ON CONFLICT(key) DO NOTHING";
                sql::query(statement)
                    .bind(key)
                    .bind(pending)
                    .execute(&db.pool)
                    .await?
                    .rows_affected()
            }
            StorageBackend::Sqlite(db) => {
                let statement = "INSERT INTO settings(key,value,updated_at_ms) VALUES ($1,$2,$3) ON CONFLICT(key) DO NOTHING";
                sql::query(statement)
                    .bind(key)
                    .bind(pending.to_string())
                    .bind(chrono::Utc::now().timestamp_millis())
                    .execute(&db.pool)
                    .await?
                    .rows_affected()
            }
        };
        Ok(inserted == 1)
    }
    pub async fn creation_receipt(&self, scope: &str) -> Result<Option<Value>> {
        let key = key(scope);
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => {
                sql::query_scalar("SELECT value FROM settings WHERE key=$1")
                    .bind(key)
                    .fetch_optional(&db.pool)
                    .await?
            }
            StorageBackend::Sqlite(db) => {
                sql::query_scalar::<_, String>("SELECT value FROM settings WHERE key=$1")
                    .bind(key)
                    .fetch_optional(&db.pool)
                    .await?
                    .map(|s| serde_json::from_str(&s))
                    .transpose()?
            }
        })
    }
    pub async fn finish_creation(&self, scope: &str, receipt: &Value) -> Result<()> {
        let key = key(scope);
        let pending = serde_json::json!({"pending":true});
        let updated = match &self.backend {
            StorageBackend::Postgres(db) => {
                let statement = "UPDATE settings SET value=$2,revision=revision+1,updated_at=now() WHERE key=$1 AND value=$3";
                sql::query(statement)
                    .bind(key)
                    .bind(receipt)
                    .bind(pending)
                    .execute(&db.pool)
                    .await?
                    .rows_affected()
            }
            StorageBackend::Sqlite(db) => {
                let statement = "UPDATE settings SET value=$2,revision=revision+1,updated_at_ms=$4 WHERE key=$1 AND value=$3";
                sql::query(statement)
                    .bind(key)
                    .bind(receipt.to_string())
                    .bind(pending.to_string())
                    .bind(chrono::Utc::now().timestamp_millis())
                    .execute(&db.pool)
                    .await?
                    .rows_affected()
            }
        };
        anyhow::ensure!(updated == 1, "creation receipt already sealed");
        Ok(())
    }
}
