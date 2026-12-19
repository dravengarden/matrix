use std::collections::{BTreeMap, BTreeSet};

use cowboy::analytical_query::{filter_hash, token_filter, valid_lower_token};
use serde_json::{Value, json};

use crate::store::eval_facts::{EVAL_DAY_MS, Family};

use super::query::{
    Bounds, Context, Coverage, Data, Detail, Failure, Filters, ReadQuery, ScanPlan, SideEstimate,
    Slice, Tier, Window, cap, compare, estimate, families, includes, markers, omit, params,
    partial, plan_markers, raw_floor, route, session_identity_unavailable, trim_array,
};
use super::registry::{MetricRegistry, RegistryMetric};

params!(domain: Option<String>, include: Option<String>);

struct Overview {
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

    fn compute<'a>(
        self,
        ctx: &'a mut Context<'_>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, Failure>> + Send + 'a>>
    {
        Box::pin(async move {
            let selected: Vec<_> = ctx
                .registry
                .metrics()
                .filter(|metric| {
                    self.domains
                        .as_ref()
                        .is_none_or(|domains| domains.contains(&metric.declaration.domain))
                })
                .map(|metric| (metric, families(metric)))
                .collect();
            let all_families: Vec<_> = selected
                .iter()
                .flat_map(|(_, families)| families.iter().copied())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            let current = self.window.bounds();
            let previous = current.previous(self.window.range.duration_ms);
            let coverage = ctx
                .cover(&all_families, Bounds::new(previous.from_ms, current.to_ms))
                .await?;
            let mut plan = ScanPlan::default();
            plan.require(Tier::Daily, &[Family::LaneHealth], current);
            plan_markers(&mut plan, current, raw_floor(ctx));
            for (_, family) in &selected {
                plan.require(coverage.tier(family, current), family, current);
                if coverage.covers(family, current) && coverage.covers(family, previous) {
                    plan.require(Tier::SessionDaily, family, previous);
                }
            }
            let data = ctx.scan(plan).await?;
            let release_markers = markers(ctx, &data, current).await?;
            let capture_drop_rate = data.capture_drop_rate(current);
            let mut domains = BTreeMap::<String, Vec<Value>>::new();
            let mut tiers = BTreeSet::new();
            for (metric, families) in &selected {
                let tier = coverage.tier(families, current);
                tiers.insert(tier);
                let row = self.metric_row(
                    ctx,
                    &data,
                    &coverage,
                    MetricWindow {
                        metric,
                        families,
                        tier,
                        current,
                        previous,
                        capture_drop_rate,
                    },
                );
                domains
                    .entry(metric.declaration.domain.clone())
                    .or_default()
                    .push(row);
            }
            let tier = match tiers.len() {
                0 => Tier::Daily.name(),
                1 => tiers.first().unwrap().name(),
                _ => "mixed",
            };
            let resolved = ctx.resolved(
                &self.window,
                tier,
                &self.filters,
                self.detail,
                selected.iter().map(|(metric, _)| &metric.pack),
            );
            let domains: Vec<_> = domains
                .into_iter()
                .map(|(domain, metrics)| {
                    json!({
                        "domain": domain, "metrics": metrics,
                    })
                })
                .collect();
            Ok(cap(
                json!({
                    "schema": "matrix.evals.overview/v1", "resolved_query": resolved,
                    "domains": domains, "release_markers": release_markers, "omitted": {},
                    "budget": ctx.budget.body(),
                }),
                self.detail,
                trim,
            ))
        })
    }
}

struct MetricWindow<'a> {
    metric: &'a RegistryMetric,
    families: &'a [Family],
    tier: Tier,
    current: Bounds,
    previous: Bounds,
    capture_drop_rate: Option<f64>,
}

