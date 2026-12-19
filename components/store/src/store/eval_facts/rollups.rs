//! Materialize closed hours and their UTC days from the ledger.

use std::collections::BTreeMap;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    EVAL_DAY_MS, EVAL_HOUR_MS, EvalLedger, Family, eval_day_start, read_ledger, write_ledger,
};
use crate::store::{Store, observed_sql as sql};

const PAGE: u16 = 500;
const PRUNE_BATCH: i64 = 5_000;

// The prefix keeps all retired contributions for a UTC day adjacent and
// enables range reads and expiry without additional schema or indexes.
fn archived_day(day: i64) -> String {
    let ordered = day.cast_unsigned() ^ (1 << 63);
    format!("rollup:{ordered:016x}:")
}

fn archived_hour(family: &str, hour: i64) -> String {
    format!(
        "{}{family}:{:02}:",
        archived_day(eval_day_start(hour)),
        hour.rem_euclid(EVAL_DAY_MS) / EVAL_HOUR_MS
    )
}

#[derive(sqlx::FromRow)]
struct RawFact {
    fact_id: String,
    observed_at_ms: i64,
    #[sqlx(flatten)]
    input: RollupInput,
}

#[derive(sqlx::FromRow)]
pub(super) struct RollupInput {
    provider: Option<String>,
    model: Option<String>,
    account_id: Option<String>,
    machine_id: Option<String>,
    execution_mode: Option<String>,
    session_origin: Option<String>,
    dims: String,
    measures: String,
}

