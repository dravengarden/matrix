use std::collections::{BTreeMap, BTreeSet};

use cowboy::analytical_query::{filter_hash, token_filter, valid_lower_token};
use serde_json::{Value, json};

use crate::store::eval_facts::EVAL_DAY_MS;

use super::query::{
    Bounds, Context, Data, Detail, Failure, Filters, ReadQuery, Scan, SideEstimate, Slice, Window,
    cap, compare, estimate, families, includes, omit, params, partial, route, trim_array,
};
use super::registry::{MetricRegistry, RegistryMetric};

params!(domain: Option<String>, include: Option<String>);

pub(super) struct Overview {
    window: Window,
    filters: Filters,
    domains: Option<BTreeSet<String>>,
    sparkline: bool,
    detail: Detail,
}

route!(api_evals_overview, Overview);

impl ReadQuery for Overview {
    type Params = Params;
    const NAME: &'static str = "evals.overview";

    fn prepare(raw: Params, _: &MetricRegistry, now: i64) -> Result<Self, Failure> {
        let mut window = Window::resolve(raw.time(), now, "7d", 90, EVAL_DAY_MS)?;
        window.range.bucket_ms = sparkline_step(window.bounds());
        if window.bounds().days() > 90 {
            return Err("aligned overview window must be at most 90 days".into());
        }
        let include = includes(raw.include.as_deref(), &["sparkline"], &[])?;
        Ok(Self {
            window,
            filters: raw.filters()?,
            domains: token_filter(
                raw.domain.as_deref(),
                |value| valid_lower_token(value, 24),
                "invalid eval domain",
            )?,
            sparkline: matches!(raw.detail, Detail::Full) || include.contains("sparkline"),
            detail: raw.detail,
        })
    }

    fn window(&self) -> &Window {
        &self.window
    }

    fn fingerprint(&self) -> u64 {
        filter_hash(&(
            self.window.bounds(),
            &self.filters,
            &self.domains,
            self.sparkline,
            self.detail,
        ))
    }

    fn scan(&self, ctx: &Context) -> Result<Scan, Failure> {
        let (current, previous) = self.bounds();
        let mut scan = Scan::new(&self.filters)?;
        for metric in self.selected(&ctx.registry) {
            scan.metric(metric)?;
        }
        scan.window(previous, previous.to_ms - previous.from_ms);
        let step = if self.sparkline {
            sparkline_step(current)
        } else {
            current.to_ms - current.from_ms
        };
        scan.window(current, step);
        scan.capture(current);
        scan.markers(Bounds::new(current.from_ms, current.to_ms.min(ctx.now)));
        Ok(scan)
    }

    fn render(self, ctx: &mut Context, data: &Data) -> Result<Value, Failure> {
        let registry = std::sync::Arc::clone(&ctx.registry);
        let selected: Vec<_> = self.selected(&registry).collect();
        #[cfg(target_os = "linux")]
        if let Some((obs, _pause)) = ctx.budget.snapshot(&mut ctx.observation) {
            obs.input = json!({"tag":"overview","previous":self.bounds().1,"scores":[],"remaining":super::query::POINT_LIMIT,
                "watermark":ctx.complete_through_ms,"emitted":data.capture.0,"dropped":data.capture.1});
        }
        let mut domains = BTreeMap::<&str, Vec<Value>>::new();
        for metric in &selected {
            let row = self.metric_row(ctx, data, metric);
            domains
                .entry(&metric.declaration.domain)
                .or_default()
                .push(row);
        }
        let resolved = ctx.resolved(
            &self.window,
            &self.filters,
            self.detail,
            selected.iter().map(|metric| &metric.pack),
        );
        let domains: Vec<_> = domains
            .into_iter()
            .map(|(domain, metrics)| json!({"domain": domain, "metrics": metrics}))
            .collect();
        let body = json!({
            "schema": "matrix.evals.overview/v1", "resolved_query": resolved,
            "domains": domains, "release_markers": data.markers(), "omitted": {},
            "budget": ctx.budget.body(),
        });
        #[cfg(target_os = "linux")]
        if let Some(obs) = ctx.take_comparison() {
            obs.compare(&body, &["schema", "domains", "budget"]);
        }
        Ok(cap(body, self.detail, trim))
    }
}

impl Overview {
    fn bounds(&self) -> (Bounds, Bounds) {
        let current = self.window.bounds();
        (current, current.previous(self.window.range.duration_ms))
    }

