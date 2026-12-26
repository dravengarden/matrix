use cowboy::analytical_query::{TimeRangeQuery, filter_hash};
use serde::Serialize;
use serde_json::{Value, json};

use crate::store::eval_facts::EVAL_DAY_MS;

use super::query::{
    Context, Data, Detail, Failure, Filters, MAX_DAYS, ReadQuery, Scan, SideEstimate, Slice,
    Window, cap, compare, estimate, families, params, route, validate_stratum,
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

pub(super) struct Compare {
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
                MAX_DAYS,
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
                let window = Window::resolve(raw.time(), now, "28d", MAX_DAYS, EVAL_DAY_MS)?;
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
        if a.bounds().days() > MAX_DAYS || b.bounds().days() > MAX_DAYS {
            return Err("aligned compare windows must be at most 365 days".into());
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

    fn scan(&self, ctx: &Context) -> Result<Scan, Failure> {
        let metric = ctx.registry.metric(&self.metric).expect("validated metric");
        let mut scan = Scan::new(&self.filters)?;
        scan.metric(metric)?;
        scan.windows(&[self.a.bounds(), self.b.bounds()]);
        if let Some(strata) = &self.strata {
            scan.stratum(&strata.dim, &[&strata.a, &strata.b]);
        }
        Ok(scan)
    }

    fn render(self, ctx: &mut Context, data: &Data) -> Result<Value, Failure> {
        let registry = std::sync::Arc::clone(&ctx.registry);
        let metric = registry.metric(&self.metric).expect("validated metric");
        let families = families(metric);
        let seed = format!("{}|{}", registry.digest, self.fingerprint());
        let mut side = |window: &Window, only: Option<&String>, name| {
            let bounds = window.bounds();
            let slice = Slice {
                bounds,
                metric,
                families: &families,
            };
            let total = slice.total(data, &ctx.budget, only.map(String::as_str));
            let estimated = estimate(
                metric,
                total.as_ref(),
                data.excluded(&families, bounds),
                &mut ctx.budget,
                &format!("{seed}|{name}"),
            );
            (total, estimated)
        };
        let strata = self.strata.as_ref();
        let (a_cell, a_est) = side(&self.a, strata.map(|one| &one.a), "a");
        let (b_cell, b_est) = side(&self.b, strata.map(|one| &one.b), "b");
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
            .map(|(a, b)| a.shared_units(b, metric.declaration.statistic));
        let resolved = |window| ctx.resolved(window, &self.filters, self.detail, [&metric.pack]);
        let mut query = resolved(&self.a);
        query["metric"] = json!(self.metric);
        if let Some(strata) = strata {
            query["dim"] = json!(strata.dim);
            query["a"] = json!(strata.a);
            query["b"] = json!(strata.b);
        } else {
            query["a_window"] = query["window"].clone();
            query["b_window"] = resolved(&self.b)["window"].take();
        }
        let body = json!({
            "schema": "matrix.evals.compare/v1", "resolved_query": query,
            "a": a_est.summary, "b": b_est.summary,
            "difference": difference, "relative": relative, "shared_units": shared,
            "observational": true, "omitted": {}, "budget": ctx.budget.body(),
        });
        #[cfg(target_os = "linux")]
        if let Some(mut obs) = ctx.observation.take() {
            obs.start("compare", metric);
            obs.input["a"] = obs.total(
                a_cell.as_ref(),
                data.excluded(&families, self.a.bounds()),
                Some(&format!("{seed}|a")),
            );
            obs.input["b"] = obs.total(
                b_cell.as_ref(),
                data.excluded(&families, self.b.bounds()),
                Some(&format!("{seed}|b")),
            );
            obs.input["seed"] = super::query::observation::seed(&seed);
            obs.compare(
                &body,
                &[
                    "schema",
                    "a",
                    "b",
                    "difference",
                    "relative",
                    "shared_units",
                    "observational",
                    "budget",
                ],
            );
        }
        Ok(cap(body, self.detail, |_| false))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::server::evals::query::tests::{Turns, cache_registry, run_fixture};
    use crate::store::eval_facts::eval_day_start;

    #[tokio::test]
    async fn evals_compare_reports_aligned_sides_and_observational_change() {
        let at = eval_day_start(chrono::Utc::now().timestamp_millis());
        let response = run_fixture::<Compare>(
            &Arc::new(cache_registry()),
            "metric=evals-cache/cache_hit_ratio&window=1d&dim=provider&a=codex&b=claude",
            &[Turns { at, count: 12 }],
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
}