impl RollupInput {
    pub(super) fn group(&self, family: Family) -> Result<String> {
        let dims: BTreeMap<String, Value> = serde_json::from_str(&self.dims)?;
        let mut group = json!({
            "provider": self.provider,
            "model": self.model,
            "account_id": self.account_id,
            "machine_id": self.machine_id,
            "execution_mode": self.execution_mode,
            "session_origin": self.session_origin,
        });
        for &name in family.spec().rollup_dims {
            group[name] = dims.get(name).cloned().unwrap_or(Value::Null);
        }
        super::canonical_json(group)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct EvalRollupMeasure {
    pub count: i64,
    pub sum: i128,
    pub sumsq: i128,
    pub min: i64,
    pub max: i64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub histogram: BTreeMap<u32, i64>,
}

impl EvalRollupMeasure {
    fn sample(value: i64, histogram: bool) -> Self {
        let mut buckets = BTreeMap::new();
        if histogram {
            // Bucket 0 represents zero. Positive bucket b ends at 2^b - 1.
            buckets.insert(value.unsigned_abs().bit_width(), 1);
        }
        Self {
            count: 1,
            sum: i128::from(value),
            sumsq: i128::from(value).pow(2),
            min: value,
            max: value,
            histogram: buckets,
        }
    }

    fn merge(&mut self, other: Self) {
        self.count = self.count.saturating_add(other.count);
        self.sum = self.sum.saturating_add(other.sum);
        self.sumsq = self.sumsq.saturating_add(other.sumsq);
        self.min = self.min.min(other.min);
        self.max = self.max.max(other.max);
        for (bucket, count) in other.histogram {
            let total = self.histogram.entry(bucket).or_default();
            *total = total.saturating_add(count);
        }
    }
}

#[derive(Default)]
pub(super) struct Aggregate {
    pub(super) n: i64,
    pub(super) stats: BTreeMap<String, EvalRollupMeasure>,
}

impl Aggregate {
    fn merge(&mut self, n: i64, stats: impl IntoIterator<Item = (String, EvalRollupMeasure)>) {
        self.n = self.n.saturating_add(n);
        for (key, measure) in stats {
            match self.stats.entry(key) {
                std::collections::btree_map::Entry::Occupied(mut slot) => {
                    slot.get_mut().merge(measure);
                }
                std::collections::btree_map::Entry::Vacant(slot) => {
                    slot.insert(measure);
                }
            }
        }
    }

    pub(super) fn observe(&mut self, family: Family, raw: &RollupInput) -> Result<()> {
        let measures: BTreeMap<String, i64> = serde_json::from_str(&raw.measures)?;
        self.merge(
            1,
            measures.into_iter().map(|(key, value)| {
                let histogram = family.spec().histogram_measures.contains(&key.as_str());
                (key, EvalRollupMeasure::sample(value, histogram))
            }),
        );
        Ok(())
    }
}

type Groups = BTreeMap<String, Aggregate>;

macro_rules! replace_bucket {
    ($tx:ident, $table:literal, $family:expr, $at:expr, $groups:expr) => {{
        sql::query(concat!(
            "DELETE FROM ",
            $table,
            " WHERE family = $1 AND bucket_start_ms = $2"
        ))
        .bind($family)
        .bind($at)
        .execute(&mut *$tx)
        .await?;
        for (key, group) in $groups {
            sql::query(concat!(
                "INSERT INTO ",
                $table,
                " (family, bucket_start_ms, dims_key, dims, n, stats)
                VALUES ($1, $2, $3, $4, $5, $6)"
            ))
            .bind($family)
            .bind($at)
            .bind(crate::digest::hex_sha256(key.as_bytes()))
            .bind(key)
            .bind(group.n)
            .bind(serde_json::to_string(&group.stats)?)
            .execute(&mut *$tx)
            .await?;
        }
    }};
}

macro_rules! fold_hour {
    ($tx:ident, $family:expr, $hour:expr) => {{
        let mut groups = Groups::new();
        let mut after = ($hour, String::new());
        loop {
            let facts: Vec<RawFact> = sql::query_as(
                "SELECT fact_id, observed_at_ms, provider, model, account_id, machine_id, execution_mode,
                        session_origin, dims, measures
                 FROM eval_facts WHERE family = $1 AND observed_at_ms >= $2 AND observed_at_ms < $3
                   AND (observed_at_ms, fact_id) > ($4, $5)
                 ORDER BY observed_at_ms, fact_id LIMIT $6",
            )
            .bind($family.as_str()).bind($hour).bind($hour + EVAL_HOUR_MS)
            .bind(after.0).bind(&after.1).bind(i64::from(PAGE)).fetch_all(&mut *$tx).await?;
            for fact in &facts {
                groups.entry(fact.input.group($family)?).or_default().observe($family, &fact.input)?;
            }
            let Some(last) = facts.last().filter(|_| facts.len() == usize::from(PAGE)) else {
                break;
            };
            after = (last.observed_at_ms, last.fact_id.clone());
        }
        groups
    }};
}

type ArchiveRow = (String, i64, String);

macro_rules! merge_archived_hours {
    ($tx:ident, $family:expr, $day:expr, $groups:expr) => {{
        let prefix = format!("{}{}:", archived_day($day), $family);
        let end = format!("{prefix}g");
        let mut after = prefix;
        loop {
            let rows: Vec<(String, String)> = sql::query_as(
                "SELECT key, value FROM eval_meta WHERE key > $1 AND key < $2 ORDER BY key LIMIT $3",
            )
            .bind(&after).bind(&end).bind(i64::from(PAGE)).fetch_all(&mut *$tx).await?;
            let done = rows.len() != usize::from(PAGE);
            for (key, value) in rows {
                let (dims, n, stats): ArchiveRow = serde_json::from_str(&value)?;
                $groups.entry(dims).or_default().merge(n, serde_json::from_str::<BTreeMap<_, _>>(&stats)?);
                after = key;
            }
            if done {
                break;
            }
        }
    }};
}

macro_rules! fold_day {
    ($tx:ident, $family:expr, $day:expr) => {{
        let mut groups = Groups::new();
        let mut after = ($day, String::new());
        loop {
            let rows: Vec<(i64, String, String, i64, String)> = sql::query_as(
                "SELECT bucket_start_ms, dims_key, dims, n, stats FROM eval_rollups_hourly
                 WHERE family = $1 AND bucket_start_ms >= $2 AND bucket_start_ms < $3
                   AND (bucket_start_ms, dims_key) > ($4, $5)
                 ORDER BY bucket_start_ms, dims_key LIMIT $6",
            )
            .bind($family)
            .bind($day)
            .bind($day + EVAL_DAY_MS)
            .bind(after.0)
            .bind(&after.1)
            .bind(i64::from(PAGE))
            .fetch_all(&mut *$tx)
            .await?;
            let done = rows.len() != usize::from(PAGE);
            for (hour, key, dims, n, stats) in rows {
                groups
                    .entry(dims)
                    .or_default()
                    .merge(n, serde_json::from_str::<BTreeMap<_, _>>(&stats)?);
                after = (hour, key);
            }
            if done {
                break;
            }
        }
        merge_archived_hours!($tx, $family, $day, groups);
        groups
    }};
}

impl Store {
    pub async fn eval_dirty_hours(&self, before_ms: i64) -> Result<Vec<(Family, i64)>> {
        let rows: Vec<(String, i64)> =
            read_ledger!(self.eval_ledger()?, |pool| {
                sql::query_as(
                "SELECT family, bucket_start_ms FROM eval_rollup_dirty WHERE bucket_start_ms < $1
                 ORDER BY bucket_start_ms, family LIMIT $2",
            )
            .bind(before_ms).bind(i64::from(PAGE)).fetch_all(pool).await
            })?;
        rows.into_iter()
            .map(|(family, hour)| {
                Ok((
                    Family::parse(&family)
                        .ok_or_else(|| anyhow::anyhow!("unknown rollup family"))?,
                    hour,
                ))
            })
            .collect()
    }

    /// Clear the dirty entry and publish both grains atomically. Producers
    /// take the same row lock when marking an hour. An overlapping insert
    /// either commits before the fold or marks the hour again after it.
    pub async fn recompute_eval_hour(
        &self,
        family: Family,
        hour: i64,
        raw_cutoff: i64,
    ) -> Result<()> {
        if !self.evals_mode().enabled() {
            return Ok(());
        }
        write_ledger!(self, |tx| {
            let name = family.as_str();
            let claimed = sql::query(
                "DELETE FROM eval_rollup_dirty WHERE family = $1 AND bucket_start_ms = $2",
            )
            .bind(name)
            .bind(hour)
            .execute(&mut *tx)
            .await?
            .rows_affected();
            if claimed != 0 && hour >= raw_cutoff {
                ensure!(hour.rem_euclid(EVAL_HOUR_MS) == 0, "misaligned eval hour");
                let hourly = fold_hour!(tx, family, hour);
                replace_bucket!(tx, "eval_rollups_hourly", name, hour, hourly);
                let archive = archived_hour(name, hour);
                sql::query("DELETE FROM eval_meta WHERE key >= $1 AND key < $2")
                    .bind(&archive)
                    .bind(format!("{archive}g"))
                    .execute(&mut *tx)
                    .await?;
                let day = eval_day_start(hour);
                let daily = fold_day!(tx, name, day);
                replace_bucket!(tx, "eval_rollups_daily", name, day, daily);
            }
        });
        Ok(())
    }

    /// Retire hourly rows in a bounded batch. A day that still accepts raw
    /// corrections needs its retired hourly contributions to rebuild its
    /// totals. Keep those contributions only until the whole day is sealed.
    pub async fn prune_eval_rollup_history_before(
        &self,
        hourly_cutoff: i64,
        raw_cutoff: i64,
    ) -> Result<u64> {
        if !self.evals_mode().enabled() {
            return Ok(0);
        }
        let first_mutable_day = eval_day_start(raw_cutoff);
        let floor = archived_day(first_mutable_day);
        Ok(write_ledger!(self, |tx| {
            let archives = sql::query(
                "DELETE FROM eval_meta WHERE key IN (
                    SELECT key FROM eval_meta WHERE key >= 'rollup:' AND key < $1 ORDER BY key LIMIT $2
                )",
            )
            .bind(&floor).bind(PRUNE_BATCH).execute(&mut *tx).await?.rows_affected();
            let rows: Vec<(String, i64, String, String, i64, String)> = sql::query_as(
                "DELETE FROM eval_rollups_hourly WHERE (family, bucket_start_ms, dims_key) IN (
                    SELECT family, bucket_start_ms, dims_key FROM eval_rollups_hourly WHERE bucket_start_ms < $1
                    ORDER BY bucket_start_ms, family, dims_key LIMIT $2
                ) RETURNING family, bucket_start_ms, dims_key, dims, n, stats",
            )
            .bind(hourly_cutoff).bind(PRUNE_BATCH).fetch_all(&mut *tx).await?;
            let deleted = rows.len() as u64;
            for (family, hour, key, dims, n, stats) in rows {
                if eval_day_start(hour) >= first_mutable_day {
                    sql::query(
                        "INSERT INTO eval_meta (key, value) VALUES ($1, $2)
                                ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                    )
                    .bind(format!("{}{key}", archived_hour(&family, hour)))
                    .bind(serde_json::to_string(&(dims, n, stats))?)
                    .execute(&mut *tx)
                    .await?;
                }
            }
            archives.max(deleted)
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::eval_facts::{
        EvalFact, EvalLane, EvalsMode,
        tests::{fixture, postgres_url},
    };

    async fn rows(store: &Store, query: &str) -> Vec<(i64, i64, String)> {
        read_ledger!(store.eval_ledger().unwrap(), |pool| {
            sql::query_as(query).fetch_all(pool).await
        })
        .unwrap()
    }

    async fn rollup_contract(store: &Store) {
        store.set_evals_mode(EvalsMode::Monitor);
        let family = Family::Turn;
        let first_hour = EVAL_DAY_MS;
        let second_hour = first_hour + EVAL_HOUR_MS;
        let closed_before = second_hour + EVAL_HOUR_MS;
        let fact = |key, at, duration| {
            let mut fact = EvalFact::new(family, EvalLane::Projector, at, &(key,)).unwrap();
            fact.measures.insert("duration_ms".into(), duration);
            fact
        };
        store
            .insert_eval_facts(&[
                fact("early", first_hour, 3),
                fact("later", second_hour, 4),
                fact("open", closed_before, 16),
            ])
            .await
            .unwrap();
        assert_eq!(
            store.eval_dirty_hours(closed_before).await.unwrap(),
            [(family, first_hour), (family, second_hour)]
        );
        for hour in [first_hour, second_hour] {
            store
                .recompute_eval_hour(family, hour, first_hour)
                .await
                .unwrap();
        }
        assert!(
            store
                .eval_dirty_hours(closed_before)
                .await
                .unwrap()
                .is_empty()
        );
        let hourly =
            "SELECT bucket_start_ms, n, stats FROM eval_rollups_hourly ORDER BY bucket_start_ms";
        let daily =
            "SELECT bucket_start_ms, n, stats FROM eval_rollups_daily ORDER BY bucket_start_ms";
        let original = rows(store, hourly).await;
        store
            .mark_eval_rollup_dirty(family, first_hour)
            .await
            .unwrap();
        store
            .recompute_eval_hour(family, first_hour, first_hour)
            .await
            .unwrap();
        assert_eq!(original, rows(store, hourly).await);
        assert_eq!(
            store
                .prune_eval_facts_before(family, second_hour)
                .await
                .unwrap(),
            1
        );

        assert_eq!(
            store
                .prune_eval_rollup_history_before(second_hour, second_hour)
                .await
                .unwrap(),
            1
        );
        store
            .insert_eval_facts(&[fact("late", second_hour, 8)])
            .await
            .unwrap();
        store
            .recompute_eval_hour(family, second_hour, second_hour)
            .await
            .unwrap();
        let actual = rows(store, daily).await;
        assert_eq!(actual.len(), 1);
        assert_eq!((actual[0].0, actual[0].1), (first_hour, 3));
        let stats: Value = serde_json::from_str(&actual[0].2).unwrap();
        assert_eq!(
            stats,
            json!({"duration_ms": {
                "count": 3, "sum": 15, "sumsq": 89, "min": 3, "max": 8,
                "histogram": {"2": 1, "3": 1, "4": 1},
            }})
        );
        assert_eq!(
            store
                .prune_eval_rollup_history_before(second_hour, first_hour + EVAL_DAY_MS)
                .await
                .unwrap(),
            1
        );
        assert_eq!(rows(store, hourly).await[0].0, second_hour);
        assert_eq!(actual, rows(store, daily).await);
    }

    #[tokio::test]
    async fn sqlite_eval_rollup_contract() {
        let (_dir, store) = fixture("sqlite::memory:").await;
        rollup_contract(&store).await;
    }

    #[tokio::test]
    #[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
    async fn postgres_eval_rollup_contract() {
        let (_dir, store) = fixture(&postgres_url()).await;
        rollup_contract(&store).await;
    }
}
