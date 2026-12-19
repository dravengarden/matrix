use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use tokio::time::{Instant, timeout_at};

use crate::server::Store;
use crate::store::eval_facts::{
    EVAL_ROLLUP_PAGE_SIZE, EvalRollupGrain, EvalRollupPage, EvalRollupRow,
    EvalSessionRollupCoverage, EvalSessionRollupDay, Family,
};

use super::{Bounds, Failure, POINT_LIMIT, ReadSnapshot};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::server::evals) enum Tier {
    SessionDaily,
    Hourly,
    Daily,
}

impl Tier {
    pub fn name(self) -> &'static str {
        match self {
            Self::SessionDaily => "session_daily",
            Self::Hourly => "hourly",
            Self::Daily => "daily",
        }
    }

    pub fn ci_unavailable(self) -> Option<&'static str> {
        match self {
            Self::SessionDaily => None,
            Self::Hourly => Some("hourly_tier"),
            Self::Daily => Some("session_tier_not_covered"),
        }
    }
}

pub(in crate::server::evals) struct Budget {
    deadline: Instant,
    points: usize,
    exhausted: BTreeSet<String>,
}

impl Budget {
    pub fn new(deadline: Instant) -> Self {
        Self {
            deadline,
            points: 0,
            exhausted: BTreeSet::new(),
        }
    }

    pub fn deadline(&self) -> Instant {
        self.deadline
    }

    pub fn timed_out(&self) -> bool {
        Instant::now() >= self.deadline
    }

    pub fn remaining(&self) -> usize {
        if self.timed_out() {
            0
        } else {
            POINT_LIMIT.saturating_sub(self.points)
        }
    }

    pub fn charge(&mut self, points: usize) -> bool {
        if points > self.remaining() || self.timed_out() {
            return false;
        }
        self.points += points;
        true
    }

    pub fn account_rows(&mut self, rows: usize) {
        // Decoding may finish just after the deadline. The work still counts.
        self.points += rows;
    }

    pub fn exhaust(&mut self, metric: &str) {
        self.exhausted.insert(metric.to_owned());
    }

    pub fn body(&self) -> serde_json::Value {
        serde_json::json!({"points": self.points, "exhausted": self.exhausted})
    }
}

#[derive(Default)]
pub(in crate::server::evals) struct Coverage {
    ranges: Vec<EvalSessionRollupCoverage>,
    days: Vec<EvalSessionRollupDay>,
    projector_updates: BTreeMap<String, i64>,
    pub expired: bool,
}

impl Coverage {
    pub async fn read(
        store: &Store,
        snapshot: &mut ReadSnapshot,
        families: &[Family],
        days: Bounds,
    ) -> Result<Self, Failure> {
        let result = timeout_at(snapshot.deadline, async {
            let ledger = &mut snapshot.ledger;
            let ranges = store.eval_session_rollup_coverage(ledger, families).await?;
            let days = store
                .eval_session_rollup_days(ledger, families, days.from_ms, days.to_ms)
                .await?;
            let projector_updates = store.eval_projector_updates(ledger).await?;
            anyhow::Ok(Self {
                ranges,
                days,
                projector_updates,
                expired: false,
            })
        })
        .await;
        match result {
            Ok(result) => result.map_err(Failure::storage),
            Err(_) => Ok(Self {
                expired: true,
                ..Self::default()
            }),
        }
    }

    pub fn covers(&self, families: &[Family], bounds: Bounds) -> bool {
        !self.expired
            && (1..=365).contains(&bounds.days())
            && families.iter().all(|family| {
                self.ranges.iter().any(|range| {
                    range.family == *family
                        && range.from_day_ms <= bounds.from_ms
                        && range.to_day_ms >= bounds.to_ms
                })
            })
    }

    pub fn tier(&self, families: &[Family], bounds: Bounds) -> Tier {
        if self.covers(families, bounds) {
            Tier::SessionDaily
        } else {
            Tier::Daily
        }
    }

    pub fn excluded(&self, families: &[Family], bounds: Bounds) -> u64 {
        self.days
            .iter()
            .filter(|day| {
                families.contains(&day.family)
                    && (bounds.from_ms..bounds.to_ms).contains(&day.day_start_ms)
            })
            .fold(0_u64, |total, day| {
                total.saturating_add(day.excluded_facts.max(0) as u64)
            })
    }

    pub fn covered(&self, families: &[Family]) -> Vec<&EvalSessionRollupCoverage> {
        self.ranges
            .iter()
            .filter(|range| families.contains(&range.family))
            .collect()
    }

    pub fn projector_lag_ms(&self, families: &[Family], now: i64) -> Option<i64> {
        families
            .iter()
            .filter_map(|family| self.projector_updates.get(family.as_str()))
            .map(|at| now.saturating_sub(*at).max(0))
            .max()
    }
}

/// Plans each family/tier interval once. Separate comparison windows do not
/// make the reader walk the gap between them.
#[derive(Default)]
pub(in crate::server::evals) struct ScanPlan(BTreeMap<(Tier, Family), Vec<Bounds>>);

impl ScanPlan {
    pub fn require(&mut self, tier: Tier, families: &[Family], bounds: Bounds) {
        if bounds.from_ms < bounds.to_ms {
            for family in families {
                self.0.entry((tier, *family)).or_default().push(bounds);
            }
        }
    }

    pub async fn read(
        self,
        store: &Store,
        snapshot: &mut ReadSnapshot,
        budget: &mut Budget,
    ) -> Result<Data, Failure> {
        let mut data = Data::default();
        for (key, bounds) in self.0 {
            let mut partitions = Vec::new();
            for bounds in merge_bounds(bounds) {
                partitions.push(load(store, snapshot, budget, key, bounds).await?);
            }
            data.0.insert(key, partitions);
        }
        Ok(data)
    }
}

