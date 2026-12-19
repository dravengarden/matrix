use std::collections::BTreeMap;

use cowboy_plugin_sdk::{EvalMetricStatistic as Statistic, EvalMetricTerm};
use matrix_evals_stats::{
    ClusterHist, ClusterKey, ClusterSums, DiffEstimate, Estimate, Log2Hist, RatioEstimate,
    UnavailableReason, difference, histogram_quantile, mean_per_unit, proportion_estimate,
    quantile_difference_while, quantile_estimate_while, ratio_estimate,
};
use serde::Serialize;
use serde_json::Value;

use crate::store::eval_facts::Family;

use super::scan::Row;
use super::{Bounds, Budget, Data, Filters, Tier};
use crate::server::evals::registry::RegistryMetric;

const BUDGET: &str = "budget_exhausted";
const IDENTITY: &str = "session_identity_unavailable";

pub(in crate::server::evals) fn families(metric: &RegistryMetric) -> Vec<Family> {
    let terms =
        std::iter::once(&metric.declaration.numerator).chain(&metric.declaration.denominator);
    let mut values: Vec<_> = terms
        .map(|term| Family::parse(&term.family).expect("validated"))
        .collect();
    values.sort_unstable();
    values.dedup();
    values
}

#[derive(Default)]
struct Cluster {
    numerator: f64,
    denominator: f64,
    histogram: Log2Hist,
}

impl Cluster {
    fn merge(&mut self, other: Self) {
        self.numerator += other.numerator;
        self.denominator += other.denominator;
        merge_hist(&mut self.histogram, other.histogram);
    }
}

fn merge_hist(target: &mut Log2Hist, counts: impl IntoIterator<Item = (u32, u64)>) {
    for (bucket, count) in counts {
        let total = target.entry(bucket).or_default();
        *total = total.saturating_add(count);
    }
}

#[derive(Default)]
pub(in crate::server::evals) struct Aggregate {
    clusters: BTreeMap<ClusterKey, Cluster>,
    pub numerator: f64,
    pub denominator: f64,
    pub n_events: u64,
    measure_absent: u64,
    pub histogram: Log2Hist,
}

impl Aggregate {
    fn push(&mut self, stat: Statistic, row: &Row, numerator: TermValue, denominator: TermValue) {
        self.numerator += numerator.value;
        self.denominator += denominator.value;
        self.n_events = self.n_events.saturating_add(match stat {
            Statistic::Ratio | Statistic::Proportion => denominator.events,
            Statistic::MeanPerUnit | Statistic::Quantile => numerator.events,
        });
        self.measure_absent = self
            .measure_absent
            .saturating_add(numerator.missing.saturating_add(denominator.missing));
        if let Some(histogram) = numerator.histogram {
            merge_hist(
                &mut self.histogram,
                histogram.iter().map(|(&k, &v)| (k, v.max(0) as u64)),
            );
        }
        if let Some(key) = &row.cluster {
            let cluster = self.clusters.entry(key.clone()).or_default();
            cluster.numerator += numerator.value;
            cluster.denominator += match stat {
                Statistic::MeanPerUnit => f64::from(u8::from(numerator.matched)),
                _ => denominator.value,
            };
            if let Some(histogram) = numerator.histogram {
                merge_hist(
                    &mut cluster.histogram,
                    histogram.iter().map(|(&k, &v)| (k, v.max(0) as u64)),
                );
            }
        }
    }

    pub fn merge(&mut self, other: Self) {
        self.numerator += other.numerator;
        self.denominator += other.denominator;
        self.n_events = self.n_events.saturating_add(other.n_events);
        self.measure_absent = self.measure_absent.saturating_add(other.measure_absent);
        merge_hist(&mut self.histogram, other.histogram);
        for (cluster, values) in other.clusters {
            self.clusters.entry(cluster).or_default().merge(values);
        }
    }

    fn histograms(&self) -> Vec<ClusterHist> {
        self.clusters
            .iter()
            .filter(|(_, value)| eligible(Statistic::Quantile, value))
            .map(|(key, value)| ClusterHist {
                key: key.clone(),
                histogram: value.histogram.clone(),
            })
            .collect()
    }

    fn units(&self, stat: Statistic) -> impl Iterator<Item = &ClusterKey> {
        self.clusters
            .iter()
            .filter_map(move |(key, value)| eligible(stat, value).then_some(key))
    }

