//! The Machine rows in SQLite.

use super::super::observed_sql as sql;
use super::super::sqlite::{SqliteStorage, now_ms};
use super::super::*;

#[derive(sqlx::FromRow)]
struct SqliteMachineRow {
    id: String,
    display_name: String,
    connection_mode: String,
    platform: String,
    architecture: String,
    status: String,
    inventory: serde_json::Value,
    last_seen_at_ms: Option<i64>,
    revoked_at_ms: Option<i64>,
    public_key: Option<String>,
}

impl SqliteStorage {
    pub(in crate::store) async fn machine_public_key(
        &self,
        machine_id: &str,
    ) -> Result<Option<String>> {
        let value: Option<Option<String>> = sql::query_scalar(
            "SELECT public_key FROM machines WHERE id = ?1 AND revoked_at_ms IS NULL",
        )
        .bind(machine_id)
        .fetch_optional(&self.pool)
        .await
        .context("loading Machine public key")?;
        Ok(value.flatten())
    }

    pub(in crate::store) async fn machine_encryption_public_key(
        &self,
        machine_id: &str,
    ) -> Result<Option<String>> {
        let value: Option<Option<String>> = sql::query_scalar(
            "SELECT encryption_public_key FROM machines WHERE id = ?1 AND revoked_at_ms IS NULL",
        )
        .bind(machine_id)
        .fetch_optional(&self.pool)
        .await
        .context("loading SQLite Machine encryption public key")?;
        Ok(value.flatten())
    }

    pub(in crate::store) async fn list_machines(&self) -> Result<Vec<MachineRecord>> {
        let rows: Vec<SqliteMachineRow> = sql::query_as(
            "SELECT id, display_name, connection_mode, platform, architecture, status, \
             inventory, last_seen_at_ms, revoked_at_ms, public_key FROM machines \
             ORDER BY id = 'local' DESC, display_name",
        )
        .fetch_all(&self.pool)
        .await
        .context("listing Machines")?;
        Ok(rows
            .into_iter()
            .map(|row| MachineRecord {
                id: row.id,
                display_name: row.display_name,
                connection_mode: row.connection_mode,
                platform: row.platform,
                architecture: row.architecture,
                status: row.status,
                inventory: row.inventory,
                last_seen_at_ms: row.last_seen_at_ms,
                revoked: row.revoked_at_ms.is_some(),
                fingerprint: row
                    .public_key
                    .as_deref()
                    .and_then(|key| crate::machine_auth::fingerprint(key).ok()),
            })
            .collect())
    }

    pub(in crate::store) async fn machine_connection_is_current(
        &self,
        machine_id: &str,
        connection_epoch: &str,
    ) -> Result<bool> {
        sql::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM machines WHERE id = ?1 \
             AND connection_epoch = ?2 AND revoked_at_ms IS NULL)",
        )
        .bind(machine_id)
        .bind(connection_epoch)
        .fetch_one(&self.pool)
        .await
        .context("checking Machine connection epoch")
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::store) async fn machine_connected(
        &self,
        machine_id: &str,
        signing_public_key: &str,
        connection_epoch: &str,
        platform: &str,
        architecture: &str,
        connection_mode: &str,
        inventory: &serde_json::Value,
    ) -> Result<()> {
        let result = sqlite_observe::query_origin(
            "machines::machine_connected",
            sql::query(
                "UPDATE machines SET connection_epoch = ?2, platform = ?3, architecture = ?4, \
             connection_mode = ?5, status = 'online', inventory = ?6, last_seen_at_ms = ?7, \
             reconnect_deadline_at_ms = NULL, updated_at_ms = ?7 \
             WHERE id = ?1 AND revoked_at_ms IS NULL AND public_key = ?8",
            )
            .bind(machine_id)
            .bind(connection_epoch)
            .bind(platform)
            .bind(architecture)
            .bind(connection_mode)
            .bind(inventory)
            .bind(now_ms())
            .bind(signing_public_key)
            .execute(&self.pool),
        )
        .await
        .context("recording Machine connection")?;
        anyhow::ensure!(
            result.rows_affected() == 1,
            "Machine was revoked during authentication"
        );
        Ok(())
    }

    pub(in crate::store) async fn machine_seen(
        &self,
        machine_id: &str,
        connection_epoch: &str,
        inventory: Option<&serde_json::Value>,
    ) -> Result<bool> {
        let result = sqlite_observe::query_origin("machines::machine_seen", sql::query(
            "UPDATE machines SET status = 'online', last_seen_at_ms = ?4, \
             inventory = COALESCE(?3, inventory), reconnect_deadline_at_ms = NULL, updated_at_ms = ?4 \
             WHERE id = ?1 AND connection_epoch = ?2 AND revoked_at_ms IS NULL",
        )
        .bind(machine_id)
        .bind(connection_epoch)
        .bind(inventory)
        .bind(now_ms())
        .execute(&self.pool))
        .await
        .context("refreshing Machine liveness")?;
        Ok(result.rows_affected() == 1)
    }

    pub(in crate::store) async fn machine_disconnected(
        &self,
        machine_id: &str,
        connection_epoch: &str,
        grace_seconds: i32,
    ) -> Result<()> {
        let timestamp = now_ms();
        let reconnect_deadline_at_ms = timestamp.saturating_add(i64::from(grace_seconds) * 1_000);
        sqlite_observe::query_origin(
            "machines::machine_disconnected",
            sql::query(
                "UPDATE machines SET status = 'reconnecting', connection_epoch = NULL, \
             reconnect_deadline_at_ms = ?3, updated_at_ms = ?4 \
             WHERE id = ?1 AND connection_epoch = ?2 AND revoked_at_ms IS NULL",
            )
            .bind(machine_id)
            .bind(connection_epoch)
            .bind(reconnect_deadline_at_ms)
            .bind(timestamp)
            .execute(&self.pool),
        )
        .await
        .context("recording Machine disconnect")?;
        Ok(())
    }

    pub(in crate::store) async fn expire_machine_reconnects(&self) -> Result<u64> {
        let result = sqlite_observe::query_origin(
            "machines::expire_machine_reconnects",
            sql::query(
                "UPDATE machines SET status = 'offline', reconnect_deadline_at_ms = NULL, \
             updated_at_ms = ?1 WHERE status = 'reconnecting' \
             AND reconnect_deadline_at_ms <= ?1 AND connection_epoch IS NULL \
             AND revoked_at_ms IS NULL",
            )
            .bind(now_ms())
            .execute(&self.pool),
        )
        .await
        .context("expiring Machine reconnect grace")?;
        Ok(result.rows_affected())
    }
}
