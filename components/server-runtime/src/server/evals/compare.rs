use cowboy::analytical_query::{TimeRangeQuery, filter_hash};
use serde::Serialize;
use serde_json::{Value, json};

use crate::store::eval_facts::EVAL_DAY_MS;

use super::query::{
    Bounds, Context, Detail, Failure, Filters, ReadQuery, ScanPlan, SideEstimate, Slice, Tier,
    Window, cap, compare, estimate, families, params, route, trim_covered, validate_stratum,
};
use super::registry::MetricRegistry;

params!(
    metric: String,
    a_window: Option<String>, b_window: Option<String>,
    a_from_ms: Option<String>, a_to_ms: Option<String>,
    b_from_ms: Option<String>, b_to_ms: Option<String>,
    dim: Option<String>, a: Option<String>, b: Option<String>,
);

const SELECT_ERROR: &str = "compare requires two windows or one window with dim, a and b";

#[derive(Serialize)]
struct Strata {
    dim: String,
    a: String,
    b: String,
}

struct Compare {
    metric: String,
    a: Window,
    b: Window,
    strata: Option<Strata>,
    filters: Filters,
    detail: Detail,
}

route!(api_evals_compare, Compare);

impl Params {
    fn windows(&self, now: i64) -> Result<(Window, Window), Failure> {
        let explicit = [
            &self.a_from_ms,
            &self.a_to_ms,
            &self.b_from_ms,
            &self.b_to_ms,
        ];
        let pair = self.a_window.is_some()
            && self.b_window.is_some()
            && explicit.iter().all(|v| v.is_none());
        let custom = self.a_window.is_none()
            && self.b_window.is_none()
            && explicit.iter().all(|v| v.is_some());
        if (!pair && !custom)
            || self.window.is_some()
            || self.from_ms.is_some()
            || self.to_ms.is_some()
        {
            return Err(SELECT_ERROR.into());
        }
        let resolve = |window: Option<&str>, from_ms: Option<&str>, to_ms: Option<&str>| {
            Window::resolve(
                TimeRangeQuery {
                    window,
                    from_ms,
                    to_ms,
                },
                now,
                "28d",
                3650,
                EVAL_DAY_MS,
            )
        };
        Ok((
            resolve(
                self.a_window.as_deref(),
                self.a_from_ms.as_deref(),
                self.a_to_ms.as_deref(),
            )?,
            resolve(
                self.b_window.as_deref(),
                self.b_from_ms.as_deref(),
                self.b_to_ms.as_deref(),
            )?,
        ))
    }
}

impl ReadQuery for Compare {
    type Params = Params;
    const NAME: &'static str = "evals.compare";

    fn prepare(raw: Params, registry: &MetricRegistry, now: i64) -> Result<Self, Failure> {
        let metric = registry.metric(&raw.metric).ok_or("unknown eval metric")?;
        let (a, b, strata) = match (&raw.dim, &raw.a, &raw.b) {
            (None, None, None) => {
                let (a, b) = raw.windows(now)?;
                (a, b, None)
            }
            (Some(dim), Some(a), Some(b))
                if [
                    &raw.a_window,
                    &raw.b_window,
                    &raw.a_from_ms,
                    &raw.a_to_ms,
                    &raw.b_from_ms,
                    &raw.b_to_ms,
                ]
                .iter()
                .all(|value| value.is_none()) =>
            {
                validate_stratum(registry, metric, dim, Some(a))?;
                validate_stratum(registry, metric, dim, Some(b))?;
                let window = Window::resolve(raw.time(), now, "28d", 3650, EVAL_DAY_MS)?;
                (
                    window.clone(),
                    window,
                    Some(Strata {
                        dim: dim.clone(),
                        a: a.clone(),
                        b: b.clone(),
                    }),
                )
            }
            _ => return Err(SELECT_ERROR.into()),
        };
        if a.bounds().days() > 3650 || b.bounds().days() > 3650 {
            return Err("aligned compare windows must be at most 3650 days".into());
        }
        let filters = raw.filters()?;
        Ok(Self {
            metric: raw.metric,
            a,
            b,
            strata,
            filters,
            detail: raw.detail,
        })
    }

    fn window(&self) -> &Window {
        &self.a
    }

    fn echo_windows(&self) -> Vec<(&'static str, Value)> {
        let mut echo = vec![("window", json!(self.a))];
        if self.strata.is_none() {
            echo.push(("a_window", json!(self.a)));
            echo.push(("b_window", json!(self.b)));
        }
        echo
    }

    fn fingerprint(&self) -> u64 {
        filter_hash(&(
            &self.metric,
            self.a.bounds(),
            self.b.bounds(),
            &self.strata,
            &self.filters,
            self.detail,
        ))
    }

