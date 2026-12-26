use std::collections::{BTreeMap, BTreeSet};

use cowboy::analytical_query::{MIN_WINDOW_MS, TimeRangeLimits, filter_hash};
use cowboy_plugin_sdk::EvalMetricStatistic as Statistic;
use matrix_evals_stats::{Log2Hist, laney_p_chart, xmr_chart};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::store::eval_facts::{EVAL_DAY_MS, EVAL_HOUR_MS, eval_day_start};

use super::query::{
    Aggregate, Bounds, Context, Data, Detail, Failure, Filters, MAX_DAYS, ReadQuery, Scan, Slice,
    Window, cap, estimate, families, includes, omit, params, partial, route, trim_array,
    validate_stratum,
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

pub(super) struct Metric {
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
                max_window_ms: MAX_DAYS * EVAL_DAY_MS,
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
                MAX_DAYS * EVAL_DAY_MS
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

    fn scan(&self, ctx: &Context) -> Result<Scan, Failure> {
        let metric = ctx.registry.metric(&self.id).expect("validated metric");
        let bounds = self.window.bounds();
        let mut scan = Scan::new(&self.filters)?;
        scan.metric(metric)?;
        scan.markers(Bounds::new(bounds.from_ms, bounds.to_ms.min(ctx.now)));
        if let Some(by) = &self.by {
            scan.stratum(by, &[]);
        }
        if self.includes.contains("control") && self.has_baseline(ctx.now) {
            // The days before the window, and the rest of its first and last day.
            let (baseline, days) = self.control_days();
            scan.window(baseline, EVAL_DAY_MS);
            scan.window(Bounds::new(days.from_ms, bounds.from_ms), EVAL_DAY_MS);
            scan.window(Bounds::new(bounds.to_ms, days.to_ms), EVAL_DAY_MS);
        }
        let series = self.includes.contains("series") || self.includes.contains("control");
        let step = if series {
            self.step
        } else {
            bounds.to_ms - bounds.from_ms
        };
        scan.window(bounds, step);
        Ok(scan)
    }

    fn render(self, ctx: &mut Context, data: &Data) -> Result<Value, Failure> {
        let registry = std::sync::Arc::clone(&ctx.registry);
        let metric = registry.metric(&self.id).expect("validated metric");
        let families = families(metric);
        let bounds = self.window.bounds();
        let slice = Slice {
            bounds,
            metric,
            families: &families,
        };
        let total = slice.total(data, &ctx.budget, None);
        let seed = format!("{}|{}", registry.digest, self.fingerprint());
        #[cfg(target_os = "linux")]
        if let Some((obs, _pause)) = ctx.budget.snapshot(&mut ctx.observation) {
            obs.start(metric);
            obs.input["total"] = obs.total(
                total.as_ref(),
                data.excluded(&families, bounds),
                Some(&seed),
            );
            obs.input["window"] = json!(bounds);
            obs.input["step"] = json!(self.step);
            obs.input["watermark"] = json!(ctx.complete_through_ms);
            obs.input["by"] = json!(self.by.is_some());
            if self.includes.contains("control") {
                obs.input["control"] = Value::Null;
            }
            if matches!(self.detail, Detail::Full)
                && self.includes.contains("distribution")
                && metric.declaration.statistic == Statistic::Quantile
            {
                obs.input["distribution"] =
                    json!(metric.declaration.numerator.sum.as_ref().unwrap()[0]);
            }
        }
        let summary = estimate(
            metric,
            total.as_ref(),
            data.excluded(&families, bounds),
            &mut ctx.budget,
            &seed,
        );
        let series = if self.includes.contains("series") {
            self.series(ctx, data, &slice, &seed)
        } else {
            Vec::new()
        };
        let distribution = self.distribution(
            metric,
            total
                .as_ref()
                .filter(|_| summary.summary.estimate.is_some()),
        );
        let (control, control_reason) = if !self.includes.contains("control") {
            (Value::Null, None)
        } else if !self.has_baseline(ctx.now) {
            (Value::Null, Some("short_baseline"))
        } else {
            let (baseline, days) = self.control_days();
            control(
                ctx,
                data,
                Slice {
                    bounds: days,
                    ..slice
                },
                baseline,
            )
        };
        let mut resolved = ctx.resolved(&self.window, &self.filters, self.detail, [&metric.pack]);
        resolved["metric"] = json!(self.id);
        resolved["granularity"] = json!(if self.step == EVAL_HOUR_MS {
            "hour"
        } else {
            "day"
        });
        resolved["bucket_ms"] = json!(self.step);
        resolved["by"] = json!(self.by);
        let mut body = json!({
            "schema": "matrix.evals.metric/v1", "resolved_query": resolved,
            "metric": metric, "summary": summary.summary, "series": series,
            "distribution": distribution, "control": control, "control_unavailable": control_reason,
            "release_markers": data.markers(), "omitted": {}, "budget": ctx.budget.body(),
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
        #[cfg(target_os = "linux")]
        if let Some(obs) = ctx.take_comparison() {
            obs.compare(
                &body,
                &[
                    "schema",
                    "summary",
                    "series",
                    "distribution",
                    "control",
                    "control_unavailable",
                    "budget",
                ],
            );
        }
        Ok(cap(body, self.detail, trim))
    }
}

type SeriesCells = Vec<(Option<String>, BTreeMap<i64, Aggregate>)>;

impl Metric {
    /// Whether Vela still has the days before the window. It calls an answer
    /// incomplete that needs days it has deleted.
    fn has_baseline(&self, now: i64) -> bool {
        self.control_days().0.from_ms >= now - MAX_DAYS * EVAL_DAY_MS
    }

    /// The 28 days that the control limits come from, and the days that they
    /// are for.
    fn control_days(&self) -> (Bounds, Bounds) {
        let bounds = self.window.bounds();
        let days = Bounds::new(
            eval_day_start(bounds.from_ms),
            eval_day_start(bounds.to_ms - 1) + EVAL_DAY_MS,
        );
        (days.previous(28 * EVAL_DAY_MS), days)
    }

    fn series(&self, ctx: &mut Context, data: &Data, slice: &Slice<'_>, seed: &str) -> Vec<Value> {
        let cells = slice.fold(data, &ctx.budget, self.step, self.by.is_some(), None);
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
        }
        #[cfg(target_os = "linux")]
        if let Some((obs, _pause)) = ctx.budget.snapshot(&mut ctx.observation) {
            let mut groups = Vec::new();
            if !complete {
                obs.reject();
            }
            let other = Some("other".to_string());
            for (index, (value, points)) in cells.iter().enumerate() {
                if !obs.reserve(32 + value.as_ref().map_or(0, String::len)) {
                    break;
                }
                let hash = filter_hash(if index < 8 { value } else { &other });
                let buckets = obs.buckets(
                    points.iter().map(|(&at, cell)| (at, cell)),
                    Some((seed, hash)),
                );
                groups.push(json!({"value":value,"buckets":buckets}));
            }
            obs.input["groups"] = Value::Array(groups);
        }
        if self.by.is_some() && cells.len() > 8 {
            let mut other = BTreeMap::<_, Aggregate>::new();
            for (_, points) in cells.drain(8..) {
                for (at, cell) in points {
                    other.entry(at).or_default().merge(cell);
                }
            }
            cells.push((Some("other".into()), other));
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
                            0,
                            &mut ctx.budget,
                            &format!("{seed}|{}|{at}", filter_hash(&stratum)),
                        );
                        let result = estimated.summary;
                        json!({
                            "bucket_start_ms": at, "estimate": result.estimate, "ci": result.ci,
                            "ci_unavailable": result.ci_unavailable, "n_units": result.n_units,
                            "partial": partial(at, self.step, ctx.complete_through_ms, ctx.now),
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

fn daily_cells(ctx: &Context, data: &Data, slice: &Slice<'_>) -> Option<Vec<Aggregate>> {
    let mut cells = slice
        .fold(data, &ctx.budget, EVAL_DAY_MS, false, None)?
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
    ctx: &mut Context,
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
        #[cfg(target_os = "linux")]
        if let Some((obs, _pause)) = ctx.budget.snapshot(&mut ctx.observation) {
            obs.reject();
        }
        ctx.budget.exhaust(&slice.metric.declaration.id);
        return (Value::Null, Some("budget_exhausted"));
    };
    #[cfg(target_os = "linux")]
    if let Some((obs, _pause)) = ctx.budget.snapshot(&mut ctx.observation) {
        let before = obs.buckets(baseline.buckets(EVAL_DAY_MS).zip(&previous), None);
        let after = obs.buckets(slice.bounds.buckets(EVAL_DAY_MS).zip(&current), None);
        obs.input["control"] = json!({"baseline":baseline,"previous":before,"current":after});
    }
    let previous_values: Vec<_> = previous
        .iter()
        .map(|cell| cell.point(slice.metric))
        .collect();
    if previous_values.iter().flatten().count() < 14 {
        return (Value::Null, Some("short_baseline"));
    }
    let values: Vec<_> = current
        .iter()
        .map(|cell| cell.point(slice.metric))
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
    if trim_array(body, "release_markers") {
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
    use std::sync::Arc;

    use super::*;
    use crate::server::evals::query::tests::{Turns, cache_registry, mean_registry, run_fixture};

    #[tokio::test]
    async fn evals_metric_series_reports_point_shape_and_current_bucket_partial() {
        let at = eval_day_start(chrono::Utc::now().timestamp_millis());
        let response = run_fixture::<Metric>(
            &Arc::new(cache_registry()),
            "metric=evals-cache/cache_hit_ratio&window=1d&granularity=day&by=provider",
            &[Turns { at, count: 12 }],
            0,
        )
        .await
        .unwrap();
        assert_eq!(response["schema"], "matrix.evals.metric/v1");
        assert_eq!(response["summary"]["estimate"], 0.5);
        assert_eq!(response["summary"]["n_units"], 8);
        assert_eq!(response["series"].as_array().unwrap().len(), 2);
        assert_eq!(response["series"][0]["points"][0]["partial"], true);
        assert_eq!(response["resolved_query"]["granularity"], "day");
        assert!(response["distribution"].is_null());
    }

    #[tokio::test]
    async fn evals_hourly_series_has_intervals_and_leaves_empty_hours_open() {
        let day = eval_day_start(chrono::Utc::now().timestamp_millis()) - EVAL_DAY_MS;
        let query = format!(
            "metric=evals-cache/cache_read_per_session&granularity=hour&from_ms={day}&to_ms={}",
            day + 2 * EVAL_HOUR_MS
        );
        let turns = [Turns {
            at: day + EVAL_HOUR_MS + 1,
            count: 12,
        }];
        let response = run_fixture::<Metric>(&Arc::new(mean_registry()), &query, &turns, 0)
            .await
            .unwrap();
        assert_eq!(response["summary"]["estimate"], 2.0);
        assert_eq!(response["summary"]["n_events"], 8);
        let points = response["series"][0]["points"].as_array().unwrap();
        assert_eq!(points.len(), 2);
        assert_eq!(points[0]["estimate"], Value::Null);
        assert_eq!(points[0]["ci_unavailable"], "no_exposure");
        assert_eq!(points[1]["estimate"], 2.0);
        assert!(points[1]["ci"].is_array());
    }
}
