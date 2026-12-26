use std::cmp::Ordering;

use cowboy::analytical_query::{CURSOR_ERROR, decode_cursor, encode_cursor, filter_hash};
use cowboy_plugin_sdk::{EvalMetricDirection as Direction, EvalMetricStatistic as Statistic};
use matrix_evals_stats::{binomial_design_effect, eb_beta_binomial, eb_normal};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::store::eval_facts::EVAL_DAY_MS;

use super::query::{
    Aggregate, Bounds, Context, Data, Detail, Estimation, Failure, Filters, MAX_DAYS, ReadQuery,
    Scan, Slice, Window, estimate, families, omit, params, route, validate_stratum,
};
use super::registry::MetricRegistry;

params!(metric: String, dim: String, cursor: Option<String>, limit: Option<usize>);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    scope: u64,
    filters: u64,
    registry_digest: String,
    complete_through_ms: i64,
    pinned_at_ms: i64,
    bounds: Bounds,
    after: SortKey,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SortKey {
    value: Option<String>,
    excess_share: Option<f64>,
    n_events: u64,
}

impl SortKey {
    fn order(&self, other: &Self) -> Ordering {
        match (self.excess_share, other.excess_share) {
            (Some(a), Some(b)) => b.total_cmp(&a),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        }
        .then_with(|| other.n_events.cmp(&self.n_events))
        .then_with(|| self.value.cmp(&other.value))
    }
}

pub(super) struct Drilldown {
    metric: String,
    dim: String,
    window: Window,
    filters: Filters,
    filters_hash: u64,
    cursor: Option<Cursor>,
    limit: usize,
    detail: Detail,
}

route!(api_evals_drilldown, Drilldown);

impl ReadQuery for Drilldown {
    type Params = Params;
    const NAME: &'static str = "evals.drilldown";

    fn prepare(raw: Params, registry: &MetricRegistry, now: i64) -> Result<Self, Failure> {
        let metric = registry.metric(&raw.metric).ok_or("unknown eval metric")?;
        validate_stratum(registry, metric, &raw.dim, None)?;
        let limit = raw.limit.unwrap_or(20);
        if !(1..=50).contains(&limit) {
            return Err("limit must be between 1 and 50".into());
        }
        let filters = raw.filters()?;
        let filters_hash = filter_hash(&(&raw.metric, &raw.dim, &filters, limit, raw.detail));
        let cursor: Option<Cursor> = raw
            .cursor
            .as_deref()
            .map(|raw| decode_cursor(raw, 2048))
            .transpose()?;
        let window = match &cursor {
            Some(cursor) => Window::resolve_cursor(
                raw.time(),
                now,
                "28d",
                MAX_DAYS,
                cursor.pinned_at_ms,
                cursor.bounds,
            )?,
            None => Window::resolve(raw.time(), now, "28d", MAX_DAYS, EVAL_DAY_MS)?,
        };
        if window.bounds().days() > MAX_DAYS {
            return Err("aligned drilldown window must be at most 365 days".into());
        }
        Ok(Self {
            metric: raw.metric,
            dim: raw.dim,
            window,
            filters,
            filters_hash,
            cursor,
            limit,
            detail: raw.detail,
        })
    }

    fn window(&self) -> &Window {
        &self.window
    }

    fn fingerprint(&self) -> u64 {
        filter_hash(&(self.filters_hash, self.window.bounds(), &self.cursor))
    }

    fn scan(&self, ctx: &Context) -> Result<Scan, Failure> {
        if self.cursor.as_ref().is_some_and(|cursor| {
            cursor.scope != ctx.scope
                || cursor.registry_digest != ctx.registry.digest
                || cursor.complete_through_ms != ctx.complete_through_ms
                || cursor.filters != self.filters_hash
        }) {
            return Err(CURSOR_ERROR.into());
        }
        let metric = ctx.registry.metric(&self.metric).expect("validated metric");
        let bounds = self.window.bounds();
        let mut scan = Scan::new(&self.filters)?;
        scan.metric(metric)?;
        scan.stratum(&self.dim, &[]);
        scan.window(bounds, bounds.to_ms - bounds.from_ms);
        Ok(scan)
    }

