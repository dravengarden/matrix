use std::collections::{BTreeMap, BTreeSet};

use cowboy::analytical_query::{MIN_WINDOW_MS, TimeRangeLimits, filter_hash};
use cowboy_plugin_sdk::EvalMetricStatistic as Statistic;
use matrix_evals_stats::{Log2Hist, laney_p_chart, xmr_chart};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::store::eval_facts::{EVAL_DAY_MS, EVAL_HOUR_MS};

use super::query::{
    Aggregate, Bounds, Context, Data, Detail, Failure, Filters, ReadQuery, ScanPlan, Slice, Tier,
    Window, cap, estimate, families, includes, markers, omit, params, partial, plan_markers,
    raw_floor, route, trim_array, trim_covered, validate_stratum,
};
use super::registry::{MetricRegistry, RegistryMetric};

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Granularity {
    #[default]
    Auto,
    Hour,
    Day,
}

params!(metric: String, granularity: Granularity, by: Option<String>, include: Option<String>);

struct Metric {
    id: String,
    window: Window,
    step: i64,
    filters: Filters,
    by: Option<String>,
    includes: BTreeSet<String>,
    detail: Detail,
}

route!(api_evals_metric, Metric);

impl ReadQuery for Metric {
    type Params = Params;
    const NAME: &'static str = "evals.metric";

    fn prepare(raw: Params, registry: &MetricRegistry, now: i64) -> Result<Self, Failure> {
        let metric = registry.metric(&raw.metric).ok_or("unknown eval metric")?;
        if let Some(by) = &raw.by {
            validate_stratum(registry, metric, by, None)?;
        }
        let range = raw.time().resolve(
            now,
            TimeRangeLimits {
                min_window_ms: MIN_WINDOW_MS,
                max_window_ms: 3650 * EVAL_DAY_MS,
                default_window: "28d",
            },
        )?;
        let hourly = match raw.granularity {
            Granularity::Auto => range.duration_ms <= 3 * EVAL_DAY_MS,
            Granularity::Hour => true,
            Granularity::Day => false,
        };
        let step = if hourly { EVAL_HOUR_MS } else { EVAL_DAY_MS };
        let mut window = Window::align(range, step);
        window.range.bucket_ms = step;
        if window.range.duration_ms
            > if hourly {
                7 * EVAL_DAY_MS
            } else {
                3650 * EVAL_DAY_MS
            }
        {
            return Err("aligned metric window exceeds the granularity limit".into());
        }
        let include = includes(
            raw.include.as_deref(),
            &["series", "distribution", "control"],
            &["series"],
        )?;
        let filters = raw.filters()?;
        Ok(Self {
            id: raw.metric,
            window,
            step,
            filters,
            by: raw.by,
            includes: include,
            detail: raw.detail,
        })
    }

    fn window(&self) -> &Window {
        &self.window
    }

    fn fingerprint(&self) -> u64 {
        filter_hash(&(
            &self.id,
            self.window.bounds(),
            self.step,
            &self.filters,
            &self.by,
            &self.includes,
            self.detail,
        ))
    }

