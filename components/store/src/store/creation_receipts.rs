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
    pub async fn claim_creation(&self, scope: &str, record: &Value) -> Result<bool> {
        let key = key(scope);

        let inserted = match &self.backend {
            StorageBackend::Postgres(db) => {
                let statement = "INSERT INTO settings(key,value,updated_at) VALUES ($1,$2,now()) ON CONFLICT(key) DO NOTHING";
                sql::query(statement)
                    .bind(key)
                    .bind(record)
                    .execute(&db.pool)
                    .await?
                    .rows_affected()
            }
            StorageBackend::Sqlite(db) => {
                let statement = "INSERT INTO settings(key,value,updated_at_ms) VALUES ($1,$2,$3) ON CONFLICT(key) DO NOTHING";
                sql::query(statement)
                    .bind(key)
                    .bind(record.to_string())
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
    pub async fn finish_creation(
        &self,
        scope: &str,
        record: &Value,
        receipt: &Value,
    ) -> Result<()> {
        self.seal_creation(&key(scope), record, receipt).await
    }
    async fn seal_creation(&self, key: &str, record: &Value, receipt: &Value) -> Result<()> {
        let updated = match &self.backend {
            StorageBackend::Postgres(db) => {
                let statement = "UPDATE settings SET value=$2,revision=revision+1,updated_at=now() WHERE key=$1 AND value=$3";
                sql::query(statement)
                    .bind(key)
                    .bind(receipt)
                    .bind(record)
                    .execute(&db.pool)
                    .await?
                    .rows_affected()
            }
            StorageBackend::Sqlite(db) => {
                let statement = "UPDATE settings SET value=$2,revision=revision+1,updated_at_ms=$4 WHERE key=$1 AND value=$3";
                sql::query(statement)
                    .bind(key)
                    .bind(receipt.to_string())
                    .bind(record.to_string())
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

impl Store {
    /// Called only with the operation exclusively held, or at quiescent startup.
    /// Registration commits sessions and consumes the matching intent atomically.
    pub async fn resolve_creation(&self, claim: &Value, response: Option<Value>) -> Result<Value> {
        const SQL: &str = "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=$1 AND COALESCE(owner_user_id,CASE WHEN required_policy_schema=1 THEN 'local' END)=$2)";
        macro_rules! registered {
            ($db:expr,$id:expr,$owner:expr) => {
                sql::query_scalar::<_, bool>(SQL)
                    .bind($id)
                    .bind($owner)
                    .fetch_one(&$db.pool)
                    .await?
            };
        }
        let id = claim["session_id"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("legacy uncorrelated creation"))?;
        let owner = claim["owner"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("missing creation owner"))?;
        let committed = match &self.backend {
            StorageBackend::Postgres(db) => registered!(db, id, owner),
            StorageBackend::Sqlite(db) => registered!(db, id, owner),
        };
        if committed {
            if let Some(record) = response.filter(|r| {
                r["status"]
                    .as_u64()
                    .is_some_and(|n| (200..300).contains(&n))
            }) {
                return Ok(record);
            }
            return Ok(
                serde_json::json!({"status":201,"content_type":"application/json","body":serde_json::json!({"session_id":id,"recovered":true}).to_string()}),
            );
        }
        match self.registration_intent(id, owner).await {
            Ok(reservation) => self.cancel_session_policy(&reservation).await?,
            Err(error)
                if matches!(
                    error.downcast_ref::<sqlx::Error>(),
                    Some(sqlx::Error::RowNotFound)
                ) => {}
            Err(error) => return Err(error),
        }
        Ok(response.unwrap_or_else(Self::creation_not_started))
    }
    pub fn creation_not_started() -> Value {
        serde_json::json!({"status":409,"body":"Session was not registered. Submit again."})
    }
    pub(super) async fn recover_creations(&self) -> Result<()> {
        loop {
            let rows:Vec<(String,Value)>=match &self.backend {
                StorageBackend::Postgres(db)=>sql::query_as("SELECT key,value FROM settings WHERE key LIKE 'session-create:%' AND value->>'pending'='true' AND value->>'session_id' IS NOT NULL LIMIT 100").fetch_all(&db.pool).await?,
                StorageBackend::Sqlite(db)=>sql::query_as::<_,(String,String)>("SELECT key,value FROM settings WHERE key LIKE 'session-create:%' AND json_extract(value,'$.pending')=1 AND json_extract(value,'$.session_id') IS NOT NULL LIMIT 100").fetch_all(&db.pool).await?.into_iter().map(|(k,v)|Ok((k,serde_json::from_str(&v)?))).collect::<Result<_>>()?,
            };
            if rows.is_empty() {
                return Ok(());
            }
            for (key, claim) in rows {
                let result = self.resolve_creation(&claim, None).await?;
                self.seal_creation(&key, &claim, &result).await?;
            }
        }
    }
}
