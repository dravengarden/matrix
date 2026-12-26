//! What Evals and the model audit read of managed calls.
use anyhow::Result;

use super::super::{eval_sources::read_source, ledger_place::from_place};
use super::{
    Store,
    ledger::{CallTables, reads},
    sql,
};
use crate::managed_calls::lifecycle::Record;

#[derive(sqlx::FromRow)]
pub struct EndedCall {
    pub admission_order: i64,
    pub(super) document: String,
}

impl EndedCall {
    pub fn record(&self) -> Result<Record> {
        Ok(serde_json::from_str(&self.document)?)
    }
}

/// A completed call as it is stored. The audit reads fields of old rows that a
/// newer [`Record`] may not know, so it gets the documents.
#[derive(sqlx::FromRow)]
pub struct CompletedCall {
    pub admission_order: i64,
    pub document: String,
    pub request_document: String,
}

impl Store {
    /// A page for a separate read-only process, without starting work actors.
    ///
    /// # Errors
    /// If a move is unfinished, the stores disagree or a row cannot be read.
    pub async fn audit_completed_calls(
        &self,
        home: &std::path::Path,
        after: i64,
        limit: i64,
    ) -> Result<Vec<CompletedCall>> {
        self.read_group::<CallTables, _>(
            home.to_owned(),
            self.completed_calls_in_main(after, limit),
            move |db| reads::completed(db, after, limit),
        )
        .await
    }

    /// Completed calls in the order of their admission.
    pub async fn completed_calls(&self, after: i64, limit: i64) -> Result<Vec<CompletedCall>> {
        from_place!(
            self,
            CallTables,
            self.completed_calls_in_main(after, limit).await,
            move |db| reads::completed(db, after, limit)
        )
    }

    async fn completed_calls_in_main(&self, after: i64, limit: i64) -> Result<Vec<CompletedCall>> {
        Ok(read_source!(self, |pool, _postgres| {
            sql::query_as(
                "SELECT admission_order, document, request_document FROM managed_agent_calls
                 WHERE admission_order > $1 AND state = 'completed'
                 ORDER BY admission_order LIMIT $2",
            )
            .bind(after)
            .bind(limit)
            .fetch_all(pool)
            .await
        })?)
    }

    pub async fn last_call_admission(&self) -> Result<i64> {
        from_place!(
            self,
            CallTables,
            self.last_call_admission_in_main().await,
            reads::last_admission
        )
    }

    async fn last_call_admission_in_main(&self) -> Result<i64> {
        Ok(read_source!(self, |pool, _postgres| {
            sql::query_scalar("SELECT COALESCE(MAX(admission_order), 0) FROM managed_agent_calls")
                .fetch_one(pool)
                .await
        })?)
    }

    /// Calls that have ended, in the order of their admission.
    pub async fn ended_calls(
        &self,
        after: i64,
        through: i64,
        limit: i64,
    ) -> Result<Vec<EndedCall>> {
        from_place!(
            self,
            CallTables,
            self.ended_calls_in_main(after, through, limit).await,
            move |db| reads::ended_between(db, after, through, limit)
        )
    }

    async fn ended_calls_in_main(
        &self,
        after: i64,
        through: i64,
        limit: i64,
    ) -> Result<Vec<EndedCall>> {
        Ok(read_source!(self, |pool, _postgres| {
            sql::query_as(
                "SELECT admission_order, document FROM managed_agent_calls
                 WHERE admission_order > $1 AND admission_order <= $2
                   AND state IN ('completed', 'failed', 'cancelled')
                 ORDER BY admission_order LIMIT $3",
            )
            .bind(after)
            .bind(through)
            .bind(limit)
            .fetch_all(pool)
            .await
        })?)
    }

    /// Whether a call created this session.
    pub async fn session_is_called(&self, session_id: &str) -> Result<bool> {
        let session = session_id.to_owned();
        from_place!(
            self,
            CallTables,
            self.session_is_called_in_main(session_id).await,
            move |db| reads::is_child(db, &session)
        )
    }

    async fn session_is_called_in_main(&self, session_id: &str) -> Result<bool> {
        Ok(read_source!(self, |pool, _postgres| {
            sql::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM managed_agent_calls WHERE child_session_id = $1)",
            )
            .bind(session_id)
            .fetch_one(pool)
            .await
        })?)
    }
}
