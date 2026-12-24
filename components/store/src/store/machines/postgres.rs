//! The Machine rows in PostgreSQL.

use super::super::observed_sql as sql;
use super::super::*;
use super::{check_enrollment_request, new_enrollment_token};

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

    /// Create a short-lived, single-use Machine enrollment secret. Only its
    /// SHA-256 digest is persisted.
    ///
    /// # Errors
    /// Returns when secure randomness cannot be read or the database rejects
    /// the requested machine identity.
    pub(in crate::store) async fn create_machine_enrollment(
        &self,
        machine_id: &str,
        display_name: &str,
        ttl_seconds: i64,
    ) -> Result<String> {
        check_enrollment_request(machine_id, display_name, ttl_seconds)?;
        let active_key_exists: bool = sql::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM machines WHERE id = $1 AND public_key IS NOT NULL AND revoked_at IS NULL)",
        )
        .bind(machine_id)
        .fetch_one(&self.pool)
        .await
        .context("checking existing Machine identity")?;
        anyhow::ensure!(
            !active_key_exists,
            "Machine already has an active identity; revoke it before re-enrollment"
        );
        let token = new_enrollment_token()?;
        let token_hash = hex_sha256(token.as_bytes());
        sql::query(
            "INSERT INTO machine_enrollment_tokens \
             (token_hash, machine_id, display_name, expires_at) \
             VALUES ($1, $2, $3, now() + make_interval(secs => $4::double precision)) \
             ON CONFLICT (machine_id) DO UPDATE SET token_hash = EXCLUDED.token_hash, \
             display_name = EXCLUDED.display_name, expires_at = EXCLUDED.expires_at, \
             used_at = NULL, created_at = now()",
        )
        .bind(token_hash)
        .bind(machine_id)
        .bind(display_name.trim())
        .bind(ttl_seconds)
        .execute(&self.pool)
        .await
        .context("creating Machine enrollment")?;
        Ok(token)
    }

    /// Atomically consume an enrollment token and bind a public key to the
    /// requested stable machine id.
    ///
    /// # Errors
    /// Returns when the token is invalid/expired/used or persistence fails.
    pub(in crate::store) async fn consume_machine_enrollment(
        &self,
        token: &str,
        public_key: &str,
        encryption_public_key: &str,
    ) -> Result<EnrolledMachine> {
        validate_encryption_public_key(encryption_public_key)?;
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("starting enrollment transaction")?;
        let token_hash = hex_sha256(token.as_bytes());
        let row: Option<(String, String)> = sql::query_as(
            "UPDATE machine_enrollment_tokens SET used_at = now() \
             WHERE token_hash = $1 AND used_at IS NULL AND expires_at > now() \
             RETURNING machine_id, display_name",
        )
        .bind(token_hash)
        .fetch_optional(&mut *transaction)
        .await
        .context("consuming Machine enrollment")?;
        let (id, display_name) =
            row.context("invalid, expired, or already used enrollment token")?;
        let result = sql::query(
            "INSERT INTO machines \
             (id, display_name, connection_mode, platform, architecture, status, public_key, \
              encryption_public_key, enrolled_at) \
             VALUES ($1, $2, 'outbound_wss', 'unknown', 'unknown', 'offline', $3, $4, now()) \
             ON CONFLICT (id) DO UPDATE SET display_name = EXCLUDED.display_name, \
             connection_mode = 'outbound_wss', public_key = EXCLUDED.public_key, \
             encryption_public_key = EXCLUDED.encryption_public_key, \
             enrolled_at = now(), revoked_at = NULL, status = 'offline', \
             connection_epoch = NULL, reconnect_deadline_at = NULL, updated_at = now() \
             WHERE machines.public_key IS NULL OR \
             (machines.revoked_at IS NOT NULL AND machines.public_key IS DISTINCT FROM EXCLUDED.public_key)",
        )
        .bind(&id)
        .bind(&display_name)
        .bind(public_key)
        .bind(encryption_public_key)
        .execute(&mut *transaction)
        .await
        .context("binding enrolled Machine public key")?;
        anyhow::ensure!(
            result.rows_affected() == 1,
            "Machine already has this identity or an active identity"
        );
        sql::commit(transaction)
            .await
            .context("committing Machine enrollment")?;
        let fingerprint = crate::machine_auth::fingerprint(public_key)?;
        Ok(EnrolledMachine {
            id,
            display_name,
            fingerprint,
        })
    }

    pub(in crate::store) async fn cancel_machine_enrollment(&self, token: &str) -> Result<()> {
        anyhow::ensure!(!token.trim().is_empty(), "enrollment token is required");
        sql::query(
            "DELETE FROM machine_enrollment_tokens \
             WHERE token_hash = $1 AND used_at IS NULL",
        )
        .bind(hex_sha256(token.trim().as_bytes()))
        .execute(&self.pool)
        .await
        .context("cancelling Machine enrollment")?;
        Ok(())
    }

    pub(in crate::store) async fn bind_machine_encryption_public_key(
        &self,
        machine_id: &str,
        signing_public_key: &str,
        encryption_public_key: &str,
    ) -> Result<()> {
        validate_encryption_public_key(encryption_public_key)?;
        let result = sql::query(
            "UPDATE machines SET encryption_public_key = $2, updated_at = now() \
             WHERE id = $1 AND revoked_at IS NULL AND public_key = $3 \
             AND (encryption_public_key IS NULL OR encryption_public_key = $2)",
        )
        .bind(machine_id)
        .bind(encryption_public_key)
        .bind(signing_public_key)
        .execute(&self.pool)
        .await
        .context("binding Machine encryption public key")?;
        anyhow::ensure!(
            result.rows_affected() == 1,
            "Machine encryption public key changed; revoke and re-enroll the Machine"
        );
        Ok(())
    }

    /// Revoke a remote Machine identity and fence its current connection.
    /// The active controller observes the cleared epoch on its next bounded
    /// revocation check and closes the socket.
    ///
    /// # Errors
    /// Returns when the id is reserved, unknown, or persistence fails.
    pub(in crate::store) async fn revoke_machine(&self, machine_id: &str) -> Result<()> {
        anyhow::ensure!(machine_id != "local", "the local Machine cannot be revoked");
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("starting Machine revocation")?;
        let result = sql::query(
            "UPDATE machines SET revoked_at = now(), status = 'offline', \
             connection_epoch = NULL, reconnect_deadline_at = NULL, updated_at = now() \
             WHERE id = $1 AND public_key IS NOT NULL AND revoked_at IS NULL",
        )
        .bind(machine_id)
        .execute(&mut *transaction)
        .await
        .context("revoking Machine identity")?;
        anyhow::ensure!(
            result.rows_affected() == 1,
            "unknown or already revoked Machine"
        );
        sql::query("DELETE FROM machine_enrollment_tokens WHERE machine_id = $1")
            .bind(machine_id)
            .execute(&mut *transaction)
            .await
            .context("discarding Machine enrollment tokens")?;
        sql::commit(transaction)
            .await
            .context("committing Machine revocation")?;
        Ok(())
    }
}