impl Overview {
    fn metric_row(
        &self,
        ctx: &mut Context<'_>,
        data: &Data,
        coverage: &Coverage,
        window: MetricWindow<'_>,
    ) -> Value {
        let MetricWindow {
            metric,
            families,
            tier,
            current,
            previous,
            capture_drop_rate,
        } = window;
        let slice = Slice {
            tier,
            bounds: current,
            metric,
            families,
            filters: &self.filters,
        };
        let aggregate = (!coverage.expired)
            .then(|| slice.total(data, &ctx.budget, None))
            .flatten();
        let excluded = coverage.excluded(families, current);
        let seed = format!(
            "{}|{}|{}",
            ctx.registry.digest,
            metric.declaration.id,
            self.fingerprint()
        );
        let result = estimate(
            metric,
            aggregate.as_ref(),
            tier,
            excluded,
            &mut ctx.budget,
            &seed,
        );
        let previous_tier = coverage.tier(families, previous);
        let (delta, delta_unavailable) = if tier == Tier::SessionDaily
            && previous_tier == Tier::SessionDaily
        {
            let baseline = Slice {
                bounds: previous,
                ..slice
            }
            .total(data, &ctx.budget, None);
            let before = estimate(
                metric,
                baseline.as_ref(),
                tier,
                coverage.excluded(families, previous),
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
                    totals: aggregate.as_ref(),
                    estimate: &result,
                },
                &mut ctx.budget,
                &format!("{seed}|delta"),
            );
            if change.estimate.is_some() {
                (
                    json!({
                        "previous": previous, "estimate": change.estimate, "ci": change.ci,
                        "ci_unavailable": change.ci_unavailable, "relative": relative, "observational": true,
                    }),
                    None,
                )
            } else {
                (Value::Null, change.ci_unavailable)
            }
        } else {
            let reason = result
                .summary
                .ci_unavailable
                .filter(|reason| *reason == "budget_exhausted")
                .or_else(|| session_identity_unavailable(metric, tier))
                .or_else(|| session_identity_unavailable(metric, previous_tier))
                .or(Some("session_tier_not_covered"));
            (Value::Null, reason)
        };
        let decl = &metric.declaration;
        let mut row = json!(result.summary);
        row.as_object_mut().unwrap().extend(
            json!({
                "metric": decl.id, "version": decl.version, "role": decl.role, "unit": decl.unit,
                "direction": decl.direction, "lifecycle": decl.lifecycle, "tier": tier,
                "delta": delta, "delta_unavailable": delta_unavailable,
                "coverage": {
                    "projector_lag_ms": coverage.projector_lag_ms(families, ctx.now),
                    "capture_drop_rate": capture_drop_rate, "capture_scope": "installation",
                    "excluded_facts": excluded,
                },
            })
            .as_object()
            .unwrap()
            .clone(),
        );
        if tier == Tier::Daily {
            row["covered"] = json!(coverage.covered(families));
        }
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

fn sparkline(ctx: &mut Context<'_>, data: &Data, slice: &Slice<'_>) -> Value {
    let step = sparkline_step(slice.bounds);
    let groups = slice.fold(data, &ctx.budget, step, None, None);
    let mut groups = groups
        .and_then(|mut cells| cells.remove(&None))
        .unwrap_or_default();
    if ctx.budget.timed_out() {
        ctx.budget.exhaust(&slice.metric.declaration.id);
    }
    json!(slice.bounds.buckets(step).map(|at| json!({
        "bucket_start_ms": at,
        "estimate": groups.remove(&at).and_then(|group| group.point(slice.metric, slice.tier)),
        "partial": partial(at, step, ctx.watermark(), ctx.now),
    })).collect::<Vec<_>>())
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
    use super::*;
    use crate::server::{
        evals::query::{
            Budget, ReadSnapshot, Scope,
            tests::{cache_registry, seed_day},
        },
        peer_notices,
    };
    use crate::store::eval_facts::{EvalsMode, eval_day_start};

    async fn fixture_overview(count: usize) {
        let fixture = peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        store.set_evals_mode(EvalsMode::Monitor);
        let registry = cache_registry();
        let now = chrono::Utc::now().timestamp_millis();
        let last = eval_day_start(now);
        for n in 0..7 {
            let count = count / 7 + if n == 0 { count % 7 } else { 0 };
            seed_day(store, last - n * EVAL_DAY_MS, count).await;
        }
        let started = std::time::Instant::now();
        let scope = Scope::Admin("overview-fixture".into());
        let mut snapshot = ReadSnapshot::begin(state, &scope).await.unwrap();
        let budget = Budget::new(snapshot.deadline);
        let mut ctx = Context {
            store,
            state,
            registry: &registry,
            scope: &scope,
            snapshot: &mut snapshot,
            budget,
            now,
        };
        let query = Overview::prepare(Params::default(), &registry, now).unwrap();
        let body = query.compute(&mut ctx).await.unwrap();
        assert_eq!(body["schema"], "matrix.evals.overview/v1");
        assert_eq!(body["budget"]["exhausted"], json!([]));
        let metrics = body["domains"][0]["metrics"].as_array().unwrap();
        let hit = metrics
            .iter()
            .find(|metric| metric["metric"] == "evals-cache/cache_hit_ratio")
            .unwrap();
        assert!((hit["estimate"].as_f64().unwrap() - 0.5).abs() < 0.001);
        assert_eq!(hit["tier"], "session_daily");
        assert!(started.elapsed().as_millis() <= 1500);
    }

    #[tokio::test]
    async fn evals_overview_smoke() {
        fixture_overview(21).await;
    }

    #[tokio::test]
    #[ignore = "100,000 fact performance fixture"]
    async fn evals_overview_100k_sqlite() {
        fixture_overview(100_000).await;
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
    #[tokio::test]
    async fn evals_mean_overview_reports_identity_missing_on_either_delta_side() {
        use crate::server::evals::query::tests::{
            assert_identity_unavailable, mean_fixture, run_fixture,
        };

        let (fixture, registry, day) = mean_fixture().await;
        let end = day + EVAL_DAY_MS;
        let query = |from| format!("from_ms={from}&to_ms={end}");
        let covered = run_fixture::<Overview>(&fixture.state, &registry, &query(day), 0)
            .await
            .unwrap();
        let covered = &covered["domains"][0]["metrics"][0];
        assert_eq!(covered["tier"], "session_daily");
        assert_eq!(covered["estimate"], 2.0);
        assert_eq!(covered["delta"], Value::Null);
        assert_eq!(covered["delta_unavailable"], "session_identity_unavailable");

        let fallback =
            run_fixture::<Overview>(&fixture.state, &registry, &query(day - EVAL_DAY_MS), 0)
                .await
                .unwrap();
        let fallback = &fallback["domains"][0]["metrics"][0];
        assert_eq!(fallback["tier"], "daily");
        assert_identity_unavailable(fallback);
        assert_eq!(fallback["covered"][0]["from_day_ms"], day);
        assert_eq!(fallback["delta"], Value::Null);
        assert_eq!(
            fallback["delta_unavailable"],
            "session_identity_unavailable"
        );
    }
}
