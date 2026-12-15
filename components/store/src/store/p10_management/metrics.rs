//! Owner-only budget & admission summary queries over `p10_reservation_ledger`,
//! `p10_admission_records`, and `p10_admission_freezes` (`req-v2a107`, `req-v2a108`).
//!
//! Each ledger row lives in exactly one disjoint state (`final`, `prepared`/`dispatched`,
//! `unknown`, `non_dispatch`), guaranteeing settled, reserved, unknown, and remaining
//! totals never double-count.

use super::types::{P10BudgetPoolSummary, P10OwnerAdmissionMetrics, valid_id};
use crate::store::{StorageBackend, Store, observed_sql as sql};
use anyhow::{Result, ensure};
use std::collections::BTreeMap;

#[derive(sqlx::FromRow)]
struct PoolSummaryRow {
    pool: String,
    window_id: String,
    kind: String,
    limit_amount: i64,
    settled_amount: i64,
    reserved_amount: i64,
    unknown_amount: i64,
    latest_ms: i64,
}

#[derive(sqlx::FromRow)]
struct DistinctEffectRow {
    settled: i64,
    reserved: i64,
    unknown: i64,
}

struct MetricsSnapshot {
    pool_rows: Vec<PoolSummaryRow>,
    distinct_usd: DistinctEffectRow,
    decision_counts: (i64, i64, i64),
    freeze_scopes: Vec<(String, String)>,
    live_cutover_count: i64,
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

fn build_pool_summaries(pool_rows: Vec<PoolSummaryRow>) -> (Vec<P10BudgetPoolSummary>, i64) {
    // Identify the single current authoritative window per (pool, kind) by
    // highest (latest_ms, window_id) so past windows never inflate headroom.
    let mut current_window: BTreeMap<(String, String), (i64, String)> = BTreeMap::new();
    for row in &pool_rows {
        let key = (row.pool.clone(), row.kind.clone());
        let candidate = (row.latest_ms, row.window_id.clone());
        match current_window.get(&key) {
            Some(existing) if *existing >= candidate => {}
            _ => {
                current_window.insert(key, candidate);
            }
        }
    }

    let mut pools = Vec::with_capacity(pool_rows.len());
    let mut tightest_usd_remaining: Option<i64> = None;
    for row in pool_rows {
        let committed = row
            .settled_amount
            .saturating_add(row.reserved_amount)
            .saturating_add(row.unknown_amount);
        let remaining_amount = row.limit_amount.saturating_sub(committed).max(0);
        let is_current = current_window
            .get(&(row.pool.clone(), row.kind.clone()))
            .is_some_and(|(_, win)| win == &row.window_id);
        if is_current && row.kind == "usd_micros" {
            tightest_usd_remaining = Some(match tightest_usd_remaining {
                Some(prev) => prev.min(remaining_amount),
                None => remaining_amount,
            });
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
            is_current_window: is_current,
        });
    }
    (pools, tightest_usd_remaining.unwrap_or(0))
}

