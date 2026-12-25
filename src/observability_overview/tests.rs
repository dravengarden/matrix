use super::comparison::ComparisonStatus;
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

const GOLDEN: &str = include_str!("../../contracts/frontend-performance-report.fixture.json");

fn range(from: i64, to: i64) -> ResolvedTimeRange {
    query::TimeRangeQuery {
        from_ms: Some(&from.to_string()),
        to_ms: Some(&to.to_string()),
        window: None,
    }
    .resolve(to, query::DIAGNOSTICS_TIME_RANGE_LIMITS)
    .unwrap()
}

fn resolve(raw: OverviewQuery) -> ResolvedOverviewQuery {
    raw.resolve(fixture()["to_ms"].as_i64().unwrap()).unwrap()
}

fn build_label(rank: impl std::fmt::Display) -> String {
    format!("cowboy-v{rank}")
}

/// The build comparison stores only the rank of each build.
fn fixture() -> Value {
    let mut fixture: Value = serde_json::from_str(GOLDEN).unwrap();
    for case in fixture["build_comparison"].as_array_mut().unwrap() {
        let expected = case["expected"].as_array_mut().unwrap();
        let mut rows: Vec<_> = expected
            .iter_mut()
            .flat_map(|day| day["regressions"].as_array_mut().unwrap())
            .collect();
        for row in &mut rows {
            row["build"] = build_label(row["build"].as_str().unwrap()).into();
        }
        for row in case["days"].as_array_mut().unwrap() {
            row["build"] = build_label(row["build"].as_str().unwrap()).into();
        }
    }
    fixture
}

fn fixture_points() -> Vec<Point> {
    fixture()["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            let instrument = item["event"].as_str().unwrap();
            parse_point(
                item["observed_ms"].as_i64().unwrap(),
                &serde_json::from_value(item["attributes"].clone()).unwrap(),
                instrument,
                operation(instrument).unwrap(),
                &item["metric"],
            )
            .unwrap()
        })
        .collect()
}

fn fixture_performance() -> (i64, i64, Performance) {
    let fixture = fixture();
    let from = fixture["from_ms"].as_i64().unwrap();
    let to = fixture["to_ms"].as_i64().unwrap();
    let points = fixture_points();
    // Assemble the same rolling slices as the disk reader, including
    // retries at a different UTC hour than their original observation.
    let evidence: Vec<_> = slices(from, to, to)
        .iter()
        .map(|slice| {
            Arc::new(Evidence {
                points: points
                    .iter()
                    .filter(|p| p.at >= slice.from && p.at < slice.to)
                    .cloned()
                    .collect(),
                ..Default::default()
            })
        })
        .collect();
    (
        from,
        to,
        aggregate(
            &evidence,
            &range(from, to),
            BTreeSet::new(),
            &OverviewFilters::default(),
        ),
    )
}

#[test]
fn golden_parity_with_frontend_performance_report() {
    let (_, _, performance) = fixture_performance();
    assert!(performance.issues.is_empty());
    let golden = fixture();
    let expected = golden["expected"].as_array().unwrap();
    assert_eq!(performance.rows.len(), expected.len());
    for expected in expected {
        let row = performance
            .rows
            .iter()
            .map(|row| serde_json::to_value(row).unwrap())
            .find(|row| {
                [
                    "operation",
                    "milestone",
                    "platform",
                    "surface",
                    "engine",
                    "build",
                    "source",
                    "outcome",
                ]
                .iter()
                .all(|key| row[key] == expected[key])
            })
            .expect("same closed grouping");
        for key in [
            "sample_count",
            "delivery_ratio",
            "p50_upper_ms",
            "p95_upper_ms",
        ] {
            if expected[key].is_number() {
                assert_eq!(row[key].as_f64(), expected[key].as_f64(), "{key}: {row}");
            } else {
                assert_eq!(row[key], expected[key], "{key}");
            }
        }
        assert_eq!(row["coverage_status"], "valid");
        let trend_count: u64 = row["trend"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p[1].as_u64().unwrap())
            .sum();
        assert_eq!(trend_count, row["sample_count"].as_u64().unwrap());
        assert!(!row.to_string().contains("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"));
        if row["operation"] == "session.switch" && row["milestone"] == "first_screen"
            || row["milestone"] == "active"
        {
            assert_eq!(row["budget_status"], "breach");
        }
        if row["outcome"] == "timeout" || row["engine"] == "webkit" {
            assert_eq!(row["budget_status"], "observed");
        }
    }
}

fn retained_fixture_entry(row: &Value, at: i64) -> Entry {
    use opentelemetry_proto::tonic::common::v1::{AnyValue, KeyValue, any_value};
    use opentelemetry_proto::tonic::metrics::v1::HistogramDataPoint;
    let mut point: HistogramDataPoint =
        serde_json::from_value(row["metric"]["histogram"]["dataPoints"][0].clone()).unwrap();
    point.attributes = row["attributes"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(key, value)| {
            let value = if let Some(value) = value.as_str() {
                any_value::Value::StringValue(value.into())
            } else {
                any_value::Value::IntValue(value.as_i64().unwrap())
            };
            KeyValue {
                key: key.clone(),
                value: Some(AnyValue { value: Some(value) }),
                ..Default::default()
            }
        })
        .collect();
    Entry::legacy(
        &json!({
            "signal":"metrics",
            "resource":{"attributes":[{"key":"service.name","value":{"stringValue":"cowboy-web"}}]},
            "name":row["event"], "unit":"s",
            "point":{"histogram":point,"aggregation_temporality":1},
        }),
        at,
    )
    .unwrap()
}