    pub fn shared_units(&self, other: &Self, stat: Statistic) -> usize {
        self.units(stat)
            .filter(|key| {
                other
                    .clusters
                    .get(*key)
                    .is_some_and(|cell| eligible(stat, cell))
            })
            .count()
    }

    pub fn point(&self, metric: &RegistryMetric, tier: Tier) -> Option<f64> {
        match metric.declaration.statistic {
            Statistic::Quantile => histogram_quantile(&self.histogram, quantile(metric)).estimate,
            Statistic::MeanPerUnit if tier == Tier::SessionDaily => {
                let units = self.units(Statistic::MeanPerUnit).count();
                (units > 0).then_some(self.numerator / units as f64)
            }
            Statistic::MeanPerUnit => None,
            _ => (self.denominator > 0.0).then_some(self.numerator / self.denominator),
        }
    }
}

fn eligible(stat: Statistic, value: &Cluster) -> bool {
    match stat {
        Statistic::Quantile => value.histogram.values().any(|&n| n > 0),
        _ => value.denominator > 0.0,
    }
}

#[derive(Default)]
struct TermValue<'a> {
    matched: bool,
    value: f64,
    events: u64,
    missing: u64,
    histogram: Option<&'a BTreeMap<u32, i64>>,
}

fn term_value<'a>(
    row: &'a Row,
    term: &EvalMetricTerm,
    quantile: bool,
    counted_missing: &[String],
) -> TermValue<'a> {
    let row = &row.rollup;
    if row.family.as_str() != term.family
        || !term
            .conditions
            .iter()
            .all(|(dim, values)| row.dims.get(dim).is_some_and(|v| values.contains(v)))
    {
        return TermValue::default();
    }
    let facts = row.n.max(0) as u64;
    let mut value = TermValue {
        matched: true,
        ..TermValue::default()
    };
    if let Some(count) = term.count.as_deref() {
        value.events = if count == "$facts" {
            facts
        } else {
            row.stats.get(count).map_or(0, |m| m.count.max(0) as u64)
        };
        value.value = value.events as f64;
    }
    for key in term.sum.iter().flatten() {
        let measure = row.stats.get(key);
        let count = measure.map_or(0, |m| m.count.max(0) as u64);
        value.events = value.events.saturating_add(count);
        if !counted_missing.contains(key) {
            value.missing = value.missing.saturating_add(facts.saturating_sub(count));
        }
        if let Some(measure) = measure {
            value.value += measure.sum as f64;
            if quantile {
                value.histogram = Some(&measure.histogram);
                value.events = measure
                    .histogram
                    .values()
                    .fold(0_u64, |total, &n| total.saturating_add(n.max(0) as u64));
            }
        }
    }
    value
}

pub(in crate::server::evals) fn stratum_value<'a>(dims: &'a Value, dim: &str) -> Option<&'a str> {
    let value = dims.get(dim)?;
    value
        .as_str()
        .or_else(|| value.as_bool().map(|b| if b { "true" } else { "false" }))
}

pub(in crate::server::evals) type Cells = BTreeMap<Option<String>, BTreeMap<i64, Aggregate>>;

pub(in crate::server::evals) struct Slice<'a> {
    pub tier: Tier,
    pub bounds: Bounds,
    pub metric: &'a RegistryMetric,
    pub families: &'a [Family],
    pub filters: &'a Filters,
}