    fn compute<'a>(
        self,
        ctx: &'a mut Context<'_>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, Failure>> + Send + 'a>>
    {
        Box::pin(async move {
            let metric = ctx.registry.metric(&self.metric).expect("validated metric");
            let families = families(metric);
            let (a, b) = (self.a.bounds(), self.b.bounds());
            let coverage = ctx
                .cover(
                    &families,
                    Bounds::new(a.from_ms.min(b.from_ms), a.to_ms.max(b.to_ms)),
                )
                .await?;
            let tier = if coverage.covers(&families, a) && coverage.covers(&families, b) {
                Tier::SessionDaily
            } else {
                Tier::Daily
            };
            let mut plan = ScanPlan::default();
            plan.require(tier, &families, a);
            plan.require(tier, &families, b);
            let data = ctx.scan(plan).await?;
            let build = |bounds, only, budget: &super::query::Budget| {
                (!coverage.expired)
                    .then(|| {
                        Slice {
                            tier,
                            bounds,
                            metric,
                            families: &families,
                            filters: &self.filters,
                        }
                        .total(&data, budget, only)
                    })
                    .flatten()
            };
            let a_cell = build(
                a,
                self.strata.as_ref().map(|s| (s.dim.as_str(), s.a.as_str())),
                &ctx.budget,
            );
            let b_cell = build(
                b,
                self.strata.as_ref().map(|s| (s.dim.as_str(), s.b.as_str())),
                &ctx.budget,
            );
            let seed = format!("{}|{}", ctx.registry.digest, self.fingerprint());
            let a_est = estimate(
                metric,
                a_cell.as_ref(),
                tier,
                coverage.excluded(&families, a),
                &mut ctx.budget,
                &format!("{seed}|a"),
            );
            let b_est = estimate(
                metric,
                b_cell.as_ref(),
                tier,
                coverage.excluded(&families, b),
                &mut ctx.budget,
                &format!("{seed}|b"),
            );
            let (difference, relative) = compare(
                metric,
                SideEstimate {
                    totals: a_cell.as_ref(),
                    estimate: &a_est,
                },
                SideEstimate {
                    totals: b_cell.as_ref(),
                    estimate: &b_est,
                },
                &mut ctx.budget,
                &seed,
            );
            let shared = a_cell
                .as_ref()
                .zip(b_cell.as_ref())
                .filter(|_| tier == Tier::SessionDaily)
                .map(|(a, b)| a.shared_units(b, metric.declaration.statistic));
            let mut resolved = ctx.resolved(
                &self.a,
                tier.name(),
                &self.filters,
                self.detail,
                [&metric.pack],
            );
            resolved["metric"] = json!(self.metric);
            if let Some(strata) = &self.strata {
                resolved["dim"] = json!(strata.dim);
                resolved["a"] = json!(strata.a);
                resolved["b"] = json!(strata.b);
            } else {
                let b_resolved = ctx.resolved(
                    &self.b,
                    tier.name(),
                    &self.filters,
                    self.detail,
                    [&metric.pack],
                );
                resolved["a_window"] = resolved["window"].clone();
                resolved["b_window"] = b_resolved["window"].clone();
            }
            if tier == Tier::Daily {
                resolved["covered"] = json!(coverage.covered(&families));
            }
            Ok(cap(
                json!({
                    "schema": "matrix.evals.compare/v1", "resolved_query": resolved,
                    "a": a_est.summary, "b": b_est.summary,
                    "difference": difference, "relative": relative, "shared_units": shared,
                    "observational": true, "omitted": {}, "budget": ctx.budget.body(),
                }),
                self.detail,
                trim_covered,
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::evals::query::tests::{cache_registry, query_fixture, run_fixture};

    #[tokio::test]
    async fn evals_compare_reports_aligned_sides_and_observational_change() {
        let fixture = query_fixture().await;
        let response = run_fixture::<Compare>(
            &fixture.state,
            &cache_registry(),
            "metric=evals-cache/cache_hit_ratio&window=1d&dim=provider&a=codex&b=claude",
            0,
        )
        .await
        .unwrap();
        assert_eq!(response["schema"], "matrix.evals.compare/v1");
        assert_eq!(response["resolved_query"]["dim"], "provider");
        assert_eq!(response["observational"], true);
        assert_eq!(response["shared_units"], 0);
        assert_eq!(
            response["difference"]["estimate"],
            response["b"]["estimate"].as_f64().unwrap()
                - response["a"]["estimate"].as_f64().unwrap()
        );
    }
    #[tokio::test]
    async fn evals_mean_compare_daily_fallback_reports_identity_reason() {
        use crate::server::evals::query::tests::{assert_identity_unavailable, mean_fixture};

        let (fixture, registry, day) = mean_fixture().await;
        let query = format!(
            "metric=evals-cache/cache_read_per_session&a_from_ms={}&a_to_ms={day}&b_from_ms={day}&b_to_ms={}",
            day - EVAL_DAY_MS,
            day + EVAL_DAY_MS
        );
        let response = run_fixture::<Compare>(&fixture.state, &registry, &query, 0)
            .await
            .unwrap();
        assert_eq!(response["resolved_query"]["tier"], "daily");
        assert_eq!(response["resolved_query"]["covered"][0]["from_day_ms"], day);
        for field in ["a", "b", "difference", "relative"] {
            assert_identity_unavailable(&response[field]);
        }
    }
}
