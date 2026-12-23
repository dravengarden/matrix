//! What Evals reads of managed calls.
use anyhow::Result;

use super::super::eval_sources::read_source;
use super::{Store, sql};
use crate::managed_calls::lifecycle::Record;

#[derive(sqlx::FromRow)]
pub struct EndedCall {
    pub admission_order: i64,
    document: String,
}

impl EndedCall {
    pub fn record(&self) -> Result<Record> {
        Ok(serde_json::from_str(&self.document)?)
    }
}

impl Store {
    pub async fn last_call_admission(&self) -> Result<i64> {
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
