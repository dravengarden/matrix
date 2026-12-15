//! Owner-only budget & admission summary queries over `p10_reservation_ledger`,
//! `p10_admission_records`, and `p10_admission_freezes` (`req-v2a107`, `req-v2a108`).
//!
//! Each ledger row lives in exactly one disjoint state (`final`, `prepared`/`dispatched`,
//! `unknown`, `non_dispatch`), guaranteeing settled, reserved, unknown, and remaining
//! totals never double-count.

use super::types::{P10BudgetPoolSummary, P10OwnerAdmissionMetrics, valid_id};
use crate::store::{StorageBackend, Store, observed_sql as sql};
use anyhow::{Result, ensure};

#[derive(sqlx::FromRow)]
struct PoolSummaryRow {
    pool: String,
    window_id: String,
    kind: String,
    limit_amount: i64,
    settled_amount: i64,
    reserved_amount: i64,
    unknown_amount: i64,
}

macro_rules! read_snapshot_backend {
    ($store:expr, $tx:ident, $body:block) => {
        match &$store.backend {
            StorageBackend::Postgres(db) => {
                let mut $tx = sql::begin(&db.pool).await?;
                sql::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
                    .execute(&mut *$tx)
                    .await?;
                let out = { $body };
                sql::commit($tx).await?;
                out
            }
            StorageBackend::Sqlite(db) => {
                let mut $tx = sql::begin(&db.pool).await?;
                let out = { $body };
                sql::commit($tx).await?;
                out
            }
        }
    };
}

impl Store {
    /// Compute owner-only budget and admission summary metrics in a single
    /// read-consistent snapshot across `p10_reservation_ledger`,
    /// `p10_admission_records`, and `p10_admission_freezes`.
    pub async fn p10_owner_admission_metrics(
        &self,
        owner_user_id: &str,
    ) -> Result<P10OwnerAdmissionMetrics> {
        ensure!(valid_id(owner_user_id), "invalid_owner");
        let (pool_rows, decision_counts, freeze_stats): (
            Vec<PoolSummaryRow>,
            (i64, i64, i64),
            (i64, i64),
        ) = read_snapshot_backend!(self, tx, {
            let pool_rows: Vec<PoolSummaryRow> = sql::query_as(
                "SELECT pool, window_id, kind, \
                        CAST(MIN(limit_amount) AS BIGINT) AS limit_amount, \
                        COALESCE(CAST(SUM(CASE WHEN state = 'final' THEN charged_amount ELSE 0 END) AS BIGINT), 0) AS settled_amount, \
                        COALESCE(CAST(SUM(CASE WHEN state IN ('prepared', 'dispatched') THEN bound_amount ELSE 0 END) AS BIGINT), 0) AS reserved_amount, \
                        COALESCE(CAST(SUM(CASE WHEN state = 'unknown' THEN bound_amount ELSE 0 END) AS BIGINT), 0) AS unknown_amount \
                 FROM p10_reservation_ledger \
                 WHERE owner_user_id = $1 \
                 GROUP BY pool, window_id, kind \
                 ORDER BY pool ASC, window_id ASC, kind ASC",
            )
            .bind(owner_user_id)
            .fetch_all(&mut *tx)
            .await?;

            let decision_counts: (i64, i64, i64) = sql::query_as(
                "SELECT COALESCE(CAST(SUM(CASE WHEN decision = 'admitted' THEN 1 ELSE 0 END) AS BIGINT), 0), \
                        COALESCE(CAST(SUM(CASE WHEN decision = 'denied' THEN 1 ELSE 0 END) AS BIGINT), 0), \
                        COALESCE(CAST(SUM(CASE WHEN decision = 'deferred' THEN 1 ELSE 0 END) AS BIGINT), 0) \
                 FROM p10_admission_records \
                 WHERE owner_user_id = $1",
            )
            .bind(owner_user_id)
            .fetch_one(&mut *tx)
            .await?;

            let freeze_stats: (i64, i64) = sql::query_as(
                "SELECT COALESCE(CAST(SUM(CASE WHEN state = 'frozen' THEN 1 ELSE 0 END) AS BIGINT), 0), \
                        COALESCE(CAST(SUM(CASE WHEN state = 'open' AND enforcement_enabled THEN 1 ELSE 0 END) AS BIGINT), 0) \
                 FROM p10_admission_freezes",
            )
            .fetch_one(&mut *tx)
            .await?;

            (pool_rows, decision_counts, freeze_stats)
        });

        let mut pools = Vec::with_capacity(pool_rows.len());
        let mut total_settled_usd_micros = 0_i64;
        let mut total_reserved_usd_micros = 0_i64;
        let mut total_unknown_usd_micros = 0_i64;
        let mut total_remaining_usd_micros = 0_i64;
        for row in pool_rows {
            let committed = row
                .settled_amount
                .saturating_add(row.reserved_amount)
                .saturating_add(row.unknown_amount);
            let remaining_amount = row.limit_amount.saturating_sub(committed).max(0);
            if row.kind == "usd_micros" {
                total_settled_usd_micros =
                    total_settled_usd_micros.saturating_add(row.settled_amount);
                total_reserved_usd_micros =
                    total_reserved_usd_micros.saturating_add(row.reserved_amount);
                total_unknown_usd_micros =
                    total_unknown_usd_micros.saturating_add(row.unknown_amount);
                total_remaining_usd_micros =
                    total_remaining_usd_micros.saturating_add(remaining_amount);
            }
            pools.push(P10BudgetPoolSummary {
                pool: row.pool,
                window_id: row.window_id,
                kind: row.kind,
                limit_amount: row.limit_amount,
                settled_amount: row.settled_amount,
                reserved_amount: row.reserved_amount,
                unknown_amount: row.unknown_amount,
                remaining_amount,
            });
        }

        Ok(P10OwnerAdmissionMetrics {
            owner_user_id: owner_user_id.to_owned(),
            pools,
            total_settled_usd_micros,
            total_reserved_usd_micros,
            total_unknown_usd_micros,
            total_remaining_usd_micros,
            admitted_count: decision_counts.0,
            denied_count: decision_counts.1,
            deferred_count: decision_counts.2,
            active_freezes: freeze_stats.0,
            live_cutover_enabled: freeze_stats.1 > 0,
        })
    }
}
