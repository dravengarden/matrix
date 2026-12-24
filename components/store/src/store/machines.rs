//! The enrolled Machines and the tokens to enrol one: every statement that is not
//! part of a transaction of another domain
//! (`specs/changes/chg-n24pzc-hub-sunset`, "Moving accounts, auth and Machines").

use std::io::Read as _;

use anyhow::{Context as _, Result};
use base64::Engine as _;
use serde_json::Value;

use super::eval_sources::read_source;
use super::{EnrolledMachine, StorageBackend, Store, observed_sql as sql, valid_machine_id};

#[cfg(test)]
mod contract_tests;
mod postgres;
mod sqlite;

/// Id, public signing key, platform, architecture and connection mode.
pub(super) type StableMachineRow = (String, String, String, String, String);

#[derive(Debug, Clone, serde::Serialize)]
pub struct MachineRecord {
    pub id: String,
    pub display_name: String,
    pub connection_mode: String,
    pub platform: String,
    pub architecture: String,
    pub status: String,
    pub inventory: serde_json::Value,
    pub last_seen_at_ms: Option<i64>,
    pub revoked: bool,
    pub fingerprint: Option<String>,
}

/// What a request for a token has to fulfil, before the Machine is looked at.
fn check_enrollment_request(machine_id: &str, display_name: &str, ttl_seconds: i64) -> Result<()> {
    anyhow::ensure!(
        valid_machine_id(machine_id),
        "machine id must use 1-64 lowercase ASCII letters, digits, or hyphens"
    );
    anyhow::ensure!(machine_id != "local", "the local Machine id is reserved");
    anyhow::ensure!(
        !display_name.trim().is_empty(),
        "display name cannot be empty"
    );
    anyhow::ensure!(
        (60..=3600).contains(&ttl_seconds),
        "enrollment TTL must be 60-3600s"
    );
    Ok(())
}

/// The secret of an enrolment. Only its hash is stored.
fn new_enrollment_token() -> Result<String> {
    let mut random = [0_u8; 32];
    std::fs::File::open("/dev/urandom")
        .context("opening OS randomness")?
        .read_exact(&mut random)
        .context("reading OS randomness")?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random))
}

impl Store {
    pub async fn machine_public_key(&self, machine_id: &str) -> Result<Option<String>> {
        dispatch_storage!(self, machine_public_key(machine_id))
    }

    pub async fn machine_encryption_public_key(&self, machine_id: &str) -> Result<Option<String>> {
        dispatch_storage!(self, machine_encryption_public_key(machine_id))
    }

    pub async fn list_machines(&self) -> Result<Vec<MachineRecord>> {
        dispatch_storage!(self, list_machines())
    }

    pub async fn machine_connection_is_current(
        &self,
        machine_id: &str,
        connection_epoch: &str,
    ) -> Result<bool> {
        dispatch_storage!(
            self,
            machine_connection_is_current(machine_id, connection_epoch)
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn machine_connected(
        &self,
        machine_id: &str,
        signing_public_key: &str,
        connection_epoch: &str,
        platform: &str,
        architecture: &str,
        connection_mode: &str,
        inventory: &serde_json::Value,
    ) -> Result<()> {
        dispatch_storage!(
            self,
            machine_connected(
                machine_id,
                signing_public_key,
                connection_epoch,
                platform,
                architecture,
                connection_mode,
                inventory
            )
        )
    }

    pub async fn machine_seen(
        &self,
        machine_id: &str,
        connection_epoch: &str,
        inventory: Option<&serde_json::Value>,
    ) -> Result<bool> {
        dispatch_storage!(self, machine_seen(machine_id, connection_epoch, inventory))
    }

    pub async fn machine_disconnected(
        &self,
        machine_id: &str,
        connection_epoch: &str,
        grace_seconds: i32,
    ) -> Result<()> {
        dispatch_storage!(
            self,
            machine_disconnected(machine_id, connection_epoch, grace_seconds)
        )
    }

    pub async fn expire_machine_reconnects(&self) -> Result<u64> {
        dispatch_storage!(self, expire_machine_reconnects())
    }

    /// The last reported inventory, or null for an unknown Machine.
    pub async fn machine_inventory(&self, machine_id: &str) -> Result<Value> {
        Ok(read_source!(self, |pool, _postgres| {
            sql::query_scalar::<_, Value>("SELECT inventory FROM machines WHERE id = $1")
                .bind(machine_id)
                .fetch_optional(pool)
                .await
        })?
        .unwrap_or(Value::Null))
    }

    /// Project keys only. The Controller applies the same picker filter
    /// used for `MachineSummary` before counting or materializing workspaces.
    pub async fn card_machine_keys(&self, enrolled: bool) -> Result<Vec<(String, String)>> {
        Ok(match &self.backend {
            StorageBackend::Postgres(db)=>sql::query_as("SELECT id, COALESCE((SELECT jsonb_agg(w->>'id') FROM jsonb_array_elements(inventory->'workspaces') w),'[]'::jsonb)::text FROM machines WHERE revoked_at IS NULL AND (NOT $1 OR public_key IS NOT NULL) LIMIT 301")
                .bind(enrolled).fetch_all(&db.pool).await?,
            StorageBackend::Sqlite(db)=>sql::query_as("SELECT id, (SELECT json_group_array(json_extract(w.value,'$.id')) FROM json_each(inventory,'$.workspaces') w) FROM machines WHERE revoked_at_ms IS NULL AND (NOT $1 OR public_key IS NOT NULL) LIMIT 301")
                .bind(enrolled).fetch_all(&db.pool).await?,
        })
    }

    /// What the host revision of the ceilings is made of.
    pub(super) async fn stable_machine_rows(&self) -> Result<Vec<StableMachineRow>> {
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => {
                sql::query_as(
                    "SELECT id, COALESCE(public_key, ''), platform, architecture, connection_mode \
                 FROM machines WHERE revoked_at IS NULL ORDER BY id ASC",
                )
                .fetch_all(&db.pool)
                .await?
            }
            StorageBackend::Sqlite(db) => {
                sql::query_as(
                    "SELECT id, COALESCE(public_key, ''), platform, architecture, connection_mode \
                 FROM machines WHERE revoked_at_ms IS NULL ORDER BY id ASC",
                )
                .fetch_all(&db.pool)
                .await?
            }
        })
    }