    fn selected<'a>(
        &'a self,
        registry: &'a MetricRegistry,
    ) -> impl Iterator<Item = &'a RegistryMetric> {
        registry.metrics().filter(|metric| {
            self.domains
                .as_ref()
                .is_none_or(|domains| domains.contains(&metric.declaration.domain))
        })
    }

    fn metric_row(&self, ctx: &mut Context, data: &Data, metric: &RegistryMetric) -> Value {
        let (current, previous) = self.bounds();
        let families = families(metric);
        let slice = Slice {
            bounds: current,
            metric,
            families: &families,
        };
        let excluded = data.excluded(&families, current);
        let seed = format!(
            "{}|{}|{}",
            ctx.registry.digest,
            metric.declaration.id,
            self.fingerprint()
        );
        let total = slice.total(data, &ctx.budget, None);
        let result = estimate(metric, total.as_ref(), excluded, &mut ctx.budget, &seed);
        let baseline = Slice {
            bounds: previous,
            ..slice
        }
        .total(data, &ctx.budget, None);
        #[cfg(target_os = "linux")]
        if let Some((obs, _pause)) = ctx.budget.snapshot(&mut ctx.observation) {
            if obs.reserve(256) {
                use super::query::observation;
                let d = &metric.declaration;
                let updated: Vec<_> = families
                    .iter()
                    .filter_map(|family| ctx.projectors.get(family.as_str()))
                    .collect();
                let score = json!({"metric":observation::metric(metric),"domain":d.domain,"version":d.version,"role":d.role,
                "unit":d.unit,"direction":d.direction,"lifecycle":d.lifecycle,"updated":updated,
                "current":obs.total(total.as_ref(),excluded,Some(&seed)),
                "previous":obs.total(baseline.as_ref(),data.excluded(&families,previous),Some(&format!("{seed}|previous"))),
                "seed":observation::seed(&format!("{seed}|delta"))});
                obs.input["scores"].as_array_mut().unwrap().push(score);
            }
        }
        let before = estimate(
            metric,
            baseline.as_ref(),
            data.excluded(&families, previous),
            &mut ctx.budget,
            &format!("{seed}|previous"),
        );
        let (change, relative) = compare(
            metric,
            SideEstimate {
                totals: baseline.as_ref(),
                estimate: &before,
            },
            SideEstimate {
                totals: total.as_ref(),
                estimate: &result,
            },
            &mut ctx.budget,
            &format!("{seed}|delta"),
        );
        let (delta, delta_unavailable) = if change.estimate.is_some() {
            let delta = json!({
                "previous": previous, "estimate": change.estimate, "ci": change.ci,
                "ci_unavailable": change.ci_unavailable, "relative": relative, "observational": true,
            });
            (delta, None)
        } else {
            (Value::Null, change.ci_unavailable)
        };
        let lag = families
            .iter()
            .filter_map(|family| ctx.projectors.get(family.as_str()))
            .map(|at| ctx.now.saturating_sub(*at).max(0))
            .max();
        let decl = &metric.declaration;
        let mut row = json!(result.summary);
        row.as_object_mut().unwrap().extend(
            json!({
                "metric": decl.id, "version": decl.version, "role": decl.role, "unit": decl.unit,
                "direction": decl.direction, "lifecycle": decl.lifecycle,
                "delta": delta, "delta_unavailable": delta_unavailable,
                "coverage": {
                    "projector_lag_ms": lag, "capture_drop_rate": data.capture_drop_rate(),
                    "capture_scope": "installation", "excluded_facts": excluded,
                },
            })
            .as_object()
            .unwrap()
            .clone(),
        );
        if self.sparkline {
            row["sparkline"] = sparkline(ctx, data, &slice);
        }
        row
    }
}

fn sparkline_step(bounds: Bounds) -> i64 {
    let days = bounds.days().max(1);
    let buckets = (1..=12)
        .rev()
        .find(|buckets| days % buckets == 0)
        .unwrap_or(1);
    days / buckets * EVAL_DAY_MS
}

