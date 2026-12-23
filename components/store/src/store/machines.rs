//! The enrolled Machines: reads, and the status that a connection writes. The SQL
//! of enrolment and revocation stays with the backends until that change is due
//! (`specs/changes/chg-n24pzc-hub-sunset`, "Moving accounts, auth and Machines").

use anyhow::Result;
use serde_json::Value;

use super::eval_sources::read_source;
use super::{StorageBackend, Store, observed_sql as sql};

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
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    const ALLOWED: [&str; 28] = [
        // A fixture of tests.
        "components/server-runtime/src/server/agents/policy/parity.rs",
        // Enrolment, revocation, and the encryption key that a connection binds.
        "components/store/src/store.rs",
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
        // Enrolment, revocation, and the encryption key.
        "components/store/src/store/sqlite.rs",
        "components/store/src/store/sqlite/machine_identity.rs",
        // Compare the epoch in the transaction that takes the usage.
        "components/store/src/store/usage/ingest.rs",
        "components/store/src/store/usage/sqlite.rs",
    ];

    /// Text without test modules, line breaks and continuations. A module ends
    /// at the brace below its first letter; what follows it counts again.
    fn production(text: &str) -> String {
        let mut words = Vec::new();
        let mut module_end = None;
        for line in text.lines() {
            if let Some(end) = &module_end {
                if line == end {
                    module_end = None;
                }
            } else if line.contains("mod ") && line.ends_with("tests {") {
                let indent = line.len() - line.trim_start().len();
                module_end = Some(format!("{}}}", &line[..indent]));
            } else {
                words.extend(
                    line.split(|c: char| c.is_whitespace() || c == '\\')
                        .filter(|word| !word.is_empty()),
                );
            }
        }
        words.join(" ")
    }

    fn names_the_tables(text: &str) -> bool {
        let text = production(text);
        text.contains("machine_enrollment_tokens")
            || ["FROM", "JOIN", "INTO", "UPDATE"].iter().any(|verb| {
                text.match_indices(&format!("{verb} machines"))
                    .any(|(at, found)| {
                        let next = text[at + found.len()..].chars().next();
                        next.is_none_or(|c| !c.is_alphanumeric() && c != '_')
                    })
            })
    }

    #[test]
    fn a_statement_is_found_across_lines() {
        assert!(names_the_tables(
            "\"SELECT 1 \\\n   FROM \\\n  machines WHERE\""
        ));
        assert!(names_the_tables("INSERT INTO machines(id)"));
        assert!(!names_the_tables("FROM usage_execution_machines"));
        assert!(!names_the_tables("FROM machines_old"));
        assert!(!names_the_tables(
            "fn a() {}\n#[cfg(test)]\nmod tests {\n    UPDATE machines SET\n}\n"
        ));
        assert!(names_the_tables(
            "mod a_tests {\n    fn b() {\n    }\n}\nUPDATE machines SET"
        ));
    }

    /// A statement elsewhere would use the rows a move leaves behind.
    #[test]
    fn only_these_files_name_the_machine_tables() {
        fn scan(dir: &Path, root: &Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let name = path.strip_prefix(root).unwrap().to_string_lossy();
                if path.is_dir() {
                    if !name.contains("test") {
                        scan(&path, root, found);
                    }
                } else if name.ends_with(".rs")
                    && !name.contains("test")
                    && names_the_tables(&std::fs::read_to_string(&path).unwrap())
                {
                    found.push(name.into_owned());
                }
            }
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut found = Vec::new();
        for dir in ["src", "components"] {
            scan(&root.join(dir), &root, &mut found);
        }
        found.sort();
        assert_eq!(found, ALLOWED);
    }
}