    pub async fn create_machine_enrollment(
        &self,
        machine_id: &str,
        display_name: &str,
        ttl_seconds: i64,
    ) -> Result<String> {
        dispatch_storage!(
            self,
            create_machine_enrollment(machine_id, display_name, ttl_seconds)
        )
    }

    pub async fn consume_machine_enrollment(
        &self,
        token: &str,
        public_key: &str,
        encryption_public_key: &str,
    ) -> Result<EnrolledMachine> {
        dispatch_storage!(
            self,
            consume_machine_enrollment(token, public_key, encryption_public_key)
        )
    }

    pub async fn cancel_machine_enrollment(&self, token: &str) -> Result<()> {
        dispatch_storage!(self, cancel_machine_enrollment(token))
    }

    /// Bind the first challenge-proven X25519 key for an already enrolled
    /// signing identity, or assert that a previously bound key is unchanged.
    pub async fn bind_machine_encryption_public_key(
        &self,
        machine_id: &str,
        signing_public_key: &str,
        encryption_public_key: &str,
    ) -> Result<()> {
        dispatch_storage!(
            self,
            bind_machine_encryption_public_key(
                machine_id,
                signing_public_key,
                encryption_public_key
            )
        )
    }

    pub async fn revoke_machine(&self, machine_id: &str) -> Result<()> {
        dispatch_storage!(self, revoke_machine(machine_id))
    }
}

#[cfg(test)]
mod tests {
    const ALLOWED: [&str; 25] = [
        // A fixture of tests.
        "components/server-runtime/src/server/agents/policy/parity.rs",
        // The copy from PostgreSQL to SQLite.
        "components/store/src/store/copy.rs",
        "components/store/src/store/machines.rs",
        "components/store/src/store/machines/postgres.rs",
        "components/store/src/store/machines/sqlite.rs",
        // Locks the Machine and compares its epoch in the transaction of the journal.
        "components/store/src/store/plugin_operations.rs",
        // Writes the reserved local Machine with the session.
        "components/store/src/store/policy_profiles/fence.rs",
        // Accounts lock the Machine and check its key in their own transactions.
        // They change with the registry.
        "components/store/src/store/provider_accounts/browser_pending_navigations.rs",
        "components/store/src/store/provider_accounts/browser_share_resets.rs",
        "components/store/src/store/provider_accounts/grants.rs",
        "components/store/src/store/provider_accounts/logins.rs",
        "components/store/src/store/provider_accounts/logins/dispatch.rs",
        "components/store/src/store/provider_accounts/logins/native_admission.rs",
        "components/store/src/store/provider_accounts/logins/native_binding.rs",
        "components/store/src/store/provider_accounts/logins/native_logout.rs",
        "components/store/src/store/provider_accounts/portable.rs",
        "components/store/src/store/provider_accounts/portable/sign_in.rs",
        "components/store/src/store/provider_accounts/revocation/account_removals.rs",
        "components/store/src/store/provider_accounts/revocation/browser_revocations.rs",
        "components/store/src/store/provider_accounts/revocation/login_stops.rs",
        "components/store/src/store/provider_accounts/revocation/remote_wipes.rs",
        "components/store/src/store/provider_accounts/revocation/stops.rs",
        // Joins a session with its Machine.
        "components/store/src/store/session_dimensions.rs",
        // Compare the epoch in the transaction that takes the usage.
        "components/store/src/store/usage/ingest.rs",
        "components/store/src/store/usage/sqlite.rs",
    ];

    /// A statement elsewhere would use the rows a move leaves behind.
    #[test]
    fn only_these_files_name_the_machine_tables() {
        let tables = ["machines", "machine_enrollment_tokens"];
        assert_eq!(
            crate::store::test_table_files::files_naming(&tables),
            ALLOWED
        );
    }
}