fn sparkline(ctx: &mut Context, data: &Data, slice: &Slice<'_>) -> Value {
    let step = sparkline_step(slice.bounds);
    let groups = slice.fold(data, &ctx.budget, step, false, None);
    #[cfg(target_os = "linux")]
    if groups.is_none()
        && let Some((obs, _pause)) = ctx.budget.snapshot(&mut ctx.observation)
    {
        obs.reject();
    }
    let mut groups = groups
        .and_then(|mut cells| cells.remove(&None))
        .unwrap_or_default();
    #[cfg(target_os = "linux")]
    if let Some((obs, _pause)) = ctx.budget.snapshot(&mut ctx.observation) {
        if obs.reserve(0) {
            let points = obs.buckets(groups.iter().map(|(&at, cell)| (at, cell)), None);
            if let Some(score) = obs.input["scores"]
                .as_array_mut()
                .and_then(|v| v.last_mut())
            {
                score["sparkline"] = points;
            }
        }
    }
    if ctx.budget.timed_out() {
        ctx.budget.exhaust(&slice.metric.declaration.id);
    }
    json!(
        slice
            .bounds
            .buckets(step)
            .map(|at| json!({
                "bucket_start_ms": at,
                "estimate": groups.remove(&at).and_then(|group| group.point(slice.metric)),
                "partial": partial(at, step, ctx.complete_through_ms, ctx.now),
            }))
            .collect::<Vec<_>>()
    )
}

fn trim(body: &mut Value) -> bool {
    if trim_array(body, "release_markers") {
        return true;
    }
    let Some(domains) = body["domains"].as_array_mut() else {
        return false;
    };
    let Some(domain) = domains.last_mut() else {
        let removed = body["budget"]["exhausted"]
            .as_array_mut()
            .and_then(Vec::pop)
            .is_some();
        if removed {
            omit(body, "exhausted", 1);
        }
        return removed;
    };
    let metrics = domain["metrics"].as_array_mut().unwrap();
    let removed = (metrics.len() / 8).max(1).min(metrics.len());
    metrics.truncate(metrics.len() - removed);
    if metrics.is_empty() {
        domains.pop();
    }
    let present: BTreeSet<_> = domains
        .iter()
        .flat_map(|domain| domain["metrics"].as_array().unwrap())
        .filter_map(|metric| {
            metric["metric"]
                .as_str()?
                .split_once('/')
                .map(|(pack, _)| pack.to_owned())
        })
        .collect();
    body["resolved_query"]["packs"]
        .as_array_mut()
        .unwrap()
        .retain(|pack| pack["id"].as_str().is_some_and(|id| present.contains(id)));
    omit(body, "metrics", removed);
    true
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::server::evals::query::tests::{Turns, cache_registry, mean_registry, run_fixture};
    use crate::store::eval_facts::eval_day_start;

    #[tokio::test]
    async fn evals_overview_compares_with_the_window_before() {
        let day = eval_day_start(chrono::Utc::now().timestamp_millis());
        let turns = [day, day - 8 * EVAL_DAY_MS].map(|at| Turns { at, count: 21 });
        let body = run_fixture::<Overview>(&Arc::new(cache_registry()), "", &turns, 0)
            .await
            .unwrap();
        assert_eq!(body["schema"], "matrix.evals.overview/v1");
        assert_eq!(body["budget"]["exhausted"], json!([]));
        let metrics = body["domains"][0]["metrics"].as_array().unwrap();
        let hit = metrics
            .iter()
            .find(|metric| metric["metric"] == "evals-cache/cache_hit_ratio")
            .unwrap();
        assert_eq!(hit["estimate"], 0.5);
        assert_eq!(hit["n_units"], 14);
        assert_eq!(hit["delta"]["estimate"], 0.0);
        assert!(hit["coverage"]["projector_lag_ms"].as_i64().unwrap() >= 5);
    }

    #[tokio::test]
    async fn evals_overview_has_no_delta_without_facts_before() {
        let at = eval_day_start(chrono::Utc::now().timestamp_millis());
        let turns = [Turns { at, count: 12 }];
        let body = run_fixture::<Overview>(&Arc::new(mean_registry()), "", &turns, 0)
            .await
            .unwrap();
        let metric = &body["domains"][0]["metrics"][0];
        assert_eq!(metric["estimate"], 2.0);
        assert_eq!(metric["delta"], Value::Null);
        assert_eq!(metric["delta_unavailable"], "no_exposure");
    }

    #[test]
    fn evals_overview_caps_serialized_bytes_and_keeps_omission_counts() {
        let metrics: Vec<_> = (0..40)
            .map(|n| {
                json!({
                    "metric": format!("test/m{n}"), "sparkline": "x".repeat(800),
                })
            })
            .collect();
        let body = cap(
            json!({
                "resolved_query": {"packs":[{"id":"test"}]},
                "domains": [{"domain":"test","metrics":metrics}], "omitted": {},
            }),
            Detail::Compact,
            trim,
        );
        let returned = body["domains"][0]["metrics"].as_array().unwrap().len();
        assert_eq!(
            body["omitted"]["metrics"].as_u64().unwrap() as usize + returned,
            40
        );
        assert!(serde_json::to_vec(&body).unwrap().len() <= 10 * 1024);
    }
}
