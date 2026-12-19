use std::cmp::Ordering;

use cowboy::analytical_query::{CURSOR_ERROR, decode_cursor, encode_cursor, filter_hash};
use cowboy_plugin_sdk::{EvalMetricDirection as Direction, EvalMetricStatistic as Statistic};
use matrix_evals_stats::{binomial_design_effect, eb_beta_binomial, eb_normal};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::store::eval_facts::EVAL_DAY_MS;

use super::query::{
    Aggregate, Bounds, Context, Detail, Estimation, Failure, Filters, ReadQuery, ScanPlan, Slice,
    Tier, Window, estimate, families, omit, params, route, trim_covered, validate_stratum,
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

struct Drilldown {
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
                3650,
                cursor.pinned_at_ms,
                cursor.bounds,
            )?,
            None => Window::resolve(raw.time(), now, "28d", 3650, EVAL_DAY_MS)?,
        };
        if window.bounds().days() > 3650 {
            return Err("aligned drilldown window must be at most 3650 days".into());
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

    fn compute<'a>(
        self,
        ctx: &'a mut Context<'_>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, Failure>> + Send + 'a>>
    {
        Box::pin(async move {
            if self.cursor.as_ref().is_some_and(|cursor| {
                cursor.scope != ctx.scope.fingerprint()
                    || cursor.registry_digest != ctx.registry.digest
                    || cursor.complete_through_ms != ctx.watermark()
                    || cursor.filters != self.filters_hash
            }) {
                return Err(CURSOR_ERROR.into());
            }
            let bounds = self.window.bounds();
            let metric = ctx.registry.metric(&self.metric).expect("validated metric");
            let families = families(metric);
            let coverage = ctx.cover(&families, bounds).await?;
            let tier = coverage.tier(&families, bounds);
            let mut plan = ScanPlan::default();
            plan.require(tier, &families, bounds);
            let data = ctx.scan(plan).await?;
            let slice = Slice {
                tier,
                bounds,
                metric,
                families: &families,
                filters: &self.filters,
            };
            let cells = slice
                .fold(
                    &data,
                    &ctx.budget,
                    (bounds.to_ms - bounds.from_ms).max(1),
                    Some(&self.dim),
                    None,
                )
                .filter(|_| !coverage.expired);
            let mut rows = if let Some(cells) = cells {
                let cells = cells
                    .into_iter()
                    .map(|(key, cells)| (key, cells.into_values().next().unwrap()));
                breakdown(ctx, &self, tier, cells.collect())
            } else {
                ctx.budget.exhaust(&self.metric);
                Vec::new()
            };
            if let Some(cursor) = &self.cursor {
                rows.retain(|row| row.0.order(&cursor.after).is_gt());
            }
            let mut resolved = ctx.resolved(
                &self.window,
                tier.name(),
                &self.filters,
                self.detail,
                [&metric.pack],
            );
            resolved["metric"] = json!(self.metric);
            resolved["dim"] = json!(self.dim);
            if tier == Tier::Daily {
                resolved["covered"] = json!(coverage.covered(&families));
            }
            let body = json!({
                "schema": "matrix.evals.drilldown/v1", "resolved_query": resolved,
                "budget": ctx.budget.body(), "omitted": {},
            });
            Ok(self.page(ctx, body, rows))
        })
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
    tier: Tier,
    cells: &[(Option<String>, Aggregate)],
    estimates: &[Estimation],
) -> Vec<Option<f64>> {
    if tier != Tier::SessionDaily {
        return vec![None; cells.len()];
    }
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
    ctx: &mut Context<'_>,
    query: &Drilldown,
    tier: Tier,
    cells: Vec<(Option<String>, Aggregate)>,
) -> Vec<(SortKey, Value)> {
    let metric = ctx
        .registry
        .metric(&query.metric)
        .expect("validated metric");
    let stat = metric.declaration.statistic;
    let estimates: Vec<_> = cells
        .iter()
        .map(|(value, cell)| {
            let seed = format!(
                "{}|{}|{}",
                ctx.registry.digest,
                query.filters_hash,
                filter_hash(&(query.window.bounds(), value))
            );
            estimate(metric, Some(cell), tier, 0, &mut ctx.budget, &seed)
        })
        .collect();
    let excess = excesses(stat, metric.declaration.direction, &cells);
    let shrunk = if ctx.budget.timed_out() {
        vec![None; cells.len()]
    } else {
        shrink(stat, tier, &cells, &estimates)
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
    rows
}

impl Drilldown {
    fn page(&self, ctx: &Context<'_>, mut body: Value, mut rows: Vec<(SortKey, Value)>) -> Value {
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
                    scope: ctx.scope.fingerprint(),
                    filters: self.filters_hash,
                    registry_digest: ctx.registry.digest.clone(),
                    complete_through_ms: ctx.watermark(),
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
            } else if !trim_covered(&mut body) {
                break;
            }
        }
        omit(&mut body, "rows", 0);
        body
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::evals::query::tests::{cache_registry, query_fixture, run_fixture};

    #[tokio::test]
    async fn evals_drilldown_cursors_bind_watermark_and_registry() {
        let fixture = query_fixture().await;
        let mut registry = cache_registry();
        let query = "metric=evals-cache/cache_hit_ratio&window=1d&dim=provider&limit=1";
        let first = run_fixture::<Drilldown>(&fixture.state, &registry, query, 0)
            .await
            .unwrap();
        assert_eq!(first["schema"], "matrix.evals.drilldown/v1");
        assert_eq!(first["rows"].as_array().unwrap().len(), 1);
        let cursor = first["next_cursor"].as_str().unwrap();
        let query = format!("{query}&cursor={cursor}");
        let second = run_fixture::<Drilldown>(&fixture.state, &registry, &query, 0)
            .await
            .unwrap();
        assert_ne!(first["rows"][0]["value"], second["rows"][0]["value"]);
        assert!(second["next_cursor"].is_null());
        assert!(matches!(
            run_fixture::<Drilldown>(&fixture.state, &registry, &query, 1).await,
            Err(Failure::Invalid(CURSOR_ERROR))
        ));
        registry.digest.push_str("-changed");
        assert!(matches!(
            run_fixture::<Drilldown>(&fixture.state, &registry, &query, 0).await,
            Err(Failure::Invalid(CURSOR_ERROR))
        ));
    }
}
