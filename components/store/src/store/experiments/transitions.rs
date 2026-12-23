//! What Evals reads of experiments: their audited changes, oldest first.
use anyhow::Result;

use crate::store::{Store, eval_sources::read_source, observed_sql as sql};

#[derive(sqlx::FromRow)]
pub struct ExperimentTransition {
    pub id: i64,
    pub experiment_id: String,
    pub after_revision: i64,
    pub action: String,
    pub ts_ms: i64,
}

impl Store {
    pub async fn experiment_transitions(
        &self,
        after: i64,
        limit: i64,
    ) -> Result<Vec<ExperimentTransition>> {
        Ok(read_source!(self, |pool, _postgres| {
            sql::query_as(
                "SELECT id, experiment_id, after_revision, action, ts_ms FROM experiment_audit_log
                 WHERE id > $1
                 ORDER BY id LIMIT $2",
            )
            .bind(after)
            .bind(limit)
            .fetch_all(pool)
            .await
        })?)
    }
}
