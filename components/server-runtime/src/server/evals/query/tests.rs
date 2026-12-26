use std::path::Path;
use std::sync::Arc;

use cowboy_plugin_sdk::EvalMetricStatistic;
use matrix_evals_stats::{ClusterKey, ClusterSums, difference, proportion_estimate};
use serde_json::json;

use super::sql::kind;
use super::*;
use crate::store::eval_facts::{
    EVAL_DAY_MS, EVAL_HOUR_MS, Family, eval_day_start, metric_registry::RegistryMetric,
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

pub(in crate::server::evals) fn mean_registry() -> MetricRegistry {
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
    register_cache(&pack)
}

/// A program that answers like `vela`: it keeps the statement, and prints the
/// file `answer` with the status in `status`.
pub(in crate::server::evals) fn fake_vela(dir: &Path, status: u8, answer: &Value) -> Reader {
    use std::os::unix::fs::PermissionsExt as _;
    let bin = dir.join("vela");
    std::fs::write(
        &bin,
        "#!/bin/sh\ncat >> \"$3/statements\"\ncat \"$3/answer\"\nexit \"$(cat \"$3/status\")\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(dir.join("answer"), answer.to_string()).unwrap();
    std::fs::write(dir.join("status"), status.to_string()).unwrap();
    Reader::new(bin, dir.to_owned())
}

pub(in crate::server::evals) fn complete(rows: &[Value]) -> Value {
    json!({"cols": [], "coverage": "complete", "reasons": [], "rows": rows, "truncated": false})
}

/// `count` turns at `at`. Every third session is an automation, so it is in no
/// population. The others alternate between 3 of 4 and 1 of 4 tokens cached.
pub(in crate::server::evals) struct Turns {
    pub at: i64,
    pub count: usize,
}

/// The rows that Vela makes of the turns for `scan`.
fn rows(registry: &MetricRegistry, scan: &Scan, turns: &[Turns]) -> Vec<Value> {
    let index = Family::ALL.iter().position(|one| *one == Family::Turn);
    let mut all = Vec::new();
    for turns in turns {
        let segment = scan
            .segments
            .iter()
            .find(|one| (one.bounds.from_ms..one.bounds.to_ms).contains(&turns.at))
            .expect("the scan has the time of the turns");
        let from = segment.bounds.from_ms;
        let bucket = from + (turns.at - from) / segment.step * segment.step;
        for n in (0..turns.count).filter(|n| n % 3 != 2) {
            let measures = &scan.families[&Family::Turn].measures;
            let read = if n % 3 == 0 { 3 } else { 1 };
            let values = measures.iter().flat_map(|name| match *name {
                "cache_read" => [json!(1), json!(read)],
                "uncached_input" => [json!(1), json!(4 - read)],
                _ => [json!(0), Value::Null],
            });
            // The terms that count tokens have no conditions.
            let mask = registry
                .metrics()
                .filter(|metric| metric.declaration.id.contains("/cache_"))
                .flat_map(|metric| {
                    let decl = &metric.declaration;
                    let terms = std::iter::once(&decl.numerator).chain(&decl.denominator);
                    terms
                        .filter(|term| term.conditions.is_empty() && term.family == "turn")
                        .filter_map(|term| scan.bind(metric, term))
                })
                .fold(0, |mask, term| mask | term.bit);
            let mut row = vec![
                json!(kind::SUMS),
                json!(index),
                json!(0),
                json!(bucket),
                json!(format!("fixture-{n}")),
                json!(1),
                json!(mask),
                json!(if n % 2 == 0 { "codex" } else { "claude" }),
                json!(1),
            ];
            row.extend(values);
            all.push(Value::Array(row));
        }
    }
    all
}

fn prepare<Q: ReadQuery>(
    registry: &Arc<MetricRegistry>,
    query: &str,
    watermark_offset: i64,
) -> Result<(Q, Context, Instant), Failure> {
    let uri = format!("/api/test?{query}").parse().unwrap();
    let axum::extract::Query(params) =
        axum::extract::Query::<Q::Params>::try_from_uri(&uri).unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    let deadline = Instant::now() + DEADLINE;
    let ctx = Context {
        #[cfg(target_os = "linux")]
        observation: None,
        registry: Arc::clone(registry),
        scope: 7,
        budget: Budget::new(deadline),
        now,
        complete_through_ms: time::round_down(now, EVAL_HOUR_MS) + watermark_offset,
        projectors: [("turn".to_owned(), now - 5)].into(),
    };
    Ok((Q::prepare(params, registry, now)?, ctx, deadline))
}

/// Answers `query` from a store of a real `vela`.
pub(super) async fn run_with<Q: ReadQuery>(
    registry: &Arc<MetricRegistry>,
    query: &str,
    vela: &Reader,
    anchor: Option<&Anchor>,
) -> Result<Value, Failure> {
    let (query, ctx, deadline) = prepare::<Q>(registry, query, 0)?;
    http::compute(query, ctx, vela, anchor, deadline).await
}

/// Answers `query` from the rows that Vela would make of `turns`.
pub(in crate::server::evals) async fn run_fixture<Q: ReadQuery>(
    registry: &Arc<MetricRegistry>,
    query: &str,
    turns: &[Turns],
    watermark_offset: i64,
) -> Result<Value, Failure> {
    let (query, ctx, deadline) = prepare::<Q>(registry, query, watermark_offset)?;
    let rows = rows(registry, &query.scan(&ctx)?, turns);
    let dir = tempfile::tempdir().unwrap();
    let vela = fake_vela(dir.path(), 0, &complete(&rows));
    http::compute(query, ctx, &vela, None, deadline).await
}

fn today() -> i64 {
    eval_day_start(chrono::Utc::now().timestamp_millis())
}

/// Reads the turns of `windows` for one metric.
async fn read(
    metric: &RegistryMetric,
    registry: &MetricRegistry,
    windows: &[Bounds],
    turns: &[Turns],
) -> Data {
    let mut scan = Scan::new(&Filters::default()).unwrap();
    scan.metric(metric).unwrap();
    scan.windows(windows);
    let rows = rows(registry, &scan, turns);
    let dir = tempfile::tempdir().unwrap();
    let vela = fake_vela(dir.path(), 0, &complete(&rows));
    Data::read(scan, &vela, None, Instant::now() + DEADLINE)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_spent_budget_gives_no_estimate_and_says_so() {
    let day = today();
    let bounds = Bounds::new(day, day + EVAL_DAY_MS);
    let registry = cache_registry();
    let metric = registry.metric("evals-cache/cache_hit_ratio").unwrap();
    let data = read(metric, &registry, &[bounds], &[Turns { at: day, count: 3 }]).await;
    let mut budget = Budget::new(Instant::now());
    let slice = Slice {
        bounds,
        metric,
        families: &[Family::Turn],
    };
    let aggregate = slice.total(&data, &budget, None);
    let result = estimate(metric, aggregate.as_ref(), 0, &mut budget, "budget");
    assert_eq!(result.summary.estimate, None);
    assert_eq!(result.summary.ci_unavailable, Some("budget_exhausted"));
    assert_eq!(
        budget.body(),
        json!({"points": 0, "exhausted": [metric.declaration.id]})
    );
}

#[tokio::test]
async fn overlapping_windows_share_their_buckets_and_their_sessions() {
    let day = today() - EVAL_DAY_MS;
    let registry = cache_registry();
    let metric = registry.metric("evals-cache/cache_hit_ratio").unwrap();
    // `a` has both days and `b` only the second one.
    let a = Bounds::new(day, day + 2 * EVAL_DAY_MS);
    let b = Bounds::new(day + EVAL_DAY_MS, day + 2 * EVAL_DAY_MS);
    let turns = [
        Turns { at: day, count: 1 },
        Turns {
            at: day + EVAL_DAY_MS,
            count: 3,
        },
    ];
    let data = read(metric, &registry, &[a, b], &turns).await;
    let mut budget = Budget::new(Instant::now() + DEADLINE);
    let mut side = |bounds, seed| {
        let slice = Slice {
            bounds,
            metric,
            families: &[Family::Turn],
        };
        let cell = slice.total(&data, &budget, None).unwrap();
        let result = estimate(metric, Some(&cell), 0, &mut budget, seed);
        (cell, result)
    };
    let (a_cell, a_result) = side(a, "a");
    let (b_cell, b_result) = side(b, "b");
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

#[cfg(target_os = "linux")]
#[tokio::test]
async fn eval_views_slow_snapshot_preserves_the_rust_answer() {
    let view = crate::pack_views::View::test_fixture().await.unwrap();
    let day = today();
    let bounds = Bounds::new(day, day + EVAL_DAY_MS);
    let registry = cache_registry();
    let metric = registry.metric("evals-cache/cache_hit_ratio").unwrap();
    let data = read(
        metric,
        &registry,
        &[bounds],
        &[Turns { at: day, count: 12 }],
    )
    .await;
    tokio::time::pause();
    let deadline = Instant::now() + Duration::from_millis(1);
    let mut budget = Budget::new(deadline);
    let slice = Slice {
        bounds,
        metric,
        families: &[Family::Turn],
    };
    let aggregate = slice.total(&data, &budget, None).unwrap();
    let answer = |budget: &mut Budget| {
        let result = estimate(metric, Some(&aggregate), 0, budget, "same");
        json!({"summary":result.summary, "budget":budget.body()})
    };
    let expected = answer(&mut Budget::new(deadline));
    assert!(expected["summary"]["estimate"].is_number());
    {
        let mut observation = observation::Observation::new(
            &view,
            &Scope::Admin("test".into()),
            day,
            "metric",
            Arc::default(),
        );
        let (obs, _pause) = budget.snapshot(&mut observation).unwrap();
        obs.start(metric);
        obs.input["total"] = obs.total(Some(&aggregate), 0, Some("same"));
        tokio::time::advance(Duration::from_secs(2)).await;
    }
    assert!(Instant::now() > deadline);
    assert_eq!(answer(&mut budget), expected);
    tokio::time::advance(Duration::from_millis(1)).await;
    assert!(budget.timed_out());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn eval_views_timeout_with_an_aggregate_is_unavailable() {
    use super::super::metric::Metric;
    use crate::pack_views::{Comparisons, Counts, View};
    let view = View::test_fixture().await.unwrap();
    let counts = Arc::new(Comparisons::default());
    let registry = Arc::new(cache_registry());
    let (_, mut ctx, _) =
        prepare::<Metric>(&registry, "metric=evals-cache/cache_hit_ratio&window=1d", 0).unwrap();
    let day = today();
    let bounds = Bounds::new(day, day + EVAL_DAY_MS);
    let metric = registry.metric("evals-cache/cache_hit_ratio").unwrap();
    let data = read(
        metric,
        &registry,
        &[bounds],
        &[Turns { at: day, count: 12 }],
    )
    .await;
    tokio::time::pause();
    ctx.budget = Budget::new(Instant::now() + Duration::from_millis(1));
    ctx.observation = observation::Observation::new(
        &view,
        &Scope::Admin("test".into()),
        ctx.now,
        "metric",
        counts.clone(),
    );
    let slice = Slice {
        bounds,
        metric,
        families: &[Family::Turn],
    };
    let aggregate = slice.total(&data, &ctx.budget, None).unwrap();
    tokio::time::advance(Duration::from_millis(1)).await;
    assert!(ctx.observation.is_some());
    assert_eq!(counts.counts(), Counts::default());
    let result = estimate(metric, Some(&aggregate), 0, &mut ctx.budget, "late");
    assert_eq!(result.summary.ci_unavailable, Some("budget_exhausted"));
    assert!(ctx.take_comparison().is_none());
    assert_eq!(
        counts.counts(),
        Counts {
            unavailable: 1,
            ..Counts::default()
        }
    );
}
