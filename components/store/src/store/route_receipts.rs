//! Immutable advisory routing observations; never used for live admission.
use super::{StorageBackend, Store, observed_sql as sql, task_notifications::outbox::Outbox};
use anyhow::Result;
use serde_json::Value;

impl Store {
    pub async fn write_route_receipt(
        &self,
        id: &str,
        parent: &str,
        kind: &str,
        receipt: &Value,
    ) -> Result<()> {
        let json = serde_json::to_string(receipt)?;
        let now = chrono::Utc::now().timestamp_millis();
        let place = self.stay::<Outbox>().await?;
        if let Some(home) = place.home() {
            let (id, parent, kind) = (id.to_owned(), parent.to_owned(), kind.to_owned());
            return home
                .write::<Outbox, _>(move |tx| {
                    tx.execute(
                        "INSERT INTO core_outbox_routes VALUES(?,?,?,?,?)
                    ON CONFLICT(execution_id) DO NOTHING",
                        rusqlite::params![id, parent, kind, json, now],
                    )?;
                    Ok(())
                })
                .await;
        }
        let statement = "INSERT INTO route_receipts (execution_id,parent_session_id,execution_kind,receipt_json,created_at_ms) VALUES ($1,$2,$3,$4,$5) ON CONFLICT (execution_id) DO NOTHING";
        match &self.backend {
            StorageBackend::Postgres(db) => {
                sql::query(statement)
                    .bind(id)
                    .bind(parent)
                    .bind(kind)
                    .bind(&json)
                    .bind(now)
                    .execute(&db.pool)
                    .await?;
            }
            StorageBackend::Sqlite(db) => {
                sql::query(statement)
                    .bind(id)
                    .bind(parent)
                    .bind(kind)
                    .bind(&json)
                    .bind(now)
                    .execute(&db.pool)
                    .await?;
            }
        }
        Ok(())
    }

    pub async fn route_receipt(&self, id: &str, parent: &str) -> Result<Option<Value>> {
        let place = self.stay::<Outbox>().await?;
        if let Some(home) = place.home() {
            use rusqlite::OptionalExtension as _;
            let key = [id.to_owned(), parent.to_owned()];
            return home
                .read::<Outbox, _>(move |db| {
                    let text: Option<String> = db
                        .query_row(
                            "SELECT receipt_json FROM core_outbox_routes
                    WHERE execution_id=? AND parent_session_id=?",
                            key,
                            |row| row.get(0),
                        )
                        .optional()?;
                    text.map(|v| serde_json::from_str(&v).map_err(Into::into))
                        .transpose()
                })
                .await;
        }
        let statement = "SELECT receipt_json FROM route_receipts WHERE execution_id = $1 AND parent_session_id = $2";
        let value: Option<String> = match &self.backend {
            StorageBackend::Postgres(db) => {
                sql::query_scalar(statement)
                    .bind(id)
                    .bind(parent)
                    .fetch_optional(&db.pool)
                    .await?
            }
            StorageBackend::Sqlite(db) => {
                sql::query_scalar(statement)
                    .bind(id)
                    .bind(parent)
                    .fetch_optional(&db.pool)
                    .await?
            }
        };
        value
            .map(|v| serde_json::from_str(&v).map_err(Into::into))
            .transpose()
    }
}