fn merge_bounds(mut ranges: Vec<Bounds>) -> Vec<Bounds> {
    ranges.sort_unstable();
    let mut merged: Vec<Bounds> = Vec::new();
    for range in ranges {
        if let Some(last) = merged.last_mut()
            && range.from_ms <= last.to_ms
        {
            last.to_ms = last.to_ms.max(range.to_ms);
        } else {
            merged.push(range);
        }
    }
    merged
}

pub(in crate::server::evals) struct Row {
    pub rollup: EvalRollupRow,
    pub cluster: Option<cowboy_evals_stats::ClusterKey>,
}

struct Partition {
    bounds: Bounds,
    complete_through: i64,
    rows: Vec<Row>,
}

#[derive(Default)]
pub(in crate::server::evals) struct Data(BTreeMap<(Tier, Family), Vec<Partition>>);

impl Data {
    pub fn covers(&self, tier: Tier, families: &[Family], bounds: Bounds) -> bool {
        bounds.from_ms >= bounds.to_ms
            || families.iter().all(|family| {
                self.0.get(&(tier, *family)).is_some_and(|partitions| {
                    partitions.iter().any(|p| {
                        p.bounds.from_ms <= bounds.from_ms && p.complete_through >= bounds.to_ms
                    })
                })
            })
    }

    pub fn rows(
        &self,
        tier: Tier,
        families: &[Family],
        bounds: Bounds,
    ) -> impl Iterator<Item = &Row> {
        families
            .iter()
            .filter_map(move |family| self.0.get(&(tier, *family)))
            .flatten()
            .flat_map(move |part| {
                let from = part
                    .rows
                    .partition_point(|row| row.rollup.bucket_start_ms < bounds.from_ms);
                let to = part
                    .rows
                    .partition_point(|row| row.rollup.bucket_start_ms < bounds.to_ms);
                &part.rows[from..to]
            })
    }

    pub fn capture_drop_rate(&self, bounds: Bounds) -> Option<f64> {
        let families = [Family::LaneHealth];
        if !self.covers(Tier::Daily, &families, bounds) {
            return None;
        }
        let (emitted, dropped) = self
            .rows(Tier::Daily, &families, bounds)
            .filter(|row| row.rollup.dims["lane"] == "capture")
            .fold((0_f64, 0_f64), |(emitted, dropped), row| {
                (
                    emitted + row.rollup.stats.get("emitted").map_or(0., |m| m.sum as f64),
                    dropped + row.rollup.stats.get("dropped").map_or(0., |m| m.sum as f64),
                )
            });
        (emitted + dropped > 0.0).then_some(dropped / (emitted + dropped))
    }
}

async fn load(
    store: &Store,
    snapshot: &mut ReadSnapshot,
    budget: &mut Budget,
    (tier, family): (Tier, Family),
    bounds: Bounds,
) -> Result<Partition, Failure> {
    let mut partition = Partition {
        bounds,
        complete_through: bounds.from_ms,
        rows: Vec::new(),
    };
    let mut state = None;
    let families = [family];
    loop {
        let limit = budget.remaining().min(EVAL_ROLLUP_PAGE_SIZE);
        if limit == 0 {
            return Ok(partition);
        }
        let query = |after| EvalRollupPage {
            families: &families,
            from_ms: bounds.from_ms,
            to_ms: bounds.to_ms,
            after,
            limit,
        };
        let (rows, more) = if tier == Tier::SessionDaily {
            let Ok(result) = timeout_at(
                budget.deadline(),
                store.eval_session_rollup_page(&mut snapshot.ledger, query(state.as_ref())),
            )
            .await
            else {
                return Ok(partition);
            };
            let (rows, more) = result.map_err(Failure::storage)?;
            state = rows.last().filter(|_| more).cloned();
            (
                rows.into_iter()
                    .map(|row| Row {
                        rollup: row.rollup,
                        cluster: Some(cowboy_evals_stats::ClusterKey {
                            session_id: row.session_id,
                            session_created_at_ms: row.session_created_at_ms,
                        }),
                    })
                    .collect(),
                more,
            )
        } else {
            let grain = if tier == Tier::Daily {
                EvalRollupGrain::Daily
            } else {
                EvalRollupGrain::Hourly
            };
            let Ok(result) = timeout_at(
                budget.deadline(),
                store.eval_rollup_page(
                    &mut snapshot.ledger,
                    grain,
                    EvalRollupPage {
                        families: &families,
                        from_ms: bounds.from_ms,
                        to_ms: bounds.to_ms,
                        after: partition.rows.last().map(|row| &row.rollup),
                        limit,
                    },
                ),
            )
            .await
            else {
                return Ok(partition);
            };
            let (rows, more) = result.map_err(Failure::storage)?;
            (
                rows.into_iter()
                    .map(|rollup| Row {
                        rollup,
                        cluster: None,
                    })
                    .collect::<Vec<_>>(),
                more,
            )
        };
        budget.account_rows(rows.len());
        if let Some(last) = rows.last() {
            partition.complete_through = last.rollup.bucket_start_ms;
        }
        partition.rows.extend(rows);
        if !more {
            partition.complete_through = bounds.to_ms;
            return Ok(partition);
        }
    }
}

pub(in crate::server::evals) fn partial(at: i64, step: i64, watermark: i64, now: i64) -> bool {
    let end = at.saturating_add(step);
    end > watermark || end > now
}
