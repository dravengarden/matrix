use anyhow::Result;

use crate::{
    managed_calls::lifecycle::Record,
    store::{experiments::ExperimentTables, ledger_place::Domain as _},
};

use super::super::super::EvalAccountWindow;
use super::{EvalLedger, EvalTimeKey, Store, millis, read_ledger, sql};

#[derive(sqlx::FromRow)]
pub struct EvalIncident {
    pub id: String,
    pub received_ms: i64,
    pub occurred_ms: i64,
    pub classification: String,
    pub session_id: Option<String>,
    pub machine_id: Option<String>,
}

#[derive(sqlx::FromRow)]
pub struct EvalManagedCall {
    pub admission_order: i64,
    document: String,
}

impl EvalManagedCall {
    pub fn record(&self) -> Result<Record> {
        Ok(serde_json::from_str(&self.document)?)
    }
}

#[derive(sqlx::FromRow)]
pub struct EvalExperimentTransition {
    pub id: i64,
    pub experiment_id: String,
    pub after_revision: i64,
    pub action: String,
    pub ts_ms: i64,
}

impl Store {
    pub async fn eval_incidents(
        &self,
        since: i64,
        through: i64,
        after: &EvalTimeKey,
        limit: i64,
    ) -> Result<Vec<EvalIncident>> {
        Ok(read_source!(self, |pool, postgres| {
            let received = millis("i.received_at", postgres);
            let occurred = millis("i.occurred_at", postgres);
            let query = format!(
                "SELECT id, {received} AS received_ms, {occurred} AS occurred_ms,
                        classification, session_id, machine_id
                 FROM runtime_incidents i
                 WHERE {received} >= $1 AND {received} <= $2 AND ({received}, id) > ($3, $4)
                 ORDER BY received_ms, id LIMIT $5",
            );
            sql::query_as(&query)
                .bind(since)
                .bind(through)
                .bind(after.at_ms)
                .bind(&after.id)
                .bind(limit)
                .fetch_all(pool)
                .await
        })?)
    }

    pub async fn eval_historical_call_max(&self) -> Result<i64> {
        Ok(read_source!(self, |pool, _postgres| {
            sql::query_scalar("SELECT COALESCE(MAX(admission_order), 0) FROM managed_agent_calls")
                .fetch_one(pool)
                .await
        })?)
    }

    pub async fn eval_historical_calls(
        &self,
        after: i64,
        through: i64,
        limit: i64,
    ) -> Result<Vec<EvalManagedCall>> {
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

    pub async fn eval_experiment_transitions(
        &self,
        after: i64,
        limit: i64,
    ) -> Result<Vec<EvalExperimentTransition>> {
        let place = ExperimentTables::place(self).stay().await?;
        if let Some(home) = place.home() {
            let rows = home.audit_after(after, limit).await?;
            return Ok(rows
                .into_iter()
                .map(|row| EvalExperimentTransition {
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

    pub async fn eval_account_window_page(
        &self,
        since: i64,
        through: i64,
        after: &EvalTimeKey,
        limit: i64,
    ) -> Result<Vec<EvalAccountWindow>> {
        Ok(read_ledger!(self.eval_ledger()?, |pool| {
            sql::query_as(
                "SELECT account_id, provider, limit_id, observed_at_ms, used_ppm, resets_at_ms
                 FROM eval_account_windows
                 WHERE observed_at_ms >= $1 AND observed_at_ms <= $2
                   AND (observed_at_ms, account_id, limit_id) > ($3, $4, $5)
                 ORDER BY observed_at_ms, account_id, limit_id LIMIT $6",
            )
            .bind(since)
            .bind(through)
            .bind(after.at_ms)
            .bind(&after.id)
            .bind(&after.sub_id)
            .bind(limit)
            .fetch_all(pool)
            .await
        })?)
    }

    pub async fn eval_account_window_before(
        &self,
        row: &EvalAccountWindow,
    ) -> Result<Option<EvalAccountWindow>> {
        Ok(read_ledger!(self.eval_ledger()?, |pool| {
            sql::query_as(
                "SELECT account_id, provider, limit_id, observed_at_ms, used_ppm, resets_at_ms
                 FROM eval_account_windows
                 WHERE account_id = $1 AND limit_id = $2 AND observed_at_ms < $3
                 ORDER BY observed_at_ms DESC LIMIT 1",
            )
            .bind(&row.account_id)
            .bind(&row.limit_id)
            .bind(row.observed_at_ms)
            .fetch_optional(pool)
            .await
        })?)
    }
}
