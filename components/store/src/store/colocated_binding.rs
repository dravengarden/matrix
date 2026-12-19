use crate::store::observed_sql as sql;
use anyhow::Result;
use matrix_wire::execution_environment::{
    ColocatedBindingV1, ColocatedPendingV1, ExecutionBinding,
};

use super::{PostgresStorage, SqliteStorage, StorageBackend, Store};
use matrix_wire::machine_protocol::colocated::FailureCode;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct ColocatedFailure {
    pub preparation_id: String,
    pub code: FailureCode,
    pub at_ms: i64,
}

pub(super) enum FailureUpdate<'a> {
    Set(ColocatedFailure, &'a str),
    Clear(String),
}

/// The live generation observed before requesting workspace preparation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColocatedGeneration {
    pub auth_generation: u64,
    pub provider_generation_digest: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ColocatedPreparation {
    Pending(ColocatedGeneration),
    Finalized(Box<ColocatedBindingV1>),
    Superseded(Box<ColocatedBindingV1>),
    GenerationChanged,
    Failed,
    Conflict,
    Trashed,
    Gone,
}

#[derive(sqlx::FromRow)]
struct SessionBindingRow {
    provider: String,
    provider_account_id: String,
    provider_auth_generation: Option<i64>,
    provider_generation_digest: String,
    machine_id: String,
    workspace_id: Option<String>,
    workspace_source_path: Option<String>,
    cwd: String,
    execution_binding: Option<sqlx::types::Json<ExecutionBinding>>,
    trashed_at_ms: Option<i64>,
    colocated_failure: Option<sqlx::types::Json<ColocatedFailure>>,
    colocated_request_id: Option<String>,
}

impl SessionBindingRow {
    fn preparation(&self, expected: &ColocatedPendingV1, committing: bool) -> ColocatedPreparation {
        if self.provider != "antigravity"
            || self.provider_account_id != expected.account_id.as_str()
            || self.machine_id != expected.machine_id
            || self.workspace_id.as_deref() != Some(expected.workspace_id.as_str())
            || self.workspace_source_path.as_deref() != Some(expected.source_path.as_str())
        {
            return ColocatedPreparation::Conflict;
        }
        if self.trashed_at_ms.is_some() {
            return ColocatedPreparation::Trashed;
        }
        let Some(binding) = &self.execution_binding else {
            return ColocatedPreparation::Conflict;
        };
        if self.cwd == expected.source_path
            && binding.0.colocated_pending().as_ref() == Some(expected)
        {
            if !committing
                && self
                    .colocated_failure
                    .as_ref()
                    .is_some_and(|failure| failure.preparation_id == expected.preparation_id)
            {
                return ColocatedPreparation::Failed;
            }
            let Some(auth_generation) = self
                .provider_auth_generation
                .and_then(|value| u64::try_from(value).ok())
                .filter(|generation| *generation > 0)
            else {
                return ColocatedPreparation::GenerationChanged;
            };
            if self.provider_generation_digest.is_empty() {
                return ColocatedPreparation::GenerationChanged;
            }
            return ColocatedPreparation::Pending(ColocatedGeneration {
                auth_generation,
                provider_generation_digest: self.provider_generation_digest.clone(),
            });
        }
        match binding.0.colocated() {
            Some(binding) if binding.pending == *expected && binding.workspace.cwd == self.cwd => {
                ColocatedPreparation::Finalized(Box::new(binding))
            }
            _ => ColocatedPreparation::Conflict,
        }
    }
}

impl Store {
    /// Inspect durable preparation with `None` before requesting Machine work.
    /// Commit the exact pending intent and cwd using the generation returned
    /// before the Machine request. An obsolete reply must be prepared again.
    /// Finalized worktree identity survives generation changes. After a lost
    /// commit response, inspect the intent again. Wait for the Hub store barrier
    /// after Restore before rechecking a trashed row.
    pub async fn prepare_colocated_binding(
        &self,
        pending: &ColocatedPendingV1,
        candidate: Option<(&ColocatedBindingV1, &ColocatedGeneration)>,
    ) -> Result<ColocatedPreparation> {
        pending.validate().map_err(anyhow::Error::msg)?;
        if let Some((candidate, _)) = candidate {
            candidate.validate().map_err(anyhow::Error::msg)?;
            anyhow::ensure!(candidate.pending == *pending, "colocated intent differs");
        }
        Ok(self
            .colocated_transaction(pending, candidate, None)
            .await?
            .0)
    }

    pub async fn inspect_colocated_preparation(
        &self,
        pending: &ColocatedPendingV1,
    ) -> Result<(ColocatedPreparation, String)> {
        pending.validate().map_err(anyhow::Error::msg)?;
        self.colocated_transaction(pending, None, None).await
    }