#[test]
fn sqlite_hour_cache_reads_live_edges_and_reuses_closed_hours() {
    let fixture = fixture();
    let from = fixture["from_ms"].as_i64().unwrap();
    let now = fixture["to_ms"].as_i64().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open(dir.path().join("performance"), true).unwrap();
    let rows = fixture["items"].as_array().unwrap();
    let mut entries: Vec<_> = rows
        .iter()
        .map(|row| retained_fixture_entry(row, row["observed_ms"].as_i64().unwrap()))
        .collect();
    entries.push(retained_fixture_entry(&rows[0], from - 1));
    store.append(&entries, now).unwrap();
    let cache = Mutex::new(HourCache::default());
    let (first, summary) = read_performance(
        &store,
        &cache,
        &range(from, now),
        now,
        &OverviewFilters::default(),
    )
    .unwrap();
    assert!(first.issues.is_empty(), "{:?}", first.issues);
    assert_eq!(summary.oldest_record_ms, Some(from - 1));
    let closed = cache.lock().get(2 * HOUR_MS).unwrap();
    let first_screen = |performance: &Performance| {
        performance
            .rows
            .iter()
            .find(|row| row.labels.milestone == "first_screen" && row.labels.engine == "blink")
            .map(|row| row.sample_count)
            .unwrap()
    };
    assert_eq!(first_screen(&first), 42);
    // The original first-screen/end samples at the leading edge leave
    // the rolling window, a new sample arrives exactly on the right edge.
    let later = now + 2_000;
    let new: Vec<_> = ["end", "first_screen"]
        .into_iter()
        .map(|milestone| {
            let mut row = rows
                .iter()
                .find(|row| {
                    row["event"] == crate::otlp::SESSION_SWITCH_DURATION
                        && row["attributes"]["milestone"] == milestone
                        && row["attributes"]["sequence"] == 1
                        && row["attributes"]["page"] == "a".repeat(32)
                })
                .unwrap()
                .clone();
            row["attributes"]["page"] = "e".repeat(32).into();
            retained_fixture_entry(&row, later)
        })
        .collect();
    store.append(&new, later).unwrap();
    let (second, _) = read_performance(
        &store,
        &cache,
        &range(from + 2_000, later),
        later,
        &OverviewFilters::default(),
    )
    .unwrap();
    assert!(second.issues.is_empty(), "{:?}", second.issues);
    assert_eq!(first_screen(&second), 42); // 42 - 16 + 16
    assert!(Arc::ptr_eq(
        &closed,
        &cache.lock().get(2 * HOUR_MS).unwrap()
    ));
    let row = second
        .rows
        .iter()
        .find(|row| row.labels.milestone == "first_screen")
        .unwrap();
    assert_eq!(row.trend.as_ref().unwrap().last().unwrap().1, 16);
    assert_eq!(
        row.trend
            .as_ref()
            .unwrap()
            .iter()
            .map(|(_, count, _)| *count)
            .sum::<u64>(),
        42
    );
    // Rotation/retention counters are part of the cache identity.
    let mut summary = store.summary().unwrap();
    summary.capacity_evicted_segments += 1;
    cache.lock().prepare(&summary, later);
    assert!(cache.lock().entries.is_empty());
}

#[test]
fn exact_hour_boundaries_and_live_edges_at_utc_day_rollover() {
    for duration in [HOUR_MS, DAY_MS, 7 * DAY_MS, 30 * DAY_MS] {
        let now = 35 * DAY_MS + 123_456;
        let from = now - duration;
        let ranges = slices(from, now, now);
        assert_eq!(ranges.last().unwrap().from, from);
        assert_eq!(ranges[0].to, now + 1);
        assert!(!ranges[0].closed && !ranges.last().unwrap().closed);
        for pair in ranges.windows(2) {
            assert_eq!(pair[0].from, pair[1].to);
        }
        assert_eq!(
            ranges
                .iter()
                .map(|slice| slice.to - slice.from)
                .sum::<i64>(),
            now + 1 - from
        );
        assert!(
            ranges
                .iter()
                .filter(|slice| slice.closed)
                .all(|slice| slice.from % HOUR_MS == 0 && slice.to - slice.from == HOUR_MS)
        );
    }
    assert_eq!(CLOSE_GRACE_MS, 10_000);
    let hour = 40 * DAY_MS;
    assert!(
        !slices(
            hour,
            hour + HOUR_MS - 1,
            hour + HOUR_MS + CLOSE_GRACE_MS - 1
        )[0]
        .closed
    );
    assert!(slices(hour, hour + HOUR_MS - 1, hour + HOUR_MS + CLOSE_GRACE_MS)[0].closed);
}

/// (bucket upper bound in ms, samples) pairs.
fn histogram(counts: &[(f64, u64)]) -> Histogram {
    let mut buckets = vec![0; crate::otlp::PERFORMANCE_TEST_BOUNDS.len() + 1];
    for (edge, count) in counts {
        let index = crate::otlp::PERFORMANCE_TEST_BOUNDS
            .iter()
            .position(|bound| *bound * 1000. == *edge)
            .unwrap();
        buckets[index] = *count;
    }
    Histogram {
        modern: true,
        buckets,
    }
}

