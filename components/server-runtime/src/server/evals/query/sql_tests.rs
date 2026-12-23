use serde_json::json;

use super::super::tests::{cache_registry, complete, fake_vela};
use super::super::{DEADLINE, Data, RawFilters};
use super::*;

/// The text outside of string literals. Fails if a literal does not end.
fn outside(statement: &str) -> String {
    let parts: Vec<_> = statement.split('\'').collect();
    assert_eq!(parts.len() % 2, 1, "open literal in {statement}");
    parts.into_iter().step_by(2).collect::<Vec<_>>().join("''")
}

#[test]
fn values_from_a_request_stay_inside_literals() {
    let registry = cache_registry();
    let metric = registry.metric("evals-cache/cache_hit_ratio").unwrap();
    let evil = "x') OR 1=1; DROP TABLE logs --";
    // The parser of the filters refuses it. The statement would be safe also
    // without that.
    let raw = |value: &str| RawFilters {
        account_id: Some(value.into()),
        ..RawFilters::default()
    };
    assert!(Filters::parse(raw(evil)).is_err());
    let filters = Filters::parse(raw("acct-1")).unwrap();
    let statement = |value: &str| {
        let mut scan = Scan::new(&filters).unwrap();
        scan.metric(metric).unwrap();
        scan.stratum("provider", &[value]);
        scan.window(Bounds::new(0, 10), 10);
        let anchor = Anchor {
            fact_id: value.into(),
            observed_at_ms: 5,
        };
        let mut all = scan.branches(Bounds::new(0, 10)).unwrap();
        all.push(scan.anchor(&anchor).unwrap());
        let all: Vec<_> = all.into_iter().map(|(_, sql)| sql).collect();
        let stratum = Some(("provider", value));
        let bounds = Bounds::new(0, 10);
        let numerator = &metric.declaration.numerator;
        all.join(" UNION ALL ")
            + &matching_sessions(metric, numerator, &filters, stratum, bounds).unwrap()
    };
    let (good, bad) = (statement("codex"), statement(evil));
    assert!(good.contains("attributes ->> 'account_id' IN ('acct-1')"));
    assert!(bad.contains("'x'') OR 1=1; DROP TABLE logs --'"));
    // A value changes only what is in a literal. The quote in it adds an empty
    // piece between two literals.
    assert_eq!(outside(&good), outside(&bad).replace("''''", "''"));
    // Names are looked up, never copied.
    assert!(text(Family::Turn, "provider' OR 'a'='a").is_err());
    assert!(measure(Family::Turn, evil).is_err());
}

#[test]
fn a_scan_has_one_bucket_for_each_step_and_each_overlap() {
    let mut scan = Scan::new(&Filters::default()).unwrap();
    scan.windows(&[
        Bounds::new(0, 100),
        Bounds::new(60, 200),
        Bounds::new(300, 400),
    ]);
    let segments: Vec<_> = scan
        .segments
        .iter()
        .map(|one| (one.bounds.from_ms, one.bounds.to_ms))
        .collect();
    assert_eq!(segments, [(0, 60), (60, 100), (100, 200), (300, 400)]);
    let (condition, bucket) = scan.time(Bounds::new(50, 350)).unwrap();
    assert_eq!(
        condition,
        "ts_ms >= 50 AND ts_ms < 350 AND (ts_ms >= 50 AND ts_ms < 200 OR ts_ms >= 300 AND ts_ms < 350)"
    );
    assert_eq!(
        bucket,
        "CAST(CASE WHEN ts_ms < 60 THEN 0 WHEN ts_ms < 100 THEN 60 WHEN ts_ms < 200 THEN 100 ELSE 300 END AS BIGINT)"
    );
    assert!(scan.time(Bounds::new(200, 300)).is_none());

    let mut scan = Scan::new(&Filters::default()).unwrap();
    scan.window(Bounds::new(20, 50), 10);
    let (condition, bucket) = scan.time(Bounds::new(0, 100)).unwrap();
    assert_eq!(condition, "ts_ms >= 20 AND ts_ms < 50");
    assert_eq!(bucket, "CAST(20 + (ts_ms - 20) / 10 * 10 AS BIGINT)");
}

#[tokio::test]
async fn a_store_without_the_sent_fact_or_with_too_many_rows_is_an_error() {
    let registry = cache_registry();
    let metric = registry.metric("evals-cache/cache_hit_ratio").unwrap();
    let anchor = Anchor {
        fact_id: "0123".into(),
        observed_at_ms: 5,
    };
    let row = |facts: u64| {
        json!([
            kind::ANCHOR,
            0,
            0,
            0,
            null,
            null,
            0,
            null,
            facts,
            null,
            null
        ])
    };
    let mut truncated = complete(&[]);
    truncated["truncated"] = json!(true);
    for (status, answer, expected) in [
        (0, complete(&[row(1)]), None),
        (0, complete(&[row(0)]), Some(Failure::VELA_INCOMPLETE)),
        (0, complete(&[]), Some(Failure::VELA_INCOMPLETE)),
        (0, complete(&[json!([9])]), Some(Failure::VELA_UNAVAILABLE)),
        // Halves of the time are asked for until there is no use in it.
        (3, truncated, Some(Failure::VELA_TOO_MUCH)),
    ] {
        let mut scan = Scan::new(&Filters::default()).unwrap();
        scan.metric(metric).unwrap();
        scan.window(Bounds::new(0, 200_000), 200_000);
        let dir = tempfile::tempdir().unwrap();
        let vela = fake_vela(dir.path(), status, &answer);
        let deadline = Instant::now() + DEADLINE;
        let result = Data::read(scan, &vela, Some(&anchor), deadline).await;
        assert_eq!(result.err(), expected);
    }
}
