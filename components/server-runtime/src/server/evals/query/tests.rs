use std::time::Duration;

use cowboy_plugin_sdk::EvalMetricStatistic;
use matrix_evals_stats::{ClusterKey, ClusterSums, difference, proportion_estimate};
use serde_json::json;

use super::*;
use crate::server::{Store, peer_notices};
use crate::store::eval_facts::{
    EVAL_DAY_MS, EvalFact, EvalLane, EvalRollup, EvalRollupGrain, EvalSessionRollupBudget,
    EvalsMode, Family, eval_day_start,
};

pub(in crate::server::evals) fn cache_registry() -> MetricRegistry {
    let mut pack = cache_pack();
    for metric in &mut pack.metrics {
        metric.min_units = 2;
    }
    register_cache(&pack)
}

fn cache_pack() -> cowboy_plugin_sdk::EvalMetricPack {
    serde_json::from_str(include_str!(
        "../../../../../../plugins/evals-cache/pack.json"
    ))
    .unwrap()
}

fn register_cache(pack: &cowboy_plugin_sdk::EvalMetricPack) -> MetricRegistry {
    MetricRegistry::build([(
        PackGeneration {
            id: "evals-cache".into(),
            version: "1.0.0".into(),
            generation_digest: "fixture".into(),
        },
        pack,
    )])
}

pub(in crate::server::evals) async fn mean_fixture() -> (
    crate::server::capability_exposure::test_support::Fixture,
    MetricRegistry,
    i64,
) {
    let fixture = peer_notices::tests::fixture().await;
    let store = fixture.state.store.as_ref().unwrap();
    store.set_evals_mode(EvalsMode::Monitor);
    let day = eval_day_start(chrono::Utc::now().timestamp_millis()) - EVAL_DAY_MS;
    seed_day(store, day, 12).await;
    let rollup = |bucket_start_ms| EvalRollup {
        family: Family::Turn,
        bucket_start_ms,
        dims_key: "interactive".into(),
        dims: json!({"session_origin":"interactive"}),
        n: 2,
        stats: json!({"cache_read":{"count":2,"sum":6,"sumsq":18,"min":3,"max":3}}),
    };
    store
        .upsert_eval_rollups(
            EvalRollupGrain::Daily,
            &[rollup(day - EVAL_DAY_MS), rollup(day)],
        )
        .await
        .unwrap();
    store
        .upsert_eval_rollups(EvalRollupGrain::Hourly, &[rollup(day)])
        .await
        .unwrap();
    let mut pack = cache_pack();
    let mut metric = pack
        .metrics
        .into_iter()
        .find(|metric| metric.id == "cache_hit_ratio")
        .unwrap();
    metric.id = "cache_read_per_session".into();
    metric.statistic = EvalMetricStatistic::MeanPerUnit;
    metric.denominator = None;
    metric.min_units = 2;
    pack.metrics = vec![metric];
    (fixture, register_cache(&pack), day)
}

pub(in crate::server::evals) fn assert_identity_unavailable(result: &Value) {
    assert_eq!(result.get("estimate"), Some(&Value::Null));
    assert_eq!(result.get("ci"), Some(&Value::Null));
    assert_eq!(result["ci_unavailable"], "session_identity_unavailable");
}