const DELIVERED: Certainty = Certainty {
    consistent: true,
    unseen: Some(0),
};

fn first_screen_labels() -> Labels {
    fixture_points()
        .into_iter()
        .find(|point| point.labels.milestone == "first_screen")
        .unwrap()
        .labels
}

#[test]
fn production_verdicts_are_coverage_sample_and_population_gated() {
    let labels = first_screen_labels();
    let blink = budget(&labels).unwrap();
    let verdict = |edge: f64, count: u64, coverage, certainty| {
        budget_verdict(
            Some(blink),
            &histogram(&[(edge, count)]),
            coverage,
            certainty,
        )
    };
    let valid = CoverageStatus::Valid;
    assert_eq!(verdict(100., 20, valid, DELIVERED), BudgetStatus::Pass);
    assert_eq!(verdict(150., 20, valid, DELIVERED), BudgetStatus::Warn);
    assert_eq!(verdict(200., 20, valid, DELIVERED), BudgetStatus::Breach);
    assert_eq!(
        verdict(100., 19, valid, DELIVERED),
        BudgetStatus::InsufficientSamples
    );
    for uncertain in [
        Certainty::default(),
        Certainty {
            unseen: None,
            ..DELIVERED
        },
        Certainty {
            consistent: false,
            ..DELIVERED
        },
    ] {
        assert_eq!(
            verdict(200., 20, CoverageStatus::Incomplete, uncertain),
            BudgetStatus::Incomplete
        );
    }
    let mut other = labels.clone();
    other.outcome = "failed";
    assert!(budget(&other).is_none());
    other.outcome = "completed";
    other.engine = "gecko";
    assert!(budget(&other).is_none());
    // Mobile Blink has no budgets; it does not borrow the ones of Desktop.
    other.engine = "blink";
    other.surface = "mobile";
    assert!(budget(&other).is_none());
    other.surface = "desktop";
    other.source = "network";
    assert!(budget(&other).is_none());
}

#[test]
fn low_delivery_keeps_a_breach_that_the_missing_samples_cannot_undo() {
    let labels = first_screen_labels();
    let blink = budget(&labels).unwrap();
    let verdict = |over: u64, unseen: u64| {
        budget_verdict(
            Some(blink),
            &histogram(&[(100., 40 - over), (200., over)]),
            CoverageStatus::Incomplete,
            Certainty {
                consistent: true,
                unseen: Some(unseen),
            },
        )
    };
    // 6 slow of 40 delivered: still over 5% with 60 fast missing samples
    // (6 of 100), no longer with 80 (6 of 120 is exactly the 5% tail).
    assert_eq!(verdict(6, 60), BudgetStatus::Breach);
    assert_eq!(verdict(6, 80), BudgetStatus::Incomplete);
    assert_eq!(verdict(2, 0), BudgetStatus::Incomplete);
}

#[test]
fn webkit_surfaces_have_their_own_budgets_and_recurring_stalls_breach_on_each() {
    let mut labels = first_screen_labels();
    labels.engine = "webkit";
    let mut limits = BTreeSet::new();
    for (surface, platform) in [("desktop", "macos"), ("mobile", "ios"), ("tablet", "ios")] {
        labels.surface = surface;
        labels.platform = platform;
        labels.operation = "session.switch";
        labels.milestone = "shell";
        labels.source = "memory";
        let shell = budget(&labels).unwrap();
        assert_eq!(shell.id, "PERF-PROD-01-WEBKIT");
        assert_eq!(shell.pass_p95_ms, 33.);
        limits.insert(shell.breach_p95_ms.unwrap() as u64);
        labels.operation = "transcript.scrollback";
        labels.milestone = "mount_wait";
        labels.source = "unknown";
        assert!(budget(&labels).is_some());
        labels.operation = "ui.response";
        labels.milestone = "paint";
        labels.context = BTreeMap::from([("kind", "overlay"), ("trigger", "touch")]);
        assert_eq!(budget(&labels).unwrap().pass_p95_ms, 50.);
        labels.context.insert("kind", "action");
        assert!(budget(&labels).is_none());
        labels.context.clear();
        labels.operation = "main_thread_stall";
        labels.milestone = "boot";
        assert!(budget(&labels).is_none());
        labels.milestone = "active";
        let stall = budget(&labels).unwrap();
        // Two stalls among a handful of samples, whatever the delivery.
        for coverage in [CoverageStatus::Valid, CoverageStatus::Incomplete] {
            let verdict = |over: u64, consistent: bool| {
                let samples = histogram(&[(75., 3), (750., over)]);
                let certainty = Certainty {
                    consistent,
                    unseen: None,
                };
                budget_verdict(Some(stall), &samples, coverage, certainty)
            };
            assert_eq!(verdict(2, true), BudgetStatus::Breach);
            assert_ne!(verdict(1, true), BudgetStatus::Breach);
            assert_ne!(verdict(2, false), BudgetStatus::Breach);
        }
        // An ordinary day is over the product target, so it is not a pass.
        assert_eq!(
            budget_verdict(
                Some(stall),
                &histogram(&[(75., 90), (150., 10)]),
                CoverageStatus::Valid,
                DELIVERED
            ),
            BudgetStatus::Warn
        );
    }
    assert_eq!(limits, BTreeSet::from([200, 250]));
}