impl Slice<'_> {
    pub fn fold(
        &self,
        data: &Data,
        budget: &Budget,
        step: i64,
        by: Option<&str>,
        only: Option<(&str, &str)>,
    ) -> Option<Cells> {
        if !data.covers(self.tier, self.families, self.bounds) || budget.timed_out() {
            return None;
        }
        let origins = self.metric.session_origins(&[]);
        let decl = &self.metric.declaration;
        let mut cells = Cells::new();
        for row in data.rows(self.tier, self.families, self.bounds) {
            if budget.timed_out() {
                return None;
            }
            let dims = &row.rollup.dims;
            if !dims["session_origin"]
                .as_str()
                .is_some_and(|origin| origins.contains(origin))
                || !self.filters.matches(|dim| dims[dim].as_str())
                || only.is_some_and(|(dim, value)| stratum_value(dims, dim) != Some(value))
            {
                continue;
            }
            let numerator = term_value(
                row,
                &decl.numerator,
                decl.statistic == Statistic::Quantile,
                &[],
            );
            let counted_missing = if numerator.matched {
                decl.numerator.sum.as_deref().unwrap_or(&[])
            } else {
                &[]
            };
            let denominator = decl
                .denominator
                .as_ref()
                .map_or_else(TermValue::default, |term| {
                    term_value(row, term, false, counted_missing)
                });
            if numerator.matched || denominator.matched {
                let stratum = by
                    .and_then(|dim| stratum_value(dims, dim))
                    .map(str::to_owned);
                let bucket = self.bounds.from_ms
                    + (row.rollup.bucket_start_ms - self.bounds.from_ms) / step * step;
                cells
                    .entry(stratum)
                    .or_default()
                    .entry(bucket)
                    .or_default()
                    .push(decl.statistic, row, numerator, denominator);
            }
        }
        Some(cells)
    }

    pub fn total(
        &self,
        data: &Data,
        budget: &Budget,
        only: Option<(&str, &str)>,
    ) -> Option<Aggregate> {
        self.fold(
            data,
            budget,
            (self.bounds.to_ms - self.bounds.from_ms).max(1),
            None,
            only,
        )
        .map(|mut cells| {
            cells
                .remove(&None)
                .and_then(|buckets| buckets.into_values().next())
                .unwrap_or_default()
        })
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
pub(in crate::server::evals) struct Summary {
    pub estimate: Option<f64>,
    pub ci: Option<[f64; 2]>,
    pub ci_method: Option<&'static str>,
    pub ci_unavailable: Option<&'static str>,
    pub n_units: usize,
    pub n_events: u64,
    pub excluded: Excluded,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub(in crate::server::evals) struct Excluded {
    pub no_session_identity: u64,
    pub measure_absent: u64,
}

pub(in crate::server::evals) struct Estimation {
    pub summary: Summary,
    pub ratio: Option<RatioEstimate>,
}

fn quantile(metric: &RegistryMetric) -> f64 {
    metric
        .declaration
        .quantile
        .as_ref()
        .and_then(|q| q.as_f64())
        .expect("validated quantile")
}

pub(in crate::server::evals) fn session_identity_unavailable(
    metric: &RegistryMetric,
    tier: Tier,
) -> Option<&'static str> {
    (metric.declaration.statistic == Statistic::MeanPerUnit && tier != Tier::SessionDaily)
        .then_some(IDENTITY)
}

pub(in crate::server::evals) fn estimate(
    metric: &RegistryMetric,
    aggregate: Option<&Aggregate>,
    tier: Tier,
    no_session_identity: u64,
    budget: &mut Budget,
    seed: &str,
) -> Estimation {
    let stat = metric.declaration.statistic;
    let mut summary = Summary {
        estimate: None,
        ci: None,
        ci_method: None,
        ci_unavailable: Some(BUDGET),
        n_units: 0,
        n_events: 0,
        excluded: Excluded {
            no_session_identity,
            measure_absent: 0,
        },
    };
    let Some(aggregate) = aggregate.filter(|_| !budget.timed_out()) else {
        budget.exhaust(&metric.declaration.id);
        return Estimation {
            summary,
            ratio: None,
        };
    };
    summary.n_units = aggregate.units(stat).count();
    summary.n_events = aggregate.n_events;
    summary.excluded.measure_absent = aggregate.measure_absent;
    summary.estimate = aggregate.point(metric, tier);
    let min_units = metric.declaration.min_units as usize;
    summary.ci_unavailable = session_identity_unavailable(metric, tier)
        .or_else(|| tier.ci_unavailable())
        .or_else(|| {
            if summary.estimate.is_none() {
                Some("no_exposure")
            } else if summary.n_units < min_units {
                Some("insufficient_units")
            } else {
                None
            }
        });
    if summary.ci_unavailable.is_some() {
        return Estimation {
            summary,
            ratio: None,
        };
    }
    if stat == Statistic::Quantile {
        let result = if summary.n_units < 2 || budget.charge(summary.n_units) {
            quantile_estimate_while(&aggregate.histograms(), quantile(metric), seed, || {
                !budget.timed_out()
            })
        } else {
            None
        };
        if let Some(result) = result {
            apply_estimate(&mut summary, result.summary, "cluster_bootstrap");
        } else {
            summary.estimate = None;
            summary.ci_unavailable = Some(BUDGET);
            budget.exhaust(&metric.declaration.id);
        }
        return Estimation {
            summary,
            ratio: None,
        };
    }

    let clusters: Vec<_> = aggregate
        .clusters
        .iter()
        .filter(|(_, value)| value.denominator > 0.0 || value.numerator != 0.0)
        .map(|(key, value)| ClusterSums {
            key: key.clone(),
            numerator: value.numerator,
            denominator: value.denominator,
        })
        .collect();
    let (result, method) = match stat {
        Statistic::Ratio => (ratio_estimate(&clusters), "delta"),
        Statistic::Proportion => (proportion_estimate(&clusters), "delta_logit"),
        Statistic::MeanPerUnit => (mean_per_unit(&clusters), "delta"),
        Statistic::Quantile => unreachable!(),
    };
    apply_estimate(&mut summary, result.summary, method);
    Estimation {
        summary,
        ratio: Some(result),
    }
}

fn apply_estimate(summary: &mut Summary, estimate: Estimate, method: &'static str) {
    summary.estimate = estimate.estimate;
    summary.ci = estimate.ci;
    summary.ci_method = estimate.ci.map(|_| method);
    summary.ci_unavailable = estimate.reason.map(reason);
}

fn reason(reason: UnavailableReason) -> &'static str {
    match reason {
        UnavailableReason::NoExposure => "no_exposure",
        UnavailableReason::InsufficientUnits => "insufficient_units",
        UnavailableReason::Boundary => "boundary",
        UnavailableReason::NonpositiveBaseline => "nonpositive_baseline",
        UnavailableReason::EbUnsupported => "eb_unsupported",
        UnavailableReason::DegenerateBaseline => "degenerate_baseline",
        UnavailableReason::InvalidInput => "invalid_input",
    }
}