    fn render(self, ctx: &mut Context, data: &Data) -> Result<Value, Failure> {
        let registry = std::sync::Arc::clone(&ctx.registry);
        let metric = registry.metric(&self.metric).expect("validated metric");
        let bounds = self.window.bounds();
        let slice = Slice {
            bounds,
            metric,
            families: &families(metric),
        };
        let step = (bounds.to_ms - bounds.from_ms).max(1);
        let mut rows = if let Some(cells) = slice.fold(data, &ctx.budget, step, true, None) {
            let cells = cells
                .into_iter()
                .map(|(key, cells)| (key, cells.into_values().next().unwrap()));
            breakdown(ctx, &self, cells.collect())
        } else {
            ctx.budget.exhaust(&self.metric);
            #[cfg(target_os = "linux")]
            if let Some(obs) = ctx.take_comparison() {
                obs.unavailable("missing_groups");
            }
            Vec::new()
        };
        if let Some(cursor) = &self.cursor {
            rows.retain(|row| row.0.order(&cursor.after).is_gt());
        }
        let mut resolved = ctx.resolved(&self.window, &self.filters, self.detail, [&metric.pack]);
        resolved["metric"] = json!(self.metric);
        resolved["dim"] = json!(self.dim);
        let body = json!({
            "schema": "matrix.evals.drilldown/v1", "resolved_query": resolved,
            "budget": ctx.budget.body(), "omitted": {},
        });
        Ok(self.page(ctx, body, rows))
    }
}

fn excesses(
    statistic: Statistic,
    direction: Direction,
    cells: &[(Option<String>, Aggregate)],
) -> Vec<Option<f64>> {
    if !matches!(statistic, Statistic::Ratio | Statistic::Proportion)
        || direction == Direction::Neutral
    {
        return vec![None; cells.len()];
    }
    let numerator: f64 = cells.iter().map(|(_, cell)| cell.numerator).sum();
    let denominator: f64 = cells.iter().map(|(_, cell)| cell.denominator).sum();
    if denominator <= 0.0 {
        return vec![None; cells.len()];
    }
    let expected = numerator / denominator;
    let sign = if direction == Direction::LowerIsBetter {
        1.0
    } else {
        -1.0
    };
    let excess: Vec<_> = cells
        .iter()
        .map(|(_, cell)| ((cell.numerator - expected * cell.denominator) * sign).max(0.0))
        .collect();
    let total: f64 = excess.iter().sum();
    excess
        .into_iter()
        .map(|value| (total > 0.0).then_some(value / total))
        .collect()
}

fn shrink(
    statistic: Statistic,
    cells: &[(Option<String>, Aggregate)],
    estimates: &[Estimation],
) -> Vec<Option<f64>> {
    let result = match statistic {
        Statistic::Proportion => {
            eb_beta_binomial(
                &cells
                    .iter()
                    .zip(estimates)
                    .map(|((_, cell), estimate)| {
                        let variance = estimate
                            .ratio
                            .as_ref()
                            .and_then(|ratio| ratio.standard_error)
                            .map(|se| se.powi(2))
                            .unwrap_or(f64::NAN);
                        let trials = if estimate.ratio.is_some() {
                            cell.denominator
                        } else {
                            0.0
                        };
                        (
                            cell.numerator,
                            trials,
                            binomial_design_effect(cell.numerator, trials, variance),
                        )
                    })
                    .collect::<Vec<_>>(),
            )
            .shrunk
        }
        Statistic::Ratio | Statistic::MeanPerUnit => {
            eb_normal(
                &estimates
                    .iter()
                    .map(|estimate| {
                        let se = estimate
                            .ratio
                            .as_ref()
                            .and_then(|ratio| ratio.standard_error);
                        (
                            estimate.summary.estimate.unwrap_or_default(),
                            se.filter(|_| estimate.summary.ci.is_some()),
                        )
                    })
                    .collect::<Vec<_>>(),
            )
            .shrunk
        }
        Statistic::Quantile => None,
    };
    result.unwrap_or_else(|| vec![None; cells.len()])
}

