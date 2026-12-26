//! Core-only creation/adoption. Historical Plugin ledger bytes never advance.

use super::{CORE_IMPORT, LEGACY_SQLITE_CHECKSUM, PasskeyStorage};
use crate::core_security::{Authority, Phase, Source};
use crate::plugin_storage::NamespaceBackend;
use anyhow::{Result, ensure};

const OWNER_TABLE: &str = "_cowboy_core_security_owner";
const OWNER_DDL: &str = "CREATE TABLE IF NOT EXISTS _cowboy_core_security_owner (singleton INTEGER PRIMARY KEY CHECK (singleton = 1), authority TEXT NOT NULL)";
const OWNER_SELECT: &str = "SELECT authority FROM _cowboy_core_security_owner WHERE singleton = 1";

fn baseline() -> &'static str {
    // The final source-file newline is not part of the historical SQL string.
    include_str!("baseline-sqlite.sql").trim_end_matches('\n')
}

impl PasskeyStorage {
    pub async fn validate_adoption(backend: &NamespaceBackend) -> Result<()> {
        let pool = Self::sqlite_pool(backend)?;
        Self::validate_ledger(pool).await?;
        let sql = "SELECT COUNT(*) FROM _cowboy_import WHERE name = $1";
        let count: i64 = sqlx::query_scalar(sql)
            .bind(CORE_IMPORT)
            .fetch_one(pool)
            .await?;
        let owned: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = $1)",
        )
        .bind(OWNER_TABLE)
        .fetch_one(pool)
        .await?;
        ensure!(
            count == 1,
            "CoreSecurity adoption requires the existing complete import receipt"
        );
        ensure!(
            !owned,
            "namespace is already core-owned but its database authority is missing"
        );
        Ok(())
    }

    pub async fn open_core(
        backend: NamespaceBackend,
        authority: &Authority,
        phase: Phase,
        checkpoint: &impl Fn(crate::store::HandoffPoint) -> Result<()>,
    ) -> Result<Self> {
        // Reserve the single writer before reading schema or receipts.
        let pool = Self::sqlite_pool(&backend)?;
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        let tables: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
        )
        .fetch_all(&mut *tx)
        .await?;
        let fresh = authority.passkeys.source == Source::Fresh && phase == Phase::Prepared;
        if fresh && tables.is_empty() {
            let ledger = "CREATE TABLE _cowboy_plugin_migrations (version TEXT PRIMARY KEY, checksum TEXT NOT NULL, applied_at_ms INTEGER NOT NULL)";
            let insert = "INSERT INTO _cowboy_plugin_migrations (version, checksum, applied_at_ms) VALUES ('0001', $1, CAST(strftime('%s', 'now') AS INTEGER) * 1000)";
            sqlx::query(ledger).execute(&mut *tx).await?;
            sqlx::raw_sql(baseline()).execute(&mut *tx).await?;
            sqlx::query(insert)
                .bind(LEGACY_SQLITE_CHECKSUM)
                .execute(&mut *tx)
                .await?;
            sqlx::query("INSERT INTO _cowboy_import (name, applied_at_ms) VALUES ($1, $2)")
                .bind(CORE_IMPORT)
                .bind(chrono::Utc::now().timestamp_millis())
                .execute(&mut *tx)
                .await?;
        } else {
            // Never use a missing receipt to import stale core data. A prepared
            // fresh retry is either wholly empty or already has our exact token.
            let rows: Vec<(String, String)> =
                sqlx::query_as("SELECT version, checksum FROM _cowboy_plugin_migrations")
                    .fetch_all(&mut *tx)
                    .await?;

            ensure!(
                rows == vec![("0001".to_owned(), LEGACY_SQLITE_CHECKSUM.to_owned())],
                "incompatible core Passkey migration ledger"
            );
            let imported: i64 =
                sqlx::query_scalar("SELECT COUNT(*) FROM _cowboy_import WHERE name = $1")
                    .bind(CORE_IMPORT)
                    .fetch_one(&mut *tx)
                    .await?;
            ensure!(
                imported == 1,
                "CoreSecurity requires the existing complete import receipt"
            );
            ensure!(
                !fresh || tables.iter().any(|name| name == OWNER_TABLE),
                "prepared fresh namespace contains unowned state; refusing reconciliation"
            );
        }
        let owns = tables.iter().any(|name| name == OWNER_TABLE);
        let encoded = serde_json::to_string(authority)?;
        if phase == Phase::Prepared && !owns {
            sqlx::query(OWNER_DDL).execute(&mut *tx).await?;
            sqlx::query(
                "INSERT INTO _cowboy_core_security_owner (singleton, authority) VALUES (1, $1)",
            )
            .bind(&encoded)
            .execute(&mut *tx)
            .await?;
        }
        let found: Option<String> = sqlx::query_scalar(OWNER_SELECT)
            .fetch_optional(&mut *tx)
            .await?;
        ensure!(
            found.as_deref() == Some(encoded.as_str()),
            "CoreSecurity namespace ownership token is missing or conflicts with core authority"
        );

        checkpoint(crate::store::HandoffPoint::NamespacePrepared)?;
        tx.commit().await?;
        Ok(Self { pool: pool.clone() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest as _, Sha256};

    #[test]
    fn core_baseline_is_byte_identical_to_the_immutable_legacy_sql() {
        let host = crate::plugin_host::PluginHostSpec::from_json(include_bytes!(
            "../../../../examples/authentication/passkey/host.json"
        ));
        // Resolved below from the repository root, not a runtime Plugin package.
        assert!(host.is_ok());
        let storage = host.unwrap().storage.unwrap();
        assert_eq!(baseline(), storage.sqlite.migrations[0].sql);
        assert_eq!(
            format!("sha256:{:x}", Sha256::digest(baseline().as_bytes())),
            LEGACY_SQLITE_CHECKSUM
        );
    }
}
