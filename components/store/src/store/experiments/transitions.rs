//! What Evals reads of experiments: their audited changes, oldest first.
use anyhow::Result;

use super::ledger::ExperimentTables;
use crate::store::{
    Store, eval_sources::read_source, ledger_place::Domain as _, observed_sql as sql,
};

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
        let place = ExperimentTables::place(self).stay().await?;
        if let Some(home) = place.home() {
            let rows = home.audit_after(after, limit).await?;
            return Ok(rows
                .into_iter()
                .map(|row| ExperimentTransition {
                    id: row.id,
                    experiment_id: row.experiment_id,
                    after_revision: row.after_revision,
                    action: row.action,
                    ts_ms: row.ts_ms,
                })
                .collect());
        }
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