    pub(super) async fn colocated_transaction(
        &self,
        pending: &ColocatedPendingV1,
        candidate: Option<(&ColocatedBindingV1, &ColocatedGeneration)>,
        failure_update: Option<FailureUpdate<'_>>,
    ) -> Result<(ColocatedPreparation, String)> {
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.prepare_colocated_binding(pending, candidate, failure_update)
                    .await
            }
            StorageBackend::Sqlite(db) => {
                db.prepare_colocated_binding(pending, candidate, failure_update)
                    .await
            }
        }
    }
}

macro_rules! queries {
    ($backend:ty, $begin:literal, $lock:literal, $deleted:literal, $updated:literal, $mirror:path) => {
        impl $backend {
            async fn prepare_colocated_binding(
                &self,
                pending: &ColocatedPendingV1,
                candidate: Option<(&ColocatedBindingV1, &ColocatedGeneration)>,
                failure_update: Option<FailureUpdate<'_>>,
            ) -> Result<(ColocatedPreparation, String)> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "colocated_binding::prepare_colocated_binding").await?;
                let row: Option<SessionBindingRow> = sql::query_as(concat!(
                    "SELECT provider, provider_account_id, provider_auth_generation, provider_generation_digest,
                            machine_id, workspace_id, workspace_source_path, cwd, execution_binding, trashed_at_ms, colocated_failure, colocated_request_id
                     FROM sessions WHERE id = $1 AND ", $deleted, " IS NULL", $lock,
                ))
                .bind(&pending.session_id)
                .fetch_optional(&mut *tx)
                .await?;
                let request_id = row.as_ref()
                    .and_then(|row| row.colocated_request_id.clone())
                    .unwrap_or_else(|| format!("colocated-{}", pending.preparation_id));
                let current = row.map_or(ColocatedPreparation::Gone, |row| row.preparation(pending, candidate.is_some()));
                if let Some(update) = failure_update {
                    let active = matches!(current, ColocatedPreparation::Pending(_) | ColocatedPreparation::GenerationChanged);
                    let update = match update {
                        FailureUpdate::Set(failure, expected) if active && request_id == expected =>
                            Some((Some(sqlx::types::Json(failure)), request_id.clone())),
                        FailureUpdate::Clear(next) if current == ColocatedPreparation::Failed =>
                            Some((None, next)),
                        _ => None,
                    };
                    if let Some((failure, next)) = update {
                        sql::query("UPDATE sessions SET colocated_failure = $2, colocated_request_id = $3 WHERE id = $1")
                            .bind(&pending.session_id)
                            .bind(failure)
                            .bind(next)
                            .execute(&mut *tx)
                            .await?;
                    }
                    sql::commit(tx).await?;
                    return Ok((current, request_id));
                }
                let result = match (current, candidate) {
                    (ColocatedPreparation::Pending(generation), Some((_, expected_generation)))
                        if &generation != expected_generation => ColocatedPreparation::GenerationChanged,
                    (ColocatedPreparation::Pending(_), Some((candidate, _))) => {
                        let cwd = &candidate.workspace.cwd;
                        // The selected row remains locked through this update.
                        // Compare decoded records under the lock so SQLite key order is irrelevant.
                        let (stored_cwd, stored): (String, sqlx::types::Json<ColocatedBindingV1>) =
                            sql::query_as(concat!(
                            "UPDATE sessions SET execution_binding = $2, cwd = $3, colocated_failure = NULL, colocated_request_id = NULL,
                             title = CASE WHEN title = $4 THEN $5 ELSE title END, ", $updated,
                            " WHERE id = $1 RETURNING cwd, execution_binding",
                        ))
                        .bind(&pending.session_id)
                        .bind(sqlx::types::Json(candidate))
                        .bind(cwd)
                        .bind(format!("antigravity · {}", pending.source_path))
                        .bind(format!("antigravity · {cwd}"))
                        .fetch_one(&mut *tx)
                        .await?;
                        anyhow::ensure!(stored_cwd == *cwd && stored.0 == *candidate,
                            "stored colocated workspace differs from the candidate");
                        $mirror(&mut tx, &pending.session_id).await?;
                        ColocatedPreparation::Finalized(Box::new(stored.0))
                    }
                    (ColocatedPreparation::Finalized(stored), Some((candidate, _)))
                        if stored.as_ref() != candidate => ColocatedPreparation::Superseded(stored),
                    (current, _) => current,
                };
                sql::commit(tx).await?;
                Ok((result, request_id))
            }
        }
    };
}

queries!(
    PostgresStorage,
    "BEGIN",
    " FOR UPDATE",
    "deleted_at",
    "updated_at = now()",
    super::session_agents::mirror_pg
);
queries!(
    SqliteStorage,
    "BEGIN IMMEDIATE",
    "",
    "deleted_at_ms",
    "updated_at_ms = CAST(unixepoch('subsec') * 1000 AS INTEGER)",
    super::session_agents::mirror_sqlite
);

#[cfg(test)]
mod tests;
