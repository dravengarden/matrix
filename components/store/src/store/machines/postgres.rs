//! The Machine rows in PostgreSQL.

use super::super::observed_sql as sql;
use super::super::*;

#[derive(sqlx::FromRow)]
struct MachineRow {
    id: String,
    display_name: String,
    connection_mode: String,
    platform: String,
    architecture: String,
    status: String,
    inventory: serde_json::Value,
    last_seen_at: Option<chrono::DateTime<chrono::Utc>>,
    revoked_at: Option<chrono::DateTime<chrono::Utc>>,
    public_key: Option<String>,
}

impl PostgresStorage {
    /// Load the active public key for a Machine.
    ///
    /// # Errors
    /// Returns when the database query fails.
    pub(in crate::store) async fn machine_public_key(
        &self,
        machine_id: &str,
    ) -> Result<Option<String>> {
        let value: Option<Option<String>> = sql::query_scalar(
            "SELECT public_key FROM machines WHERE id = $1 AND revoked_at IS NULL",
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
            "SELECT encryption_public_key FROM machines WHERE id = $1 AND revoked_at IS NULL",
        )
        .bind(machine_id)
        .fetch_optional(&self.pool)
        .await
        .context("loading Machine encryption public key")?;
        Ok(value.flatten())
    }

    /// List enrolled Machines, including revoked records for administrative UI.
    ///
    /// # Errors
    /// Returns when the database query fails.
    pub(in crate::store) async fn list_machines(&self) -> Result<Vec<MachineRecord>> {
        let rows: Vec<MachineRow> = sql::query_as(
            "SELECT id, display_name, connection_mode, platform, architecture, status, \
             inventory, last_seen_at, revoked_at, public_key FROM machines ORDER BY id = 'local' DESC, display_name",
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
                last_seen_at_ms: row.last_seen_at.map(|value| value.timestamp_millis()),
                revoked: row.revoked_at.is_some(),
                fingerprint: row
                    .public_key
                    .as_deref()
                    .and_then(|key| crate::machine_auth::fingerprint(key).ok()),
            })
            .collect())
    }

    /// Test whether a connection epoch still owns an active Machine identity.
    ///
    /// # Errors
    /// Returns when persistence cannot be queried.
    pub(in crate::store) async fn machine_connection_is_current(
        &self,
        machine_id: &str,
        connection_epoch: &str,
    ) -> Result<bool> {
        sql::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM machines WHERE id = $1 \
             AND connection_epoch = $2 AND revoked_at IS NULL)",
        )
        .bind(machine_id)
        .bind(connection_epoch)
        .fetch_one(&self.pool)
        .await
        .context("checking Machine connection epoch")
    }

    /// Record an authenticated Machine connection and its current inventory.
    ///
    /// # Errors
    /// Returns when the database update fails.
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
        let result = sql::query(
            "UPDATE machines SET connection_epoch = $2, platform = $3, architecture = $4, \
             connection_mode = $5, status = 'online', inventory = $6, last_seen_at = now(), \
             reconnect_deadline_at = NULL, updated_at = now() \
             WHERE id = $1 AND revoked_at IS NULL AND public_key = $7",
        )
        .bind(machine_id)
        .bind(connection_epoch)
        .bind(platform)
        .bind(architecture)
        .bind(connection_mode)
        .bind(inventory)
        .bind(signing_public_key)
        .execute(&self.pool)
        .await
        .context("recording Machine connection")?;
        anyhow::ensure!(
            result.rows_affected() == 1,
            "Machine was revoked during authentication"
        );
        Ok(())
    }

    /// Refresh the liveness timestamp and optional inventory of a Machine.
    ///
    /// # Errors
    /// Returns when the database update fails.
    pub(in crate::store) async fn machine_seen(
        &self,
        machine_id: &str,
        connection_epoch: &str,
        inventory: Option<&serde_json::Value>,
    ) -> Result<bool> {
        let result = sql::query(
            "UPDATE machines SET status = 'online', last_seen_at = now(), \
             inventory = COALESCE($3, inventory), reconnect_deadline_at = NULL, updated_at = now() \
             WHERE id = $1 AND connection_epoch = $2 AND revoked_at IS NULL",
        )
        .bind(machine_id)
        .bind(connection_epoch)
        .bind(inventory)
        .execute(&self.pool)
        .await
        .context("refreshing Machine liveness")?;
        Ok(result.rows_affected() == 1)
    }

    /// Mark a disconnected Machine as reconnecting for a bounded grace period.
    ///
    /// # Errors
    /// Returns when the database update fails.
    pub(in crate::store) async fn machine_disconnected(
        &self,
        machine_id: &str,
        connection_epoch: &str,
        grace_seconds: i32,
    ) -> Result<()> {
        sql::query(
            "UPDATE machines SET status = 'reconnecting', connection_epoch = NULL, \
             reconnect_deadline_at = now() + $3::integer * interval '1 second', updated_at = now() \
             WHERE id = $1 AND connection_epoch = $2 AND revoked_at IS NULL",
        )
        .bind(machine_id)
        .bind(connection_epoch)
        .bind(grace_seconds)
        .execute(&self.pool)
        .await
        .context("recording Machine disconnect")?;
        Ok(())
    }

    /// Expire reconnect grace windows that were not superseded by a new epoch.
    ///
    /// Returns the number of Machines that became offline.
    ///
    /// # Errors
    /// Returns when the database update fails.
    pub(in crate::store) async fn expire_machine_reconnects(&self) -> Result<u64> {
        let result = sql::query(
            "UPDATE machines SET status = 'offline', reconnect_deadline_at = NULL, updated_at = now() \
             WHERE status = 'reconnecting' AND reconnect_deadline_at <= now() \
             AND connection_epoch IS NULL AND revoked_at IS NULL",
        )
        .execute(&self.pool)
        .await
        .context("expiring Machine reconnect grace")?;
        Ok(result.rows_affected())
    }
}