pub(in crate::server::evals) async fn seed_day(store: &Store, day: i64, count: usize) {
    for start in (0..count).step_by(1000) {
        let facts: Vec<_> = (start..(start + 1000).min(count))
            .map(|n| {
                let origin = if n % 3 == 2 {
                    "automation"
                } else {
                    "interactive"
                };
                let key = n % 120;
                let mut fact =
                    EvalFact::new(Family::Turn, EvalLane::Projector, day + 100, &(day, n)).unwrap();
                fact.envelope.session_id = Some(format!("fixture-{key}"));
                fact.envelope.session_created_at_ms = Some(1);
                fact.envelope.session_origin = Some(origin.into());
                fact.envelope.provider = Some(if n % 2 == 0 { "codex" } else { "claude" }.into());
                fact.measures
                    .insert("cache_read".into(), if key % 3 == 0 { 3 } else { 1 });
                fact.measures
                    .insert("uncached_input".into(), if key % 3 == 0 { 1 } else { 3 });
                fact
            })
            .collect();
        store.insert_eval_facts(&facts).await.unwrap();
    }
    assert!(
        store
            .upsert_eval_session_rollups_for_day(
                Family::Turn,
                day,
                &mut EvalSessionRollupBudget::default()
            )
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn tiers_without_units_return_no_interval() {
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let store = state.store.as_ref().unwrap();
    store.set_evals_mode(EvalsMode::Monitor);
    let now = chrono::Utc::now().timestamp_millis();
    let day = eval_day_start(now) - EVAL_DAY_MS;
    seed_day(store, day, 3).await;
    store
        .upsert_eval_rollups(
            EvalRollupGrain::Daily,
            &[
                EvalRollup {
                    family: Family::Turn,
                    bucket_start_ms: day,
                    dims_key: "interactive".into(),
                    dims: json!({"session_origin": "interactive"}),
                    n: 2,
                    stats: json!({"cache_read":{"count":2,"sum":5,"sumsq":13,"min":2,"max":3}}),
                },
                EvalRollup {
                    family: Family::Turn,
                    bucket_start_ms: day + EVAL_DAY_MS,
                    dims_key: "interactive".into(),
                    dims: json!({"session_origin": "interactive"}),
                    n: 4,
                    stats: json!({"cache_read":{"count":4,"sum":7,"sumsq":13,"min":1,"max":2}}),
                },
            ],
        )
        .await
        .unwrap();
    let mut snapshot = ReadSnapshot::begin(state, &Scope::Admin("tier-test".into()))
        .await
        .unwrap();
    let bounds = Bounds::new(day, day + 2 * EVAL_DAY_MS);
    let coverage = Coverage::read(store, &mut snapshot, &[Family::Turn], bounds)
        .await
        .unwrap();
    assert!(coverage.covers(&[Family::Turn], Bounds::new(day, day + EVAL_DAY_MS)));
    let tier = coverage.tier(&[Family::Turn], bounds);
    assert_eq!(tier, Tier::Daily);
    let mut plan = ScanPlan::default();
    plan.require(tier, &[Family::Turn], bounds);
    let mut budget = Budget::new(snapshot.deadline);
    let data = plan.read(store, &mut snapshot, &mut budget).await.unwrap();
    let registry = cache_registry();
    let metric = registry.metric("evals-cache/cache_hit_ratio").unwrap();
    let filters = Filters::default();
    let slice = Slice {
        tier,
        bounds,
        metric,
        filters: &filters,
        families: &[Family::Turn],
    };
    let aggregate = slice.total(&data, &budget, None).unwrap();
    let result = estimate(metric, Some(&aggregate), tier, 0, &mut budget, "daily");
    assert_eq!(result.summary.n_units, 0);
    assert_eq!(result.summary.estimate, Some(1.0));
    assert_eq!(result.summary.ci, None);
    assert_eq!(
        result.summary.ci_unavailable,
        Some("session_tier_not_covered")
    );
    let mut mean = metric.clone();
    mean.declaration.statistic = EvalMetricStatistic::MeanPerUnit;
    let result = estimate(&mean, Some(&aggregate), tier, 0, &mut budget, "mean");
    assert_eq!(result.summary.estimate, None);
    assert_eq!(
        result.summary.ci_unavailable,
        Some("session_identity_unavailable")
    );
}

#[tokio::test]
async fn budget_exhaustion_returns_partial_results() {
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let store = state.store.as_ref().unwrap();
    store.set_evals_mode(EvalsMode::Monitor);
    let day = eval_day_start(chrono::Utc::now().timestamp_millis());
    seed_day(store, day, 3).await;
    let mut snapshot = ReadSnapshot::begin(state, &Scope::Admin("budget-test".into()))
        .await
        .unwrap();
    let bounds = Bounds::new(day, day + EVAL_DAY_MS);
    let mut budget = Budget::new(snapshot.deadline);
    assert!(budget.charge(POINT_LIMIT - 1));
    let mut plan = ScanPlan::default();
    plan.require(Tier::SessionDaily, &[Family::Turn], bounds);
    let data = plan.read(store, &mut snapshot, &mut budget).await.unwrap();
    let registry = cache_registry();
    let metric = registry.metric("evals-cache/cache_hit_ratio").unwrap();
    let slice = Slice {
        tier: Tier::SessionDaily,
        bounds,
        metric,
        families: &[Family::Turn],
        filters: &Filters::default(),
    };
    let aggregate = slice.total(&data, &budget, None);
    let result = estimate(
        metric,
        aggregate.as_ref(),
        slice.tier,
        0,
        &mut budget,
        "budget",
    );
    assert_eq!(result.summary.estimate, None);
    assert_eq!(result.summary.ci_unavailable, Some("budget_exhausted"));
    assert_eq!(
        budget.body(),
        json!({"points": POINT_LIMIT, "exhausted": [metric.declaration.id]})
    );
}

#[tokio::test]
async fn evals_shared_scan_population_and_clustered_comparison() {
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let store = state.store.as_ref().unwrap();
    store.set_evals_mode(EvalsMode::Monitor);
    let day = eval_day_start(chrono::Utc::now().timestamp_millis()) - EVAL_DAY_MS;
    seed_day(store, day, 1).await;
    seed_day(store, day + EVAL_DAY_MS, 3).await;
    let mut snapshot = ReadSnapshot::begin(state, &Scope::Admin("cluster-test".into()))
        .await
        .unwrap();
    let mut budget = Budget::new(Instant::now() + Duration::from_secs(10));
    let a = Bounds::new(day, day + EVAL_DAY_MS);
    let b = Bounds::new(day + EVAL_DAY_MS, day + 2 * EVAL_DAY_MS);
    let mut plan = ScanPlan::default();
    for bounds in [a, b, a, b] {
        plan.require(Tier::SessionDaily, &[Family::Turn], bounds);
    }
    let data = plan.read(store, &mut snapshot, &mut budget).await.unwrap();
    assert_eq!(budget.body()["points"], 4);
    let registry = cache_registry();
    let metric = registry.metric("evals-cache/cache_hit_ratio").unwrap();
    let filters = Filters::parse(RawFilters {
        session_origin: Some("all".into()),
        ..RawFilters::default()
    })
    .unwrap();
    let slice = Slice {
        tier: Tier::SessionDaily,
        bounds: a,
        metric,
        families: &[Family::Turn],
        filters: &filters,
    };
    let a_cell = slice.total(&data, &budget, None).unwrap();
    let b_cell = Slice { bounds: b, ..slice }
        .total(&data, &budget, None)
        .unwrap();
    let a_one = estimate(metric, Some(&a_cell), slice.tier, 0, &mut budget, "a-one");
    assert_eq!(a_one.summary.ci_unavailable, Some("insufficient_units"));
    let mut a_cell = a_cell;
    // Adding one valid exposure gives both sides a CI while keeping two
    // overlapping session incarnations.
    a_cell.merge(
        Slice { bounds: b, ..slice }
            .total(&data, &budget, None)
            .unwrap(),
    );
    let a_result = estimate(metric, Some(&a_cell), slice.tier, 0, &mut budget, "a");
    let b_result = estimate(metric, Some(&b_cell), slice.tier, 0, &mut budget, "b");
    assert_eq!(b_result.summary.n_units, 2);
    assert_eq!(b_result.summary.estimate, Some(0.5));
    assert_eq!(
        a_cell.shared_units(&b_cell, EvalMetricStatistic::Proportion),
        2
    );
    let cluster = |n, numerator, denominator| ClusterSums {
        key: ClusterKey {
            session_id: format!("fixture-{n}"),
            session_created_at_ms: 1,
        },
        numerator,
        denominator,
    };
    let manual = difference(
        &proportion_estimate(&[cluster(0, 6., 8.), cluster(1, 1., 4.)]),
        &proportion_estimate(&[cluster(0, 3., 4.), cluster(1, 1., 4.)]),
    );
    let (actual, _) = compare(
        metric,
        SideEstimate {
            totals: Some(&a_cell),
            estimate: &a_result,
        },
        SideEstimate {
            totals: Some(&b_cell),
            estimate: &b_result,
        },
        &mut budget,
        "delta",
    );
    assert_eq!(actual.estimate, manual.absolute.estimate);
    assert_eq!(actual.ci, manual.absolute.ci);
}

pub(in crate::server::evals) async fn query_fixture()
-> crate::server::capability_exposure::test_support::Fixture {
    let fixture = peer_notices::tests::fixture().await;
    let store = fixture.state.store.as_ref().unwrap();
    store.set_evals_mode(EvalsMode::Monitor);
    seed_day(
        store,
        eval_day_start(chrono::Utc::now().timestamp_millis()),
        12,
    )
    .await;
    fixture
}

pub(in crate::server::evals) async fn run_fixture<Q: ReadQuery>(
    state: &AppState,
    registry: &MetricRegistry,
    query: &str,
    watermark_offset: i64,
) -> Result<Value, Failure> {
    let uri = format!("/api/test?{query}").parse().unwrap();
    let axum::extract::Query(params) =
        axum::extract::Query::<Q::Params>::try_from_uri(&uri).unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    let query = Q::prepare(params, registry, now)?;
    let scope = Scope::Admin(format!("test-{query_name}", query_name = Q::NAME));
    let mut snapshot = ReadSnapshot::begin(state, &scope).await?;
    snapshot.complete_through_ms += watermark_offset;
    let budget = Budget::new(snapshot.deadline);
    query
        .compute(&mut Context {
            state,
            registry,
            scope: &scope,
            snapshot: &mut snapshot,
            budget,
            now,
            store: state.store.as_ref().unwrap(),
        })
        .await
}
