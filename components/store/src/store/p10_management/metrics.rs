//! Owner-only budget & admission summary queries over `p10_reservation_ledger`,
//! `p10_admission_records`, and `p10_admission_freezes` (`req-v2a107`, `req-v2a108`).
//!
//! Each ledger row lives in exactly one disjoint state (`final`, `prepared`/`dispatched`,
//! `unknown`, `non_dispatch`), guaranteeing settled, reserved, unknown, and remaining
//! totals never double-count.

use super::types::{P10BudgetPoolSummary, P10OwnerAdmissionMetrics, valid_id};
use crate::store::{StorageBackend, Store, observed_sql as sql};
use anyhow::{Result, ensure};
use chrono::DateTime;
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
    budget_pref: Option<String>,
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

struct UtcWindows {
    hour: String,
    day: String,
    month: String,
    year: String,
}

impl UtcWindows {
    fn at(now_ms: i64) -> Option<Self> {
        let dt = DateTime::from_timestamp_millis(now_ms)?;
        Some(Self {
            hour: dt.format("%Y-%m-%dT%H").to_string(),
            day: dt.format("%Y-%m-%d").to_string(),
            month: dt.format("%Y-%m").to_string(),
            year: dt.format("%Y").to_string(),
        })
    }

    fn matches(&self, window_id: &str) -> bool {
        window_id == self.day
            || window_id == self.month
            || window_id == self.hour
            || window_id.strip_prefix("day:") == Some(self.day.as_str())
            || window_id.strip_prefix("utc_day:") == Some(self.day.as_str())
            || window_id.strip_prefix("month:") == Some(self.month.as_str())
            || window_id.strip_prefix("utc_month:") == Some(self.month.as_str())
            || window_id.strip_prefix("hour:") == Some(self.hour.as_str())
            || window_id.strip_prefix("utc_hour:") == Some(self.hour.as_str())
            || window_id.strip_prefix("year:") == Some(self.year.as_str())
    }
}

fn configured_active_windows(
    raw: Option<&str>,
    utc: Option<&UtcWindows>,
    now_ms: i64,
) -> BTreeMap<(String, String, String), i64> {
    let mut out = BTreeMap::new();
    let Some(raw) = raw else {
        return out;
    };
    let val: serde_json::Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(error) => {
            tracing::warn!(%error, "ignoring malformed p10_budgets preference");
            return out;
        }
    };
    let root = val.get("values").unwrap_or(&val);
    let Some(entries) = root.get("windows").and_then(serde_json::Value::as_array) else {
        return out;
    };
    for entry in entries {
        let Some(pool) = entry.get("pool").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let kind = entry
            .get("kind")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("usd_micros");
        let Some(limit_amount) = entry
            .get("limit_amount")
            .and_then(serde_json::Value::as_i64)
            .filter(|v| *v >= 0)
        else {
            continue;
        };
        if let Some(exp) = entry
            .get("expires_at_ms")
            .and_then(serde_json::Value::as_i64)
            && now_ms >= exp
        {
            continue;
        }
        let window_id = match entry.get("cadence").and_then(serde_json::Value::as_str) {
            Some("utc_day") => utc.map(|u| u.day.clone()),
            Some("utc_month") => utc.map(|u| u.month.clone()),
            Some("utc_hour") => utc.map(|u| u.hour.clone()),
            Some("utc_year") => utc.map(|u| format!("year:{}", u.year)),
            _ => entry
                .get("window_id")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
        };
        let Some(window_id) = window_id.filter(|w| !w.is_empty()) else {
            continue;
        };
        let key = (pool.to_owned(), window_id, kind.to_owned());
        out.entry(key)
            .and_modify(|existing: &mut i64| *existing = (*existing).min(limit_amount))
            .or_insert(limit_amount);
    }
    out
}

