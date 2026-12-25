//! Inert phase-one receipt vocabulary and schema reader.
//!
//! No serving path writes the new table. A later accepted compatibility
//! writer must atomically commit ownership and the receipt before enabling
//! new-format admission. This reader alone is not a rollback writer floor.
use super::{StorageBackend, Store, observed_sql as sql};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

pub const RECEIPT_FORMAT_VERSION: i32 = 1;

/// The caller must authorize receipt visibility before resolving this key.
/// Targets are an exact canonical logical scope, not a display label.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiptKey {
    pub authority_scope: String,
    pub command_domain: String,
    pub target_scope: String,
    pub operation_id: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "durability", rename_all = "snake_case", deny_unknown_fields)]
pub enum AcceptanceMode {
    Persistent,
    ProcessLocal { process_incarnation: String },
}

/// Persisted outcomes are distinct from pre-admission retryable refusals.
/// A pending or uncertain receipt never implies accepted work.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum ReceiptOutcome {
    Pending { reservation_id: String },
    Uncertain { reservation_id: String },
    Committed { revision: u64 },
    Rejected { reason: String },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MutationReceipt {
    pub fingerprint: String,
    pub outcome: ReceiptOutcome,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case", deny_unknown_fields)]
pub enum AdmissionResult {
    /// Nothing acquired ownership; the operation ID remains reusable.
    NotAdmitted { reason: String },
    Receipt {
        receipt: MutationReceipt,
        mode: AcceptanceMode,
        duplicate: bool,
    },
}

impl MutationReceipt {
    /// Duplicate lookup is performed before new-command eligibility.
    pub fn duplicate_for(
        &self,
        fingerprint: &str,
        mode: AcceptanceMode,
    ) -> Result<AdmissionResult> {
        ensure!(
            self.fingerprint == fingerprint,
            "operation_fingerprint_conflict"
        );
        Ok(AdmissionResult::Receipt {
            receipt: self.clone(),
            mode,
            duplicate: true,
        })
    }
}

impl Store {
    /// Read-only schema capability, deliberately not an admission operation.
    /// Unknown formats fail closed, rather than looking like absent receipts.
    pub async fn session_mutation_receipt(
        &self,
        key: &ReceiptKey,
    ) -> Result<Option<MutationReceipt>> {
        let statement = "SELECT fingerprint, format_version, outcome_json FROM session_mutation_receipts WHERE authority_scope=$1 AND command_domain=$2 AND target_scope=$3 AND operation_id=$4";
        let row: Option<(String, i32, String)> = match &self.backend {
            StorageBackend::Postgres(db) => {
                sql::query_as(statement)
                    .bind(&key.authority_scope)
                    .bind(&key.command_domain)
                    .bind(&key.target_scope)
                    .bind(&key.operation_id)
                    .fetch_optional(&db.pool)
                    .await?
            }
            StorageBackend::Sqlite(db) => {
                sql::query_as(statement)
                    .bind(&key.authority_scope)
                    .bind(&key.command_domain)
                    .bind(&key.target_scope)
                    .bind(&key.operation_id)
                    .fetch_optional(&db.pool)
                    .await?
            }
        };
        row.map(|(fingerprint, version, json)| {
            ensure!(
                version == RECEIPT_FORMAT_VERSION,
                "unsupported Session mutation receipt format {version}"
            );
            Ok(MutationReceipt {
                fingerprint,
                outcome: serde_json::from_str(&json)?,
            })
        })
        .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::borrow::Cow;

    fn key() -> ReceiptKey {
        ReceiptKey {
            authority_scope: "fixture-owner".into(),
            command_domain: "queue".into(),
            target_scope: "fixture-session".into(),
            operation_id: "fixture-operation".into(),
        }
    }

    #[test]
    fn process_local_vocabulary_preserves_pending_duplicate_and_fingerprint_conflict() {
        let receipt = MutationReceipt {
            fingerprint: "one".into(),
            outcome: ReceiptOutcome::Pending {
                reservation_id: "r".into(),
            },
        };
        let mode = AcceptanceMode::ProcessLocal {
            process_incarnation: "process-1".into(),
        };
        let result = receipt.duplicate_for("one", mode.clone()).unwrap();
        assert_eq!(
            result,
            AdmissionResult::Receipt {
                receipt: receipt.clone(),
                mode,
                duplicate: true
            }
        );
        assert!(
            receipt
                .duplicate_for("other", AcceptanceMode::Persistent)
                .is_err()
        );
        let value = serde_json::to_value(&result).unwrap();
        assert_eq!(
            serde_json::from_value::<AdmissionResult>(value).unwrap(),
            result
        );
    }

    fn predecessor_migrator(
        mut full: sqlx::migrate::Migrator,
        new_version: i64,
    ) -> sqlx::migrate::Migrator {
        full.migrations = Cow::Owned(
            full.iter()
                .filter(|m| m.version < new_version)
                .cloned()
                .collect(),
        );
        full.set_ignore_missing(true);
        full
    }

    async fn empty_schema_rollback_contract(url: &str) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::connect_without_template(url, dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let key = key();
        assert!(
            store
                .session_mutation_receipt(&key)
                .await
                .unwrap()
                .is_none()
        );
        let mut session = super::super::fixtures::session(&key.target_scope);
        session.status = crate::agent_model::Status::Exited;
        store.insert_session(&session).await.unwrap();
        // Run the predecessor's exact embedded migration set against a DB
        // with the new, empty additive schema; exercise its unchanged legacy
        // writers, then re-upgrade. No authoritative new rows exist.
        match &store.backend {
            StorageBackend::Postgres(db) => {
                predecessor_migrator(sqlx::migrate!("../../migrations"), 124)
                    .run(&db.pool)
                    .await
                    .unwrap();
            }
            StorageBackend::Sqlite(db) => {
                predecessor_migrator(sqlx::migrate!("../../migrations/sqlite"), 99)
                    .run(&db.pool)
                    .await
                    .unwrap();
            }
        }
        store
            .update_status(&session.id, crate::agent_model::Status::Crashed)
            .await
            .unwrap();
        store.update_pending(&session.id, &[], &[]).await.unwrap();
        store.migrate().await.unwrap();
        let restored = store
            .load_startup_sessions(&std::collections::HashSet::new())
            .await
            .unwrap();
        assert!(restored.iter().any(|row| row.index.meta.id == session.id
            && row.index.meta.status == crate::agent_model::Status::Crashed));
        assert!(
            store
                .session_mutation_receipt(&key)
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn sqlite_inert_mutation_schema_predecessor_compatibility() {
        empty_schema_rollback_contract("sqlite::memory:").await;
    }

    #[tokio::test]
    #[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
    async fn postgres_inert_mutation_schema_predecessor_compatibility() {
        empty_schema_rollback_contract(&std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap()).await;
    }
}
