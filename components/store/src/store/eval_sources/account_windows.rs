use anyhow::Result;

use super::super::super::EvalAccountWindow;
use super::{EvalLedger, EvalTimeKey, Store, read_ledger, sql};

impl Store {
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