fn build_pool_summaries(
    pool_rows: Vec<PoolSummaryRow>,
    budget_pref: Option<&str>,
    now_ms: i64,
) -> (Vec<P10BudgetPoolSummary>, Option<i64>) {
    let utc = UtcWindows::at(now_ms);
    let configured = configured_active_windows(budget_pref, utc.as_ref(), now_ms);

    let mut by_key: BTreeMap<(String, String, String), P10BudgetPoolSummary> = BTreeMap::new();
    for ((pool, window_id, kind), limit_amount) in &configured {
        by_key.insert(
            (pool.clone(), window_id.clone(), kind.clone()),
            P10BudgetPoolSummary {
                pool: pool.clone(),
                window_id: window_id.clone(),
                kind: kind.clone(),
                limit_amount: *limit_amount,
                settled_amount: 0,
                reserved_amount: 0,
                unknown_amount: 0,
                remaining_amount: *limit_amount,
                is_current_window: true,
            },
        );
    }

    for row in pool_rows {
        let key = (row.pool.clone(), row.window_id.clone(), row.kind.clone());
        let configured_limit = configured.get(&key).copied();
        let is_current =
            configured_limit.is_some() || utc.as_ref().is_some_and(|u| u.matches(&row.window_id));
        let limit_amount = match configured_limit {
            Some(cfg) => row.limit_amount.min(cfg),
            None => row.limit_amount,
        };
        let committed = row
            .settled_amount
            .saturating_add(row.reserved_amount)
            .saturating_add(row.unknown_amount);
        let remaining_amount = limit_amount.saturating_sub(committed).max(0);
        by_key.insert(
            key,
            P10BudgetPoolSummary {
                pool: row.pool,
                window_id: row.window_id,
                kind: row.kind,
                limit_amount,
                settled_amount: row.settled_amount,
                reserved_amount: row.reserved_amount,
                unknown_amount: row.unknown_amount,
                remaining_amount,
                is_current_window: is_current,
            },
        );
    }

    let mut tightest_usd_remaining: Option<i64> = None;
    let pools: Vec<P10BudgetPoolSummary> = by_key.into_values().collect();
    for summary in &pools {
        if summary.is_current_window && summary.kind == "usd_micros" {
            tightest_usd_remaining = Some(match tightest_usd_remaining {
                Some(prev) => prev.min(summary.remaining_amount),
                None => summary.remaining_amount,
            });
        }
    }
    (pools, tightest_usd_remaining)
}

impl Store {
    /// Load active admission freeze `(scope, capability)` pairs without
    /// touching any owner-only budget/spend metrics (`req-v2a106`).
    pub async fn p10_list_active_freeze_scopes(&self) -> Result<Vec<(String, String)>> {
        let q = "SELECT scope, capability FROM p10_admission_freezes \
                 WHERE state = 'frozen' ORDER BY scope ASC, capability ASC";
        match &self.backend {
            StorageBackend::Postgres(db) => Ok(sql::query_as(q).fetch_all(&db.pool).await?),
            StorageBackend::Sqlite(db) => Ok(sql::query_as(q).fetch_all(&db.pool).await?),
        }
    }

    /// Compute owner-only budget and admission summary metrics at the current
    /// wall-clock UTC timestamp.
    pub async fn p10_owner_admission_metrics(
        &self,
        owner_user_id: &str,
    ) -> Result<P10OwnerAdmissionMetrics> {
        self.p10_owner_admission_metrics_at(owner_user_id, chrono::Utc::now().timestamp_millis())
            .await
    }

    /// Compute owner-only budget and admission summary metrics at an explicit
    /// UTC timestamp `now_ms` in a single read-consistent snapshot across
    /// `p10_reservation_ledger`, `p10_admission_records`, `p10_admission_freezes`,
    /// and authoritative `p10_budgets` preferences.
    ///
    /// - Settled, reserved, and unknown spend are aggregated per distinct
    ///   `(operation_id, effect_id, kind)` so one effect spanning multiple
    ///   overlapping constraint pools is NEVER double-counted.
    /// - Current authoritative windows are derived strictly from `now_ms`
    ///   (UTC day/month/hour) and configured active `p10_budgets` windows —
    ///   expired/historical ledger rows are NEVER promoted to current after
    ///   rollover. When no authoritative current window exists, remaining
    ///   headroom is reported as `None` (unknown) rather than `0` / exhausted.
    pub async fn p10_owner_admission_metrics_at(
        &self,
        owner_user_id: &str,
        now_ms: i64,
    ) -> Result<P10OwnerAdmissionMetrics> {
        ensure!(valid_id(owner_user_id), "invalid_owner");
        let snap: MetricsSnapshot = read_snapshot_backend!(self, tx, {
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

            let budget_pref: Option<String> = sql::query_scalar(
                "SELECT value FROM user_preferences \
                 WHERE owner_user_id = $1 AND scope = 'p10_budgets'",
            )
            .bind(owner_user_id)
            .fetch_optional(&mut *tx)
            .await?;

            MetricsSnapshot {
                pool_rows,
                distinct_usd,
                decision_counts,
                freeze_scopes,
                live_cutover_count,
                budget_pref,
            }
        });

        let (pools, tightest_remaining_usd_micros) =
            build_pool_summaries(snap.pool_rows, snap.budget_pref.as_deref(), now_ms);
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