    fn compute<'a>(
        self,
        ctx: &'a mut Context<'_>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, Failure>> + Send + 'a>>
    {
        Box::pin(async move {
            let metric = ctx.registry.metric(&self.id).expect("validated metric");
            let families = families(metric);
            let bounds = self.window.bounds();
            let days = Bounds::new(
                crate::store::eval_facts::eval_day_start(bounds.from_ms),
                crate::store::eval_facts::eval_day_start(bounds.to_ms - 1) + EVAL_DAY_MS,
            );
            let baseline = days.previous(28 * EVAL_DAY_MS);
            let coverage_window = Bounds::new(
                if self.includes.contains("control") {
                    baseline.from_ms
                } else {
                    days.from_ms
                },
                days.to_ms,
            );
            let coverage = ctx.cover(&families, coverage_window).await?;
            let tier = if self.step == EVAL_HOUR_MS {
                Tier::Hourly
            } else {
                coverage.tier(&families, bounds)
            };
            let mut plan = ScanPlan::default();
            plan.require(tier, &families, bounds);
            plan_markers(&mut plan, bounds, raw_floor(ctx));
            let control_tier = coverage.tier(&families, Bounds::new(baseline.from_ms, days.to_ms));
            if self.includes.contains("control") {
                plan.require(
                    control_tier,
                    &families,
                    Bounds::new(baseline.from_ms, days.to_ms),
                );
            }
            let data = ctx.scan(plan).await?;
            let release_markers = markers(ctx, &data, bounds).await?;
            let slice = Slice {
                tier,
                bounds,
                metric,
                families: &families,
                filters: &self.filters,
            };
            let total = slice
                .total(&data, &ctx.budget, None)
                .filter(|_| !coverage.expired);
            let seed = format!("{}|{}", ctx.registry.digest, self.fingerprint());
            let summary = estimate(
                metric,
                total.as_ref(),
                tier,
                if tier == Tier::Hourly {
                    0
                } else {
                    coverage.excluded(&families, bounds)
                },
                &mut ctx.budget,
                &seed,
            );
            let series = if self.includes.contains("series") {
                self.series(ctx, &data, &slice, &seed)
            } else {
                Vec::new()
            };
            let distribution = self.distribution(
                metric,
                total
                    .as_ref()
                    .filter(|_| summary.summary.estimate.is_some()),
            );
            let (control, control_reason) = if self.includes.contains("control") {
                let control_slice = Slice {
                    tier: control_tier,
                    bounds: days,
                    ..slice
                };
                control(ctx, &data, control_slice, baseline)
            } else {
                (Value::Null, None)
            };
            let mut resolved = ctx.resolved(
                &self.window,
                tier.name(),
                &self.filters,
                self.detail,
                [&metric.pack],
            );
            resolved["metric"] = json!(self.id);
            resolved["granularity"] = json!(if self.step == EVAL_HOUR_MS {
                "hour"
            } else {
                "day"
            });
            resolved["bucket_ms"] = json!(self.step);
            resolved["by"] = json!(self.by);
            if tier != Tier::SessionDaily {
                resolved["covered"] = json!(coverage.covered(&families));
            }
            let mut body = json!({
                "schema": "matrix.evals.metric/v1", "resolved_query": resolved,
                "metric": metric, "summary": summary.summary, "series": series,
                "distribution": distribution, "control": control, "control_unavailable": control_reason,
                "release_markers": release_markers, "omitted": {}, "budget": ctx.budget.body(),
            });
            if matches!(self.detail, Detail::Compact)
                && self.includes.contains("distribution")
                && metric.declaration.statistic == Statistic::Quantile
                && total
                    .as_ref()
                    .is_some_and(|aggregate| !aggregate.histogram.is_empty())
            {
                omit(&mut body, "distribution", 1);
            }
            Ok(cap(body, self.detail, trim))
        })
    }
}

type SeriesCells = Vec<(Option<String>, BTreeMap<i64, Aggregate>)>;

impl Metric {
    fn series(
        &self,
        ctx: &mut Context<'_>,
        data: &Data,
        slice: &Slice<'_>,
        seed: &str,
    ) -> Vec<Value> {
        let cells = slice.fold(data, &ctx.budget, self.step, self.by.as_deref(), None);
        if cells.is_none() {
            ctx.budget.exhaust(&self.id);
        }
        let complete = cells.is_some();
        let mut cells: SeriesCells = cells.unwrap_or_default().into_iter().collect();
        if cells.is_empty() && self.by.is_none() {
            cells.push((None, BTreeMap::new()));
        }
        if self.by.is_some() {
            cells.sort_by(|(a, a_cells), (b, b_cells)| {
                event_count(b_cells)
                    .cmp(&event_count(a_cells))
                    .then_with(|| a.cmp(b))
            });
            if cells.len() > 8 {
                let mut other = BTreeMap::<_, Aggregate>::new();
                for (_, points) in cells.drain(8..) {
                    for (at, cell) in points {
                        other.entry(at).or_default().merge(cell);
                    }
                }
                cells.push((Some("other".into()), other));
            }
        }
        let empty = Aggregate::default();
        cells
            .into_iter()
            .map(|(stratum, points)| {
                let values: Vec<_> = slice
                    .bounds
                    .buckets(self.step)
                    .map(|at| {
                        let point = complete.then(|| points.get(&at).unwrap_or(&empty));
                        let estimated = estimate(
                            slice.metric,
                            point,
                            slice.tier,
                            0,
                            &mut ctx.budget,
                            &format!("{seed}|{}|{at}", filter_hash(&stratum)),
                        );
                        let result = estimated.summary;
                        json!({
                            "bucket_start_ms": at, "estimate": result.estimate, "ci": result.ci,
                            "ci_unavailable": result.ci_unavailable, "n_units": result.n_units,
                            "partial": partial(at, self.step, ctx.watermark(), ctx.now),
                        })
                    })
                    .collect();
                json!({"stratum": stratum, "points": values})
            })
            .collect()
    }