#[derive(Clone, Copy, Serialize)]
pub(in crate::server::evals) struct Change {
    pub estimate: Option<f64>,
    pub ci: Option<[f64; 2]>,
    pub ci_unavailable: Option<&'static str>,
}

impl From<Estimate> for Change {
    fn from(estimate: Estimate) -> Self {
        Self {
            estimate: estimate.estimate,
            ci: estimate.ci,
            ci_unavailable: estimate.reason.map(reason),
        }
    }
}

fn diff(a: Summary, b: Summary) -> (Change, Change) {
    let unavailable = a.ci_unavailable.or(b.ci_unavailable);
    let pair = a.estimate.zip(b.estimate);
    let absolute = Change {
        estimate: pair.map(|(a, b)| b - a),
        ci: None,
        ci_unavailable: unavailable,
    };
    let relative = Change {
        estimate: pair
            .filter(|&(a, b)| a > 0.0 && b > 0.0)
            .map(|(a, b)| b / a - 1.0),
        ci: None,
        ci_unavailable: if pair.is_some_and(|(a, b)| a <= 0.0 || b <= 0.0) {
            Some("nonpositive_baseline")
        } else {
            unavailable
        },
    };
    (absolute, relative)
}

pub(in crate::server::evals) struct SideEstimate<'a> {
    pub totals: Option<&'a Aggregate>,
    pub estimate: &'a Estimation,
}

pub(in crate::server::evals) fn compare(
    metric: &RegistryMetric,
    a: SideEstimate<'_>,
    b: SideEstimate<'_>,
    budget: &mut Budget,
    seed: &str,
) -> (Change, Change) {
    let (a_summary, b_summary) = (a.estimate.summary, b.estimate.summary);
    let ratio_pair = a.estimate.ratio.is_some() && b.estimate.ratio.is_some();
    if !ratio_pair && (a_summary.ci.is_none() || b_summary.ci.is_none()) {
        return diff(a_summary, b_summary);
    }
    let estimate: Option<DiffEstimate> = if let (Some(a), Some(b)) =
        (&a.estimate.ratio, &b.estimate.ratio)
    {
        Some(difference(a, b))
    } else {
        let (a, b) = a
            .totals
            .zip(b.totals)
            .expect("summaries with intervals have totals");
        let units = a_summary.n_units + b_summary.n_units - a.shared_units(b, Statistic::Quantile);
        if budget.charge(units) {
            quantile_difference_while(
                &a.histograms(),
                &b.histograms(),
                quantile(metric),
                seed,
                || !budget.timed_out(),
            )
        } else {
            None
        }
    };
    if let Some(estimate) = estimate {
        (estimate.absolute.into(), estimate.relative.into())
    } else {
        budget.exhaust(&metric.declaration.id);
        let change = Change {
            estimate: None,
            ci: None,
            ci_unavailable: Some(BUDGET),
        };
        (change, change)
    }
}
