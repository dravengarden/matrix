use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

use super::{EvalLedger, Family, is_token48, read_ledger, write_ledger};
use crate::store::{Store, observed_sql as sql, strip_nul_str};

pub const EVAL_HOUR_MS: i64 = 3_600_000;
pub const EVAL_DAY_MS: i64 = 24 * EVAL_HOUR_MS;
pub const EVAL_PRUNE_BATCH: i64 = 5_000;

#[must_use]
pub const fn eval_day_start(at_ms: i64) -> i64 {
    at_ms.saturating_sub(at_ms.rem_euclid(EVAL_DAY_MS))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct EvalAccountWindow {
    pub account_id: String,
    pub provider: String,
    pub limit_id: String,
    pub observed_at_ms: i64,
    pub used_ppm: i64,
    pub resets_at_ms: Option<i64>,
}

impl Store {
    /// Delete at most one bounded batch of facts that were written before
    /// `cutoff_ms` and that the copy named `lane` has sent. Without a copy
    /// nothing goes. The time of the write decides, so that a projector that
    /// looks back always finds what it wrote.
    ///
    /// The last sent fact stays, so that new facts get later times than it
    /// also if the clock goes back. They would never be sent otherwise.
    ///
    /// Release markers stay: a component that returns to a known version must
    /// find its marker, or it would get a second one with a new time.
    pub async fn prune_sent_eval_facts(&self, lane: &str, cutoff_ms: i64) -> Result<u64> {
        if !self.evals_mode().enabled() {
            return Ok(0);
        }
        let sent = self.eval_copy_cursor(lane).await?;
        Ok(write_ledger!(self, |tx| {
            sql::query(
                "DELETE FROM eval_facts WHERE fact_id IN (
                    SELECT fact_id FROM eval_facts
                    WHERE ingested_at_ms < $1 AND family <> $2
                        AND ingested_at_ms <= $3 AND (ingested_at_ms < $3 OR fact_id < $4)
                    ORDER BY ingested_at_ms, fact_id LIMIT $5
                )",
            )
            .bind(cutoff_ms)
            .bind(Family::ReleaseMarker.as_str())
            .bind(sent.ingested_at_ms)
            .bind(&sent.fact_id)
            .bind(EVAL_PRUNE_BATCH)
            .execute(&mut *tx)
            .await?
            .rows_affected()
        }))
    }

    pub async fn prune_eval_account_windows_before(&self, cutoff_ms: i64) -> Result<u64> {
        if !self.evals_mode().enabled() {
            return Ok(0);
        }
        Ok(write_ledger!(self, |tx| {
            sql::query(
                "DELETE FROM eval_account_windows WHERE (account_id, limit_id, observed_at_ms) IN (
                    SELECT account_id, limit_id, observed_at_ms FROM eval_account_windows
                    WHERE observed_at_ms < $1
                    ORDER BY observed_at_ms, account_id, limit_id LIMIT $2
                )",
            )
            .bind(cutoff_ms)
            .bind(EVAL_PRUNE_BATCH)
            .execute(&mut *tx)
            .await?
            .rows_affected()
        }))
    }

    /// Persist a normalized observation. Replayed observations keep their
    /// original values so a repeated source delivery cannot rewrite history.
    pub async fn insert_eval_account_window(&self, window: &EvalAccountWindow) -> Result<bool> {
        if !self.evals_mode().enabled() {
            return Ok(false);
        }
        ensure!(
            is_token48(&window.limit_id),
            "invalid eval account limit id"
        );
        ensure!(
            (0..=1_000_000).contains(&window.used_ppm),
            "invalid eval account use in ppm"
        );
        Ok(write_ledger!(self, |tx| {
            sql::query(
                "INSERT INTO eval_account_windows (account_id, provider, limit_id, observed_at_ms, used_ppm, resets_at_ms)
                 VALUES ($1, $2, $3, $4, $5, $6)
                 ON CONFLICT (account_id, limit_id, observed_at_ms) DO NOTHING"
            )
            .bind(strip_nul_str(&window.account_id)).bind(strip_nul_str(&window.provider)).bind(&window.limit_id)
            .bind(window.observed_at_ms).bind(window.used_ppm).bind(window.resets_at_ms)
            .execute(&mut *tx).await?.rows_affected() == 1
        }))
    }

    /// Keyset read over normalized account observations. A projector can
    /// replay its lookback by omitting `after` on the first page.
    pub async fn eval_account_windows(
        &self,
        since_ms: i64,
        after: Option<&EvalAccountWindow>,
        limit: u32,
    ) -> Result<Vec<EvalAccountWindow>> {
        let time = after.map(|row| row.observed_at_ms);
        let account = after.map(|row| row.account_id.as_str());
        let key = after.map(|row| row.limit_id.as_str());
        Ok(read_ledger!(self.eval_ledger()?, |pool| {
            sql::query_as(
            "SELECT account_id, provider, limit_id, observed_at_ms, used_ppm, resets_at_ms
             FROM eval_account_windows WHERE observed_at_ms >= $1
               AND (CAST($2 AS BIGINT) IS NULL OR (observed_at_ms, account_id, limit_id) > ($2, $3, $4))
             ORDER BY observed_at_ms, account_id, limit_id LIMIT $5"
        )
        .bind(since_ms).bind(time).bind(account).bind(key).bind(i64::from(limit))
        .fetch_all(pool).await
        })?)
    }
}