    fn distribution(&self, metric: &RegistryMetric, total: Option<&Aggregate>) -> Value {
        let Some(total) = total.filter(|_| {
            matches!(self.detail, Detail::Full)
                && self.includes.contains("distribution")
                && metric.declaration.statistic == Statistic::Quantile
        }) else {
            return Value::Null;
        };
        let (buckets, ecdf) = histogram(&total.histogram);
        json!({
            "measure": metric.declaration.numerator.sum.as_ref().unwrap()[0],
            "resolution": "log2", "buckets": buckets, "ecdf": ecdf,
        })
    }
}

fn event_count(cells: &BTreeMap<i64, Aggregate>) -> u64 {
    cells
        .values()
        .fold(0_u64, |n, cell| n.saturating_add(cell.n_events))
}

fn histogram(hist: &Log2Hist) -> (Vec<Value>, Vec<Value>) {
    let n: u128 = hist.values().map(|&count| u128::from(count)).sum();
    let mut running = 0_u128;
    let mut buckets = Vec::new();
    let mut ecdf = Vec::new();
    for (&bucket, &count) in hist {
        if count == 0 || bucket > 64 {
            continue;
        }
        let (lower, upper) = if bucket == 0 {
            (0, 0)
        } else {
            (1_u64 << (bucket - 1), ((1_u128 << bucket) - 1) as u64)
        };
        buckets.push(json!({"lower": lower, "upper": upper, "count": count}));
        running += u128::from(count);
        ecdf.push(json!({"upper": upper, "p": running as f64 / n as f64}));
    }
    (buckets, ecdf)
}

fn daily_cells(ctx: &Context<'_>, data: &Data, slice: &Slice<'_>) -> Option<Vec<Aggregate>> {
    let mut cells = slice
        .fold(data, &ctx.budget, EVAL_DAY_MS, None, None)?
        .remove(&None)
        .unwrap_or_default();
    Some(
        slice
            .bounds
            .buckets(EVAL_DAY_MS)
            .map(|at| cells.remove(&at).unwrap_or_default())
            .collect(),
    )
}

fn control(
    ctx: &mut Context<'_>,
    data: &Data,
    slice: Slice<'_>,
    baseline: Bounds,
) -> (Value, Option<&'static str>) {
    let prefix = Slice {
        bounds: baseline,
        ..slice
    };
    let Some((previous, current)) =
        daily_cells(ctx, data, &prefix).zip(daily_cells(ctx, data, &slice))
    else {
        ctx.budget.exhaust(&slice.metric.declaration.id);
        return (Value::Null, Some("budget_exhausted"));
    };
    let previous_values: Vec<_> = previous
        .iter()
        .map(|cell| cell.point(slice.metric, slice.tier))
        .collect();
    if previous_values.iter().flatten().count() < 14 {
        return (Value::Null, Some("short_baseline"));
    }
    let values: Vec<_> = current
        .iter()
        .map(|cell| cell.point(slice.metric, slice.tier))
        .collect();
    let counts = |cells: &[Aggregate]| {
        cells
            .iter()
            .map(|cell| (cell.numerator, cell.denominator))
            .collect::<Vec<_>>()
    };
    let (method, chart) = if slice.metric.declaration.statistic == Statistic::Proportion {
        (
            "laney_p",
            laney_p_chart(&counts(&previous), &counts(&current)),
        )
    } else {
        ("xmr", xmr_chart(&previous_values, &values))
    };
    let Some(control) = chart.control else {
        return (Value::Null, Some("degenerate_baseline"));
    };
    let points = slice
        .bounds
        .buckets(EVAL_DAY_MS)
        .zip(values)
        .zip(control.limits)
        .map(|((at, value), limits)| {
            let signal = value
                .zip(limits)
                .is_some_and(|(value, [lo, hi])| value < lo || value > hi);
            json!({
                "bucket_start_ms": at, "value": value,
                "lcl": limits.map(|limits| limits[0]), "ucl": limits.map(|limits| limits[1]),
                "signal": signal,
            })
        })
        .collect::<Vec<_>>();
    (
        json!({"method": method, "baseline": baseline, "center": control.center, "points": points, "observational": true}),
        None,
    )
}

