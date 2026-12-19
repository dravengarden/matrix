//! Durable retry control and keyset recovery for colocated workspace intents.

use super::colocated_binding::{ColocatedFailure, FailureUpdate};
use crate::store::observed_sql as sql;
use anyhow::Result;
use matrix_wire::execution_environment::ColocatedPendingV1;
use matrix_wire::machine_protocol::colocated::FailureCode;

use super::{PostgresStorage, SqliteStorage, StorageBackend, Store};

impl Store {
    pub async fn set_colocated_failure(
        &self,
        pending: &ColocatedPendingV1,
        request_id: &str,
        code: FailureCode,
    ) -> Result<()> {
        let failure = ColocatedFailure {
            preparation_id: pending.preparation_id.clone(),
            code,
            at_ms: chrono::Utc::now().timestamp_millis(),
        };
        self.colocated_transaction(pending, None, Some(FailureUpdate::Set(failure, request_id)))
            .await?;
        Ok(())
    }

    pub async fn clear_colocated_failure(&self, pending: &ColocatedPendingV1) -> Result<()> {
        let next = format!("colocated-{}", uuid::Uuid::new_v4());
        self.colocated_transaction(pending, None, Some(FailureUpdate::Clear(next)))
            .await?;
        Ok(())
    }

    pub async fn pending_colocated_sessions(
        &self,
        machine_id: Option<&str>,
        after_session_id: Option<&str>,
        limit: i64,
    ) -> Result<Vec<String>> {
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.pending_colocated_sessions(machine_id, after_session_id, limit)
                    .await
            }
            StorageBackend::Sqlite(db) => {
                db.pending_colocated_sessions(machine_id, after_session_id, limit)
                    .await
            }
        }
    }
}

macro_rules! recovery_queries {
    ($backend:ty, $deleted:literal, $phase:literal, $cast:literal) => {
        impl $backend {
            async fn pending_colocated_sessions(
                &self,
                machine_id: Option<&str>,
                after_session_id: Option<&str>,
                limit: i64,
            ) -> Result<Vec<String>> {
                Ok(sql::query_scalar(concat!(
                    "SELECT id FROM sessions WHERE ($1",
                    $cast,
                    " IS NULL OR machine_id = $1)
                       AND ($2",
                    $cast,
                    " IS NULL OR id > $2) AND ",
                    $deleted,
                    " IS NULL
                       AND trashed_at_ms IS NULL AND colocated_failure IS NULL
                       AND ",
                    $phase,
                    " = 'colocated_pending_v1' ORDER BY id LIMIT $3"
                ))
                .bind(machine_id)
                .bind(after_session_id)
                .bind(limit)
                .fetch_all(&self.pool)
                .await?)
            }
        }
    };
}

recovery_queries!(
    PostgresStorage,
    "deleted_at",
    "execution_binding->>'phase'",
    "::TEXT"
);
recovery_queries!(
    SqliteStorage,
    "deleted_at_ms",
    "CASE WHEN json_valid(execution_binding) THEN json_extract(execution_binding, '$.phase') END",
    ""
);