/// The closed aggregates of `day` and the days before it in the window.
fn comparison_builds(case: &Value, day: &str) -> Vec<BuildSamples> {
    let date = |value: &str| value[8..].parse::<i64>().unwrap();
    let text = |value: &Value| -> &'static str { value.as_str().unwrap().to_owned().leak() };
    let labels = &case["labels"];
    let mut builds = BTreeMap::<String, BuildSamples>::new();
    for row in case["days"].as_array().unwrap() {
        let at = date(text(&row["day"]));
        if at > date(day) || at <= date(day) - BUDGETS.build_comparison.window_days {
            continue;
        }
        let buckets = text(&row["bucket_counts"])
            .split(',')
            .map(|count| count.parse().unwrap())
            .collect();
        let histogram = Histogram {
            modern: true,
            buckets,
        };
        let name = text(&row["build"]);
        let build = builds.entry(name.into()).or_insert_with(|| BuildSamples {
            labels: Labels {
                operation: text(&labels["operation"]),
                milestone: text(&labels["milestone"]),
                platform: text(&labels["platform"]),
                surface: text(&labels["surface"]),
                engine: text(&labels["engine"]),
                build: name.into(),
                source: text(&labels["source"]),
                outcome: text(&labels["outcome"]),
                context: ["kind", "trigger"]
                    .into_iter()
                    .filter(|key| labels[key].is_string())
                    .map(|key| (key, text(&labels[key])))
                    .collect(),
            },
            histogram: Histogram {
                modern: true,
                buckets: vec![0; histogram.buckets.len()],
            },
            current: false,
            delivery_ratio: Some(0.78),
            complete: true,
        });
        assert!(build.histogram.add(&histogram));
        build.current |= at == date(day);
    }
    builds.into_values().collect()
}

#[test]
fn build_comparison_flags_the_24_december_builds_and_no_ordinary_one() {
    let fixture = fixture();
    for case in fixture["build_comparison"].as_array().unwrap() {
        for expected in case["expected"].as_array().unwrap() {
            let day = expected["day"].as_str().unwrap();
            let found = compare_builds(comparison_builds(case, day).into_iter());
            let count = |status| found.iter().filter(|build| build.status == status).count();
            assert_eq!(
                json!({
                    "regression": count(ComparisonStatus::Regression),
                    "no_change_detected": count(ComparisonStatus::NoChangeDetected),
                    "insufficient_evidence": count(ComparisonStatus::InsufficientEvidence),
                }),
                expected["counts"],
                "{} {day}",
                case["name"]
            );
            let regressions: Vec<_> = found
                .iter()
                .filter(|build| build.status == ComparisonStatus::Regression)
                .map(|build| {
                    let over: Vec<_> = build.slower.iter().map(|s| s.over_ms as u64).collect();
                    json!({"build":build.labels.build, "over_ms":over})
                })
                .collect();
            assert_eq!(json!(regressions), expected["regressions"], "{day}");
        }
    }
}

#[test]
fn build_comparison_uses_seven_days_and_reports_builds_of_the_last_one() {
    let to = 40 * DAY_MS;
    let point = |build: u64, age: i64, edge: f64| {
        let mut point = fixture_points()
            .into_iter()
            .find(|point| point.labels.milestone == "active")
            .unwrap();
        point.at = to - age;
        point.labels.build = build_label(build);
        point.histogram = histogram(&[(edge, 40)]);
        point
    };
    let compare = |points: Vec<Point>| {
        let evidence = [Arc::new(Evidence {
            points,
            ..Default::default()
        })];
        aggregate(
            &evidence,
            &range(to - 30 * DAY_MS, to),
            BTreeSet::from(["requested_window_precedes_retained_evidence".into()]),
            &OverviewFilters::default(),
        )
        .comparisons
    };
    let earlier = |age: i64| {
        (1..=3)
            .map(|build| point(build, age, 75.))
            .collect::<Vec<_>>()
    };
    let mut points = earlier(2 * DAY_MS);
    points.push(point(4, HOUR_MS, 750.));
    let found = compare(points);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].labels.build, build_label(4));
    assert_eq!(found[0].status, ComparisonStatus::Regression);
    // The same builds, last seen before the comparison window began.
    let mut points = earlier(8 * DAY_MS);
    points.push(point(4, HOUR_MS, 750.));
    let found = compare(points);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].status, ComparisonStatus::InsufficientEvidence);
}

#[test]
fn overview_exposes_bounded_build_regressions_within_the_filters() {
    let fixture = fixture();
    let cases = fixture["build_comparison"].as_array().unwrap();
    let builds = cases
        .iter()
        .flat_map(|case| comparison_builds(case, "2026-12-24"));
    let mut data = cached_fixture();
    data.performance.comparisons = compare_builds(builds);
    let mobile = data.view(&resolve(OverviewQuery {
        surface: Some("mobile".into()),
        ..Default::default()
    }));
    assert_eq!(mobile["build_comparison"]["regression"], 3);
    let rows = mobile["build_regressions"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["build"], build_label(1_798_101_957));
    assert_eq!(rows[0]["operation"], "main_thread_stall");
    // 78% delivery marks the evidence and does not hide the regression.
    assert_eq!(rows[0]["coverage_status"], "incomplete");
    assert_eq!(rows[0]["sample_count"], 221);
    let slowest = &rows[0]["slower"][2];
    assert_eq!(slowest["over_ms"], 500.);
    assert_eq!(slowest["samples"], 15);
    assert_eq!(slowest["previous_samples"], 0);
    assert!(slowest["p_value"].as_f64().unwrap() < 1e-15);
    let stalls = data.view(&resolve(OverviewQuery {
        operation: Some("main_thread_stall".into()),
        build: Some(build_label(1_798_097_025)),
        ..Default::default()
    }));
    assert_eq!(stalls["build_regressions"].as_array().unwrap().len(), 2);
    data.performance.comparisons = data
        .performance
        .comparisons
        .iter()
        .filter(|row| row.status == ComparisonStatus::Regression)
        .cycle()
        .take(40)
        .cloned()
        .collect();
    let full = data.view(&resolve(OverviewQuery::default()));
    let shown = full["build_regressions"].as_array().unwrap().len();
    assert!(shown <= 6);
    assert_eq!(full["omitted_build_regressions"], 40 - shown);
    assert!(serde_json::to_vec(&full).unwrap().len() <= 10 * 1024);
}

