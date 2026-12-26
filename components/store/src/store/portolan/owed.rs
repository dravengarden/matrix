//! What a change that the ledger has committed still owes the journal of the
//! main Store. Repeating it changes nothing.
use super::{PostgresStorage, SqliteStorage, sql};
use crate::store::preferences::rows::{Approval, Audit};
use anyhow::Result;

macro_rules! owed {
    ($(#[$attr:meta])* $storage:ty, $db:ty) => {
        $(#[$attr])*
        impl $storage {
            pub(in crate::store) async fn record_approval(
                &self,
                tx: &mut sqlx::Transaction<'_, $db>,
                owner: &str,
                operation: &str,
                approval: &Approval,
            ) -> Result<()> {
                sql::query(
                    "INSERT INTO portolan_approvals(proof_id,owner_id,operation_id,digest) \
                     VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING",
                )
                .bind(&approval.proof_id)
                .bind(owner)
                .bind(operation)
                .bind(&approval.digest)
                .execute(&mut **tx)
                .await?;
                Ok(())
            }

            pub(in crate::store) async fn record_audit(
                &self,
                tx: &mut sqlx::Transaction<'_, $db>,
                owner: &str,
                operation: &str,
                audit: &Audit,
            ) -> Result<()> {
                let recorded: Option<i64> = sql::query_scalar(
                    "SELECT revision FROM portolan_audit WHERE owner_id=$1 AND operation_id=$2",
                )
                .bind(owner)
                .bind(operation)
                .fetch_optional(&mut **tx)
                .await?;
                if recorded.is_some() {
                    return Ok(());
                }
                // Its first number may have gone to another change since.
                let revision: i64 = sql::query_scalar(
                    "INSERT INTO portolan_watermark(singleton,accepted) VALUES (1,1) \
                     ON CONFLICT(singleton) DO UPDATE SET accepted=portolan_watermark.accepted+1 \
                     RETURNING accepted",
                )
                .fetch_one(&mut **tx)
                .await?;
                sql::query(
                    "INSERT INTO portolan_audit \
                     (revision,owner_id,operation_id,digest,actor,privileged,accepted_ms,projection,proof_id) \
                     VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)",
                )
                .bind(revision)
                .bind(owner)
                .bind(operation)
                .bind(&audit.digest)
                .bind(&audit.actor)
                .bind(audit.privileged)
                .bind(audit.accepted_ms)
                .bind(&audit.projection)
                .bind(audit.proof_id.as_deref())
                .execute(&mut **tx)
                .await?;
                sql::query("INSERT INTO portolan_outbox(revision) VALUES($1)")
                    .bind(revision)
                    .execute(&mut **tx)
                    .await?;
                Ok(())
            }
        }
    };
}
owed!(
    #[allow(dead_code, reason = "Open catalog copies still call these methods")]
    PostgresStorage,
    sqlx::Postgres
);
owed!(SqliteStorage, sqlx::Sqlite);