fn trim(body: &mut Value) -> bool {
    if let Some(last) = body["series"]
        .as_array_mut()
        .and_then(|series| series.last_mut())
    {
        let points = last["points"].as_array_mut().unwrap();
        if !points.is_empty() {
            let removed = (points.len() / 4).max(1);
            points.truncate(points.len() - removed);
            omit(body, "series_points", removed);
            return true;
        }
        return trim_array(body, "series");
    }
    if let Some(points) = body
        .get_mut("control")
        .and_then(|c| c.get_mut("points"))
        .and_then(Value::as_array_mut)
        && !points.is_empty()
    {
        let removed = (points.len() / 4).max(1);
        points.truncate(points.len() - removed);
        omit(body, "control_points", removed);
        return true;
    }
    if body
        .get("distribution")
        .is_some_and(|value| !value.is_null())
    {
        body["distribution"] = Value::Null;
        omit(body, "distribution", 1);
        return true;
    }
    if trim_array(body, "release_markers") || trim_covered(body) {
        return true;
    }
    if body.get("metric").is_some_and(|metric| !metric.is_null()) {
        body["metric"] = Value::Null;
        omit(body, "metric", 1);
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::evals::query::tests::{cache_registry, query_fixture, run_fixture};

    #[tokio::test]
    async fn evals_metric_series_reports_point_shape_and_current_bucket_partial() {
        let fixture = query_fixture().await;
        let response = run_fixture::<Metric>(
            &fixture.state,
            &cache_registry(),
            "metric=evals-cache/cache_hit_ratio&window=1d&granularity=day&by=provider",
            0,
        )
        .await
        .unwrap();
        assert_eq!(response["schema"], "matrix.evals.metric/v1");
        assert_eq!(response["summary"]["estimate"], 0.5);
        assert_eq!(response["summary"]["n_units"], 8);
        assert_eq!(response["series"].as_array().unwrap().len(), 2);
        assert_eq!(response["series"][0]["points"][0]["partial"], true);
        assert_eq!(response["resolved_query"]["tier"], "session_daily");
        assert!(response["distribution"].is_null());
    }
    #[tokio::test]
    async fn evals_mean_hourly_series_has_null_points_with_identity_reason() {
        use crate::server::evals::query::tests::{assert_identity_unavailable, mean_fixture};

        let (fixture, registry, day) = mean_fixture().await;
        let query = format!(
            "metric=evals-cache/cache_read_per_session&granularity=hour&from_ms={day}&to_ms={}",
            day + 2 * EVAL_HOUR_MS
        );
        let response = run_fixture::<Metric>(&fixture.state, &registry, &query, 0)
            .await
            .unwrap();
        assert_eq!(response["resolved_query"]["tier"], "hourly");
        assert_identity_unavailable(&response["summary"]);
        assert_eq!(response["summary"]["n_events"], 2);
        let points = response["series"][0]["points"].as_array().unwrap();
        assert_eq!(points.len(), 2);
        for point in points {
            assert_identity_unavailable(point);
        }
    }
}