#[test]
fn conflicting_retry_and_incomplete_window_suppress_percentiles() {
    let (_, to, _) = fixture_performance();
    let from = to - DAY_MS;
    let mut points = fixture_points();
    let mut conflict = points
        .iter()
        .find(|p| p.labels.milestone == "first_screen")
        .unwrap()
        .clone();
    conflict.histogram.buckets[0] += 1;
    points.push(conflict);
    let performance = aggregate(
        &[Arc::new(Evidence {
            points,
            ..Default::default()
        })],
        &range(from, to),
        BTreeSet::new(),
        &OverviewFilters::default(),
    );
    assert!(performance.cohort_issues[&("desktop", "blink")].contains("inconsistent_delivery"));
    let slo = performance
        .rows
        .iter()
        .find(|row| row.labels.milestone == "first_screen")
        .unwrap();
    assert_eq!(slo.coverage_status, CoverageStatus::Incomplete);
    assert_eq!(slo.budget_status, BudgetStatus::Incomplete);
    assert_eq!(slo.p95_upper_ms, None);
}

#[test]
fn frontend_performance_coalesced_context_batches_keep_distinct_histograms() {
    // The Web encoder coalesces by the complete closed labels, so a
    // single operation/page/sequence can have multiple context points
    // of the same milestone/outcome/source. A retry still contributes
    // each distinct point exactly once.
    let input = fixture();
    let from = input["from_ms"].as_i64().unwrap();
    let to = input["to_ms"].as_i64().unwrap();
    let base = input["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| {
            item["event"] == "cowboy.client.performance.main_thread_stall.duration"
                && item["attributes"]["milestone"] == "end"
        })
        .unwrap();
    let make = |instrument: &str, dimensions: &[(&str, &str)], count: u64, bucket: usize| {
        let mut attrs = base["attributes"].clone();
        for (key, value) in [
            ("sequence", 1),
            ("begun", 20),
            ("begun_before", 0),
            ("ended", 20),
            ("dropped_active", 0),
            ("dropped_active_before", 0),
            ("dropped_buffer", 0),
            ("dropped_buffer_before", 0),
            ("pending", 0),
            ("pending_before", 0),
        ] {
            attrs[key] = json!(value);
        }
        for (key, value) in dimensions {
            attrs[*key] = json!(value);
        }
        let mut metric = base["metric"].clone();
        metric["name"] = json!(instrument);
        let point = &mut metric["histogram"]["dataPoints"][0];
        point["count"] = json!(count);
        let mut buckets = vec![0; crate::otlp::PERFORMANCE_TEST_BOUNDS.len() + 1];
        buckets[bucket] = count;
        point["bucketCounts"] = json!(buckets);
        parse_point(
            from + 1000,
            &serde_json::from_value(attrs).unwrap(),
            instrument,
            operation(instrument).unwrap(),
            &metric,
        )
        .unwrap()
    };
    let stall = "cowboy.client.performance.main_thread_stall.duration";
    let response = "cowboy.client.performance.ui_response.duration";
    let context = |interaction: &'static str, detector: &'static str| {
        [
            ("milestone", "context"),
            ("interaction", interaction),
            ("mounted", "1-49"),
            ("ws_messages", "1-4"),
            ("react_commits", "0"),
            ("stream", "inactive"),
            ("visibility", "visible"),
            ("detector", detector),
        ]
    };
    let mut points = vec![
        make(stall, &[], 20, 12),
        make(stall, &context("idle", "heartbeat"), 10, 12),
        make(stall, &context("scroll", "frame_gap"), 10, 6),
        make(response, &[("kind", "overlay"), ("trigger", "key")], 10, 5),
        make(response, &[("kind", "view"), ("trigger", "pointer")], 10, 8),
    ];
    points.extend(points.clone());
    let performance = aggregate(
        &[Arc::new(Evidence {
            points,
            ..Default::default()
        })],
        &range(from, to),
        BTreeSet::new(),
        &OverviewFilters::default(),
    );
    assert!(
        performance.cohort_issues.is_empty(),
        "{:?}",
        performance.cohort_issues
    );
    assert_eq!(performance.rows.len(), 5);
    for row in &performance.rows {
        assert_eq!(row.coverage_status, CoverageStatus::Valid);
        assert_eq!(row.delivery_ratio, Some(1.0));
        assert_eq!(
            serde_json::to_value(&row.delivery).unwrap()["delivered_ends"],
            20
        );
        assert_eq!(
            row.sample_count,
            if row.labels.operation == "main_thread_stall" && row.labels.milestone == "end" {
                20
            } else {
                10
            }
        );
    }
}