impl Store {
    /// Compute owner-only budget and admission summary metrics in a single
    /// read-consistent snapshot across `p10_reservation_ledger`,
    /// `p10_admission_records`, and `p10_admission_freezes`.
    ///
    /// - Settled, reserved, and unknown spend are aggregated per distinct
    ///   `(operation_id, effect_id, kind)` so one effect spanning multiple
    ///   overlapping constraint pools is NEVER double-counted.
    /// - Remaining headroom is evaluated per current authoritative window per
    ///   `(pool, kind)` and combined as the tightest (minimum) remaining bound
    ///   across current applicable pools — NEVER summed across overlapping pools
    ///   or historical windows.
    pub async fn p10_owner_admission_metrics(
        &self,
        owner_user_id: &str,
    ) -> Result<P10OwnerAdmissionMetrics> {
        ensure!(valid_id(owner_user_id), "invalid_owner");
        let snap: MetricsSnapshot = read_snapshot_backend!(self, tx, {
            let pool_rows: Vec<PoolSummaryRow> = sql::query_as(
                "SELECT pool, window_id, kind, \
                        CAST(MIN(limit_amount) AS BIGINT) AS limit_amount, \
                        COALESCE(CAST(SUM(CASE WHEN state = 'final' THEN charged_amount ELSE 0 END) AS BIGINT), 0) AS settled_amount, \
                        COALESCE(CAST(SUM(CASE WHEN state IN ('prepared', 'dispatched') THEN bound_amount ELSE 0 END) AS BIGINT), 0) AS reserved_amount, \
                        COALESCE(CAST(SUM(CASE WHEN state = 'unknown' THEN bound_amount ELSE 0 END) AS BIGINT), 0) AS unknown_amount, \
                        CAST(MAX(created_at_ms) AS BIGINT) AS latest_ms \
                 FROM p10_reservation_ledger \
                 WHERE owner_user_id = $1 \
                 GROUP BY pool, window_id, kind \
                 ORDER BY pool ASC, window_id ASC, kind ASC",
            )
            .bind(owner_user_id)
            .fetch_all(&mut *tx)
            .await?;

            // Deduplicate spend by distinct (operation_id, effect_id, kind) across
            // overlapping constraint pools so multi-pool holds never double-count.
            let distinct_usd: DistinctEffectRow = sql::query_as(
                "SELECT \
                    COALESCE(CAST(SUM(eff_settled) AS BIGINT), 0) AS settled, \
                    COALESCE(CAST(SUM(eff_reserved) AS BIGINT), 0) AS reserved, \
                    COALESCE(CAST(SUM(eff_unknown) AS BIGINT), 0) AS unknown \
                 FROM ( \
                    SELECT operation_id, effect_id, kind, \
                           COALESCE(MAX(CASE WHEN state = 'final' THEN charged_amount ELSE 0 END), 0) AS eff_settled, \
                           CASE \
                             WHEN MAX(CASE WHEN state IN ('final', 'unknown') THEN 1 ELSE 0 END) = 0 \
                             THEN COALESCE(MAX(CASE WHEN state IN ('prepared', 'dispatched') THEN bound_amount ELSE 0 END), 0) \
                             ELSE 0 \
                           END AS eff_reserved, \
                           CASE \
                             WHEN MAX(CASE WHEN state = 'final' THEN 1 ELSE 0 END) = 0 \
                             THEN COALESCE(MAX(CASE WHEN state = 'unknown' THEN bound_amount ELSE 0 END), 0) \
                             ELSE 0 \
                           END AS eff_unknown \
                    FROM p10_reservation_ledger \
                    WHERE owner_user_id = $1 AND kind = 'usd_micros' \
                    GROUP BY operation_id, effect_id, kind \
                 ) dedup",
            )
            .bind(owner_user_id)
            .fetch_one(&mut *tx)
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

            let freeze_scopes: Vec<(String, String)> = sql::query_as(
                "SELECT scope, capability FROM p10_admission_freezes \
                 WHERE state = 'frozen' ORDER BY scope ASC, capability ASC",
            )
            .fetch_all(&mut *tx)
            .await?;

            let live_cutover_count: i64 = sql::query_scalar(
                "SELECT COALESCE(CAST(SUM(CASE WHEN state = 'open' AND enforcement_enabled THEN 1 ELSE 0 END) AS BIGINT), 0) \
                 FROM p10_admission_freezes",
            )
            .fetch_one(&mut *tx)
            .await?;

            MetricsSnapshot {
                pool_rows,
                distinct_usd,
                decision_counts,
                freeze_scopes,
                live_cutover_count,
            }
        });

        let (pools, tightest_remaining_usd_micros) = build_pool_summaries(snap.pool_rows);
        let active_freezes = i64::try_from(snap.freeze_scopes.len()).unwrap_or(i64::MAX);

        Ok(P10OwnerAdmissionMetrics {
            owner_user_id: owner_user_id.to_owned(),
            pools,
            total_settled_usd_micros: snap.distinct_usd.settled,
            total_reserved_usd_micros: snap.distinct_usd.reserved,
            total_unknown_usd_micros: snap.distinct_usd.unknown,
            total_remaining_usd_micros: tightest_remaining_usd_micros,
            tightest_remaining_usd_micros,
            admitted_count: snap.decision_counts.0,
            denied_count: snap.decision_counts.1,
            deferred_count: snap.decision_counts.2,
            active_freezes,
            active_freeze_scopes: snap.freeze_scopes,
            live_cutover_enabled: snap.live_cutover_count > 0,
        })
    }
}