fn breakdown(
    ctx: &mut Context,
    query: &Drilldown,
    cells: Vec<(Option<String>, Aggregate)>,
) -> Vec<(SortKey, Value)> {
    let registry = std::sync::Arc::clone(&ctx.registry);
    let metric = registry.metric(&query.metric).expect("validated metric");
    let stat = metric.declaration.statistic;
    #[cfg(target_os = "linux")]
    if let Some((obs, _pause)) = ctx.budget.snapshot(&mut ctx.observation) {
        obs.start(metric);
        obs.input["direction"] = json!(metric.declaration.direction);
        obs.input["strata"] = json!([]);
    }
    let estimates: Vec<_> = cells
        .iter()
        .map(|(value, cell)| {
            let seed = format!(
                "{}|{}|{}",
                ctx.registry.digest,
                query.filters_hash,
                filter_hash(&(query.window.bounds(), value))
            );
            #[cfg(target_os = "linux")]
            if let Some((obs, _pause)) = ctx.budget.snapshot(&mut ctx.observation) {
                if obs.reserve(32 + value.as_ref().map_or(0, String::len)) {
                    let item = json!({"value":value,"cell":obs.cell(cell,Some(&seed))});
                    obs.input["strata"].as_array_mut().unwrap().push(item);
                }
            }
            estimate(metric, Some(cell), 0, &mut ctx.budget, &seed)
        })
        .collect();
    let excess = excesses(stat, metric.declaration.direction, &cells);
    let shrunk = if ctx.budget.timed_out() {
        vec![None; cells.len()]
    } else {
        shrink(stat, &cells, &estimates)
    };
    let mut rows: Vec<_> = cells.into_iter().zip(estimates).zip(excess).zip(shrunk)
        .map(|((((value, _), estimate), excess_share), shrunk)| {
            let result = estimate.summary;
            let key = SortKey { value, excess_share, n_events: result.n_events };
            let body = json!({
                "value": key.value, "estimate": result.estimate, "ci": result.ci,
                "ci_unavailable": result.ci_unavailable, "shrunk": shrunk,
                "shrunk_unavailable": shrunk.is_none().then_some("eb_unsupported"),
                "n_units": result.n_units, "n_events": result.n_events, "excess_share": excess_share,
            });
            (key, body)
        }).collect();
    rows.sort_by(|a, b| a.0.order(&b.0));
    #[cfg(target_os = "linux")]
    if let Some(obs) = ctx.take_comparison() {
        #[derive(Serialize)]
        struct Expected<'a> {
            schema: &'static str,
            rows: Vec<&'a Value>,
            budget: Value,
        }
        let expected = Expected {
            schema: "matrix.evals.drilldown/v1",
            rows: rows.iter().map(|(_, v)| v).collect(),
            budget: ctx.budget.body(),
        };
        obs.compare_expected(&expected);
    }
    rows
}

impl Drilldown {
    fn page(&self, ctx: &Context, mut body: Value, mut rows: Vec<(SortKey, Value)>) -> Value {
        let limit = match self.detail {
            Detail::Compact => self.limit.min(10),
            Detail::Full => self.limit,
        };
        let mut omitted = rows.len().saturating_sub(limit);
        rows.truncate(limit);
        loop {
            body["rows"] = json!(rows.iter().map(|(_, value)| value).collect::<Vec<_>>());
            body["next_cursor"] = json!(rows.last().filter(|_| omitted > 0).map(|(key, _)| {
                encode_cursor(&Cursor {
                    scope: ctx.scope,
                    filters: self.filters_hash,
                    registry_digest: ctx.registry.digest.clone(),
                    complete_through_ms: ctx.complete_through_ms,
                    pinned_at_ms: self
                        .cursor
                        .as_ref()
                        .map_or(ctx.now, |cursor| cursor.pinned_at_ms),
                    bounds: self.window.bounds(),
                    after: key.clone(),
                })
            }));
            if omitted > 0 {
                body["omitted"]["rows"] = json!(omitted);
            }
            if serde_json::to_vec(&body).unwrap().len() <= self.detail.byte_limit() {
                return body;
            }
            if rows.pop().is_some() {
                omitted += 1;
            } else {
                break;
            }
        }
        omit(&mut body, "rows", 0);
        body
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::server::evals::query::tests::{Turns, cache_registry, run_fixture};
    use crate::store::eval_facts::eval_day_start;

    #[tokio::test]
    async fn evals_drilldown_cursors_bind_watermark_and_registry() {
        let at = eval_day_start(chrono::Utc::now().timestamp_millis());
        let turns = [Turns { at, count: 12 }];
        let mut registry = Arc::new(cache_registry());
        let query = "metric=evals-cache/cache_hit_ratio&window=1d&dim=provider&limit=1";
        let first = run_fixture::<Drilldown>(&registry, query, &turns, 0)
            .await
            .unwrap();
        assert_eq!(first["schema"], "matrix.evals.drilldown/v1");
        assert_eq!(first["rows"].as_array().unwrap().len(), 1);
        let cursor = first["next_cursor"].as_str().unwrap();
        let query = format!("{query}&cursor={cursor}");
        let second = run_fixture::<Drilldown>(&registry, &query, &turns, 0)
            .await
            .unwrap();
        assert_ne!(first["rows"][0]["value"], second["rows"][0]["value"]);
        assert!(second["next_cursor"].is_null());
        assert!(matches!(
            run_fixture::<Drilldown>(&registry, &query, &turns, 1).await,
            Err(Failure::Invalid(CURSOR_ERROR))
        ));
        Arc::get_mut(&mut registry)
            .unwrap()
            .digest
            .push_str("-changed");
        assert!(matches!(
            run_fixture::<Drilldown>(&registry, &query, &turns, 0).await,
            Err(Failure::Invalid(CURSOR_ERROR))
        ));
    }
}