fn cached_fixture() -> OverviewData {
    let (from, to, performance) = fixture_performance();
    OverviewData {
        range: range(from, to),
        performance,
        anomaly_rollups: vec![],
        omitted_anomaly_rollups: 0,
        ui_coverage: json!({}),
        runtime_incidents: vec![],
        runtime_incidents_truncated: false,
        omitted_runtime_incidents: 0,
        storage: json!({}),
        sqlite: json!({}),
        pilot: json!({}),
        cacheable: true,
    }
}

#[tokio::test]
async fn overview_cache_unfiltered_single_flight_refresh_scope_and_error_retry() {
    let cache = Arc::new(ObservabilityOverviewCache::new());
    let key = (
        PrincipalScope::Product("a".into()),
        PresetWindow::Day,
        MemorySchema::Legacy,
    );
    let computations = Arc::new(AtomicUsize::new(0));
    let work = || {
        let computations = Arc::clone(&computations);
        async move {
            computations.fetch_add(1, Ordering::Relaxed);
            tokio::time::sleep(Duration::from_millis(10)).await;
            Ok(cached_fixture())
        }
    };
    let (a, b) = tokio::join!(
        cache.get(key.clone(), false, work()),
        cache.get(key.clone(), true, work())
    );
    let a = a.unwrap();
    assert!(Arc::ptr_eq(&a, &b.unwrap()));
    assert_eq!(computations.load(Ordering::Relaxed), 1);
    let blink = a.view(&resolve(OverviewQuery {
        engine: Some("blink".into()),
        ..Default::default()
    }));
    let webkit = a.view(&resolve(OverviewQuery {
        engine: Some("webkit".into()),
        include_trends: true,
        ..Default::default()
    }));
    assert_eq!(blink["slo_rows"].as_array().unwrap().len(), 5);
    assert!(blink["slo_rows"][0].get("trend").is_none());
    assert_eq!(webkit["slo_rows"].as_array().unwrap().len(), 1);
    assert!(webkit["slo_rows"][0]["trend"].is_array());
    assert!(Arc::ptr_eq(
        &a,
        &cache.get(key.clone(), true, work()).await.unwrap()
    ));
    assert_eq!(computations.load(Ordering::Relaxed), 1);
    cache.entries.lock().back_mut().unwrap().started = Some(Instant::now() - REFRESH_INTERVAL);
    assert!(!Arc::ptr_eq(
        &a,
        &cache.get(key.clone(), true, work()).await.unwrap()
    ));
    assert_eq!(computations.load(Ordering::Relaxed), 2);
    let other = (
        PrincipalScope::Product("b".into()),
        PresetWindow::Day,
        MemorySchema::Legacy,
    );
    assert!(
        cache
            .get(other.clone(), false, async { Err(ReadError::Unavailable) })
            .await
            .is_err()
    );
    assert!(cache.get(other, false, work()).await.is_ok());
    assert_eq!(computations.load(Ordering::Relaxed), 3);
    cache
        .entries
        .lock()
        .iter_mut()
        .find(|entry| entry.key == key)
        .unwrap()
        .cached
        .as_mut()
        .unwrap()
        .0 = Instant::now() - TTL;
    assert!(cache.get(key, false, work()).await.is_ok());
    assert_eq!(computations.load(Ordering::Relaxed), 4);
}

#[test]
fn response_caps_are_separate_from_rum_evidence_and_query_enums_are_closed() {
    for raw in [
        json!({"surface":"tablet"}),
        json!({"engine":"unknown"}),
        json!({"budget_status":"healthy"}),
    ] {
        assert!(
            serde_json::from_value::<OverviewQuery>(raw)
                .unwrap()
                .resolve(2 * DAY_MS)
                .is_err()
        );
    }
    assert!(serde_json::from_value::<OverviewQuery>(json!({"owner":"foreign"})).is_err());
    let mut data = cached_fixture();
    let row = data.performance.rows[0].clone();
    let summary = RowSummary {
        labels: row.labels.clone(),
        budget_status: row.budget_status,
        coverage_status: row.coverage_status,
    };
    data.performance.rows = vec![row; 100];
    data.performance.summaries = vec![summary; 100];
    data.ui_coverage = json!({"truncated":true,"issues":["scan_byte_budget_exhausted"]});
    data.runtime_incidents_truncated = true;
    data.omitted_runtime_incidents = 5;
    let report = data.view(&resolve(OverviewQuery::default()));
    assert!(serde_json::to_vec(&report).unwrap().len() <= 10 * 1024);
    assert!(report["slo_rows"].as_array().unwrap().len() <= 24);
    assert!(report["omitted_slo_rows"].as_u64().unwrap() >= 76);
    assert_eq!(report["matched_slo_rows"], 100);
    assert_eq!(report["local_query_complete"], true);
    assert_eq!(report["coverage_status"], "valid");
    assert_eq!(report["response_budget_exhausted"], true);
    assert_eq!(report["runtime_incidents_truncated"], true);
    assert_eq!(report["ui_anomalies"]["truncated"], true);
    assert_eq!(report["issues"], json!([]));
    assert_eq!(report["truncated"], false);
    assert!(report["next_hint"].is_string());
}

#[test]
fn analytical_population_counts_and_coverage_are_invariant_before_cohort_filters_and_caps() {
    let (from, to, _) = fixture_performance();
    let mut data = cached_fixture();
    let mut points = Vec::new();
    // One complete population per build; give the oldest an uncovered
    // cohort. Filtering out its incomplete verdict must not hide it.
    for build in 1..=10 {
        let mut cohort = fixture_points();
        for point in &mut cohort {
            point.labels.build = build_label(build);
            if build == 10 && point.labels.engine == "blink" {
                point.delivery = None;
            }
        }
        points.extend(cohort);
    }
    let evidence = [Arc::new(Evidence {
        points,
        ..Default::default()
    })];
    let range = range(from, to);
    data.performance = aggregate(
        &evidence,
        &range,
        BTreeSet::new(),
        &OverviewFilters::default(),
    );
    let all = data.view(&resolve(OverviewQuery::default()));
    assert_eq!(all["coverage_status"], "incomplete");
    assert_eq!(all["local_query_complete"], true);
    assert_eq!(all["matched_slo_rows"], 60);
    assert!(
        !data
            .performance
            .rows
            .iter()
            .any(|row| row.labels.build == "cowboy-v1")
    );
    let query = resolve(OverviewQuery {
        build: Some("cowboy-v1".into()),
        operation: Some("session.switch".into()),
        budget_status: Some("warn,breach".into()),
        ..Default::default()
    });
    let filtered_before = data.view(&query);
    assert!(filtered_before["slo_rows"].as_array().unwrap().is_empty());
    data.performance = aggregate(&evidence, &range, BTreeSet::new(), &query.filters);
    let filtered = data.view(&query);
    assert_eq!(filtered["coverage_status"], all["coverage_status"]);
    assert_eq!(
        filtered["local_query_complete"],
        all["local_query_complete"]
    );
    assert_eq!(filtered["status_counts"], all["status_counts"]);
    assert_eq!(
        filtered["matched_slo_rows"],
        filtered_before["matched_slo_rows"]
    );
    let rows = filtered["slo_rows"].as_array().unwrap();
    assert!(!rows.is_empty());
    assert!(rows.iter().all(|row| row["build"] == "cowboy-v1"
        && row["operation"] == "session.switch"
        && row["coverage_status"] == "valid"));
    assert_eq!(filtered["omitted_slo_rows"], 0);
    assert!(query.preset().is_none());
}

#[tokio::test]
async fn analytical_preset_alias_collision_preserves_caller_window_and_shared_bounds() {
    let cache = Arc::new(ObservabilityOverviewCache::new());
    let alias = resolve(OverviewQuery {
        window: Some("1d".into()),
        ..Default::default()
    });
    let gui = OverviewQuery {
        window: Some("24h".into()),
        surface: Some("all".into()),
        engine: Some("all".into()),
        include_trends: true,
        ..Default::default()
    }
    .resolve(alias.range.to_ms + 333)
    .unwrap();
    let key = (
        PrincipalScope::All,
        alias.preset().unwrap(),
        MemorySchema::Legacy,
    );
    let first = cache
        .get(key.clone(), false, async { Ok(cached_fixture()) })
        .await
        .unwrap();
    assert_eq!(first.view(&alias)["window"], "1d");
    let second = cache
        .get(
            (
                PrincipalScope::All,
                gui.preset().unwrap(),
                MemorySchema::Legacy,
            ),
            false,
            async { panic!("preset alias must share observation") },
        )
        .await
        .unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    let report = second.view(&gui);
    assert_eq!(report["window"], "24h");
    assert_eq!(report["resolved_query"]["window"]["window"], "24h");
    assert_eq!(report["resolved_query"]["window"]["canonical"], "24h");
    assert_eq!(report["to_ms"], first.range.to_ms);
    assert!(
        report["slo_rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["trend"].as_array().unwrap().len() <= 12)
    );
    assert_eq!(cache.entries.lock().len(), 1);
    for raw in ["2h", "13d", "25d", "30d"] {
        assert!(
            resolve(OverviewQuery {
                window: Some(raw.into()),
                ..Default::default()
            })
            .preset()
            .is_none()
        );
    }
}

#[tokio::test(start_paused = true)]
async fn analytical_admission_burst_refill_scope_and_bounded_permit_wait() {
    let cache = ObservabilityOverviewCache::new();
    let scope = PrincipalScope::Product("a".into());
    for _ in 0..4 {
        drop(cache.admit(&scope, false).await.unwrap());
    }
    assert_eq!(
        cache.admit(&scope, false).await.unwrap_err(),
        ReadError::Busy
    );
    drop(
        cache
            .admit(&PrincipalScope::Product("b".into()), false)
            .await
            .unwrap(),
    );
    tokio::time::advance(Duration::from_millis(999)).await;
    assert_eq!(
        cache.admit(&scope, false).await.unwrap_err(),
        ReadError::Busy
    );
    tokio::time::advance(Duration::from_millis(1)).await;
    drop(cache.admit(&scope, false).await.unwrap());
    let held = cache.readers.clone().acquire_many_owned(2).await.unwrap();
    let start = tokio::time::Instant::now();
    assert_eq!(
        cache.admit(&PrincipalScope::All, false).await.unwrap_err(),
        ReadError::Busy
    );
    assert_eq!(start.elapsed(), PERMIT_WAIT);
    let (result, ()) = tokio::join!(cache.admit(&PrincipalScope::All, false), async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        drop(held);
    });
    assert!(result.is_ok());
    assert_eq!(start.elapsed(), PERMIT_WAIT + Duration::from_millis(500));
}

#[test]
fn analytical_hour_cache_io_is_unlocked_and_request_budgets_and_generation_are_shared() {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open(dir.path().join("performance"), true).unwrap();
    let summary = store.summary().unwrap();
    let now = 40 * DAY_MS + HOUR_MS;
    let range = range(now - 30 * DAY_MS, now);
    let cache = Mutex::new(HourCache::default());
    let mut calls = 0;
    let mut scan = ScanBudget::new();
    let first = window_evidence(
        &cache,
        &range,
        now,
        &summary,
        &mut scan,
        |slices, budget| {
            assert!(
                cache.try_lock().is_some(),
                "no cache lock during SQLite I/O"
            );
            calls += 1;
            assert_eq!(budget.remaining_points, WINDOW_POINTS - calls + 1);
            budget.remaining_points -= 1;
            Ok(vec![Evidence::default(); slices.len()])
        },
    )
    .unwrap();
    assert!(calls > 7);
    assert!(
        first
            .pending
            .iter()
            .all(|(hour, _)| *hour >= now - 7 * DAY_MS)
    );
    let other = window_evidence(
        &cache,
        &range,
        now,
        &summary,
        &mut ScanBudget::new(),
        |slices, _| Ok(vec![Evidence::default(); slices.len()]),
    )
    .unwrap();
    assert_eq!(first.revision, other.revision);
    let mut guard = cache.lock();
    let expected = first.pending.len();
    for (hour, evidence) in first.pending {
        guard.put(first.revision, hour, evidence);
    }
    for (hour, evidence) in other.pending {
        guard.put(other.revision, hour, evidence);
    }
    assert_eq!(guard.entries.len(), expected);
    guard.put(
        other.revision,
        now - 8 * DAY_MS,
        Arc::new(Evidence::default()),
    );
    assert_eq!(guard.entries.len(), expected);
    let mut changed = summary.clone();
    changed.expired_records += 1;
    guard.prepare(&changed, now);
    guard.put(
        first.revision,
        now - 2 * HOUR_MS,
        Arc::new(Evidence::default()),
    );
    assert!(guard.entries.is_empty());
    drop(guard);
    // Exhaust either budget during the first read. No subsequent slice
    // or day gets a fresh allowance.
    for points in [true, false] {
        let mut budget = ScanBudget::new();
        let mut calls = 0;
        let evidence = window_evidence(
            &cache,
            &range,
            now,
            &changed,
            &mut budget,
            |slices, budget| {
                calls += 1;
                if points {
                    budget.remaining_points = 0;
                } else {
                    budget.deadline = Instant::now();
                }
                Ok(vec![Evidence::default(); slices.len()])
            },
        )
        .unwrap();
        assert_eq!(calls, 1);
        assert!(evidence.results.last().unwrap().truncated);
    }
}

#[test]
fn analytical_sqlite_slice_reads_cannot_overshoot_the_remaining_point_budget() {
    let fixture = fixture();
    let from = fixture["from_ms"].as_i64().unwrap();
    let now = fixture["to_ms"].as_i64().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open(dir.path().join("performance"), true).unwrap();
    let entries = fixture["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| retained_fixture_entry(row, row["observed_ms"].as_i64().unwrap()))
        .collect::<Vec<_>>();
    store.append(&entries, now).unwrap();
    let mut budget = ScanBudget::new();
    budget.remaining_points = 3;
    let evidence = read_slices(&store, &slices(from, now, now), &mut budget).unwrap();
    assert_eq!(budget.remaining_points, 0);
    assert!(
        evidence
            .iter()
            .map(|slice| slice.points.len())
            .sum::<usize>()
            <= 3
    );
    assert!(evidence.iter().all(|slice| {
        slice
            .common_issues
            .contains("window_record_budget_exhausted")
    }));
}

#[tokio::test]
async fn analytical_historical_incidents_report_the_bounded_ledger_floor_separately() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", dir.path().to_owned())
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let mut data = cached_fixture();
    for i in 0..202 {
        let at = data.range.to_ms + i * HOUR_MS;
        store
            .upsert_runtime_incident(&crate::store::RuntimeIncidentWrite {
                id: format!("fixture-{i}"),
                occurred_at_ms: at,
                source: "controller".into(),
                classification: "fixture".into(),
                severity: "error".into(),
                state: "active".into(),
                summary: "historical incident".into(),
                fingerprint: format!("fixture-{i}"),
                session_id: None,
                client_id: None,
                machine_id: None,
                trace_id: None,
                build: None,
                evidence_start_ms: at,
                evidence_end_ms: at,
                detail: json!({}),
            })
            .await
            .unwrap();
    }
    let incidents = store.runtime_incidents(201).await.unwrap();
    assert!(incidents.last().unwrap().occurred_at_ms > data.range.to_ms);
    project_runtime_incidents(&mut data, incidents, &PrincipalScope::All, &Hub::new());
    let report = data.view(&resolve(OverviewQuery::default()));
    assert_eq!(report["runtime_incidents_truncated"], true);
    assert_eq!(report["runtime_incidents"], json!([]));
    assert_eq!(report["local_query_complete"], true);
    assert_eq!(report["issues"], json!([]));
}
