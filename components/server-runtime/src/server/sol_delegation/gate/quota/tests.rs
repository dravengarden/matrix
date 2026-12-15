use super::*;
use crate::server::capability_exposure::test_support::OWNER_ID;
use crate::server::peer_notices::tests::fixture;
use std::cell::Cell;

const NOW: i64 = 1_000_000;
const INTERVAL: i64 = 300_000;

fn window(minutes: i64, used: f64) -> Value {
    json!({"windowDurationMins":minutes,"usedPercent":used})
}

fn usage(limits: Value) -> Value {
    json!({"observed_at_ms":NOW,"refresh":{"stale":false},"rate_limits":limits})
}

fn available(used: f64) -> Value {
    json!({"usage":usage(json!({"rateLimits":{"primary":window(10_080, used)}}))})
}

fn decision(read: &Value, minimum: i64) -> Decision {
    evaluate(read, NOW, INTERVAL, minimum)
}

#[test]
fn sol_quota_windows_use_durations_all_account_buckets_and_no_model_buckets() {
    let mut observation = json!({"usage":usage(json!({
        "rateLimitsByLimitId":{
            "anything":{"secondary":window(300, 45.0),"primary":window(10080, 90.0)},
            "other":{"limitName":"","extraWindow":window(60, 94.0)},
            "model":{"limitName":"Sol", "primary":window(10080, 100.0),
                "ordinaryUsageAllowed":false,"rateLimitReachedType":"exhausted","spendControlReached":true},
        },
        "rateLimits":{"primary":window(300, 100.0)}
    }))});
    let quota = decision(&observation, 1).snapshot;
    assert!(quota.available);
    assert_eq!(quota.remaining_percent, Some(6.0));

    observation["usage"]["rate_limits"]["rateLimitsByLimitId"]["other"]["extraWindow"]["usedPercent"] =
        json!(99);
    assert!(decision(&observation, 1).snapshot.available);
    // Fallback is only for the absent map, never for a model-only map or an
    // empty map. A window lacking its duration isn't account-window evidence.
    let mut fallback = available(30.0);
    assert_eq!(
        decision(&fallback, 1).snapshot.remaining_percent,
        Some(70.0)
    );
    for buckets in [
        json!({}),
        json!({"model":{"limitName":"thinking","primary":window(300, 0.0)}}),
        json!({"codex":{"primary":{"usedPercent":0}}}),
    ] {
        fallback["usage"]["rate_limits"]["rateLimitsByLimitId"] = buckets;
        let result = decision(&fallback, 1).snapshot;
        assert!(!result.available);
        assert_eq!(result.remaining_percent, None);
    }
    fallback["usage"]["rate_limits"]["rateLimitsByLimitId"] = json!({"codex":{
        "primary":window(300, 0.0), "secondary":{"windowDurationMins":10080}
    }});
    assert!(
        !decision(&fallback, 1).snapshot.available,
        "unknown weekly usage"
    );
}

#[test]
fn codex_ignores_percentage_minimum_but_rejects_invalid_usage() {
    for (used, minimum, expected) in [
        (99.0, 1, true),
        (98.999, 1, true),
        (99.9, 0, true),
        (100.0, 0, true),
        (0.0, 100, true),
        (0.0, 99, true),
        (-1.0, 0, false),
        (101.0, 0, false),
    ] {
        assert_eq!(
            decision(&available(used), minimum).snapshot.available,
            expected,
            "{used}/{minimum}"
        );
    }
}

#[test]
fn sol_quota_guards_on_root_and_each_account_bucket_are_negative_only() {
    for (field, negative, positive) in [
        ("ordinaryUsageAllowed", json!(false), json!(true)),
        ("rateLimitReachedType", json!("weekly"), Value::Null),
        ("spendControlReached", json!(true), json!(false)),
    ] {
        for map in [false, true] {
            let bucket = json!({"primary":window(300, 10.0)});
            let limits = if map {
                json!({"rateLimitsByLimitId":{"codex":bucket}})
            } else {
                json!({"rateLimits":bucket})
            };
            let read = json!({"usage":usage(limits)});
            assert!(decision(&read, 1).snapshot.available);
            for path in [
                "/usage",
                "/usage/rate_limits",
                if map {
                    "/usage/rate_limits/rateLimitsByLimitId/codex"
                } else {
                    "/usage/rate_limits/rateLimits"
                },
            ] {
                let mut guarded = read.clone();
                guarded.pointer_mut(path).unwrap()[field] = negative.clone();
                let result = decision(&guarded, 1).snapshot;
                assert_eq!(result.remaining_percent, Some(90.0));
                assert!(!result.available, "{field} at {path}");
                guarded.pointer_mut(path).unwrap()[field] = positive.clone();
                assert!(decision(&guarded, 1).snapshot.available);
            }
        }
    }
}

#[tokio::test]
async fn sol_quota_refresh_exact_age_error_and_missing_once() {
    let fresh = available(20.0);
    let mut boundary = fresh.clone();
    boundary["usage"]["observed_at_ms"] = json!(NOW - INTERVAL);
    let mut old = fresh.clone();
    old["usage"]["observed_at_ms"] = json!(NOW - INTERVAL - 1);
    let mut error = fresh.clone();
    error["usage"]["refresh"]["stale"] = json!(true);
    for (initial, stale) in [
        (fresh.clone(), false),
        (boundary, false),
        (old, true),
        (error, true),
        (Value::Null, true),
        (json!({"usage":null}), true),
    ] {
        let reads = Cell::new(0);
        let refreshes = Cell::new(0);
        let result = read_with_refresh(
            || {
                let value = if reads.get() == 0 {
                    initial.clone()
                } else {
                    fresh.clone()
                };
                reads.set(reads.get() + 1);
                std::future::ready(Ok(value))
            },
            || {
                refreshes.set(refreshes.get() + 1);
                std::future::ready(Ok(()))
            },
            || NOW,
            INTERVAL,
            1,
        )
        .await;
        assert!(result.snapshot.available);
        assert_eq!(refreshes.get(), usize::from(stale));
        assert_eq!(reads.get(), 1 + usize::from(stale));
    }
}

#[tokio::test]
async fn sol_quota_not_due_or_rate_limited_refuses_missing_or_error_but_keeps_valid_old_evidence() {
    let mut old = available(20.0);
    old["usage"]["observed_at_ms"] = json!(NOW - INTERVAL - 1);
    let mut error = old.clone();
    error["usage"]["refresh"]["stale"] = json!(true);
    for (value, accepted) in [(old, true), (error, false), (Value::Null, false)] {
        let calls = Cell::new(0);
        // refresh_one returns Ok(()) without collecting when its account
        // limiter is not due. No reset, extra attempt, or grace period.
        let result = read_with_refresh(
            || std::future::ready(Ok(value.clone())),
            || {
                calls.set(calls.get() + 1);
                std::future::ready(Ok(()))
            },
            || NOW,
            INTERVAL,
            1,
        )
        .await;
        assert_eq!(calls.get(), 1);
        assert_eq!(result.snapshot.available, accepted);
    }
}

#[tokio::test(start_paused = true)]
async fn sol_quota_refresh_is_bounded_to_five_seconds() {
    let reads = Cell::new(0);
    let start = tokio::time::Instant::now();
    let result = read_with_refresh(
        || {
            reads.set(reads.get() + 1);
            std::future::ready(Ok(Value::Null))
        },
        std::future::pending::<Result<(), &'static str>>,
        || NOW,
        INTERVAL,
        1,
    )
    .await;
    assert!(!result.snapshot.available);
    assert_eq!(reads.get(), 2);
    assert_eq!(start.elapsed(), REFRESH_WAIT);
}

#[tokio::test]
async fn sol_quota_owner_snapshot_is_cache_only_and_tracks_account_usage_changes() {
    let fixture = fixture().await;
    let state = &fixture.state;
    let first: ProviderAccountId = "fd376b94-c493-4d27-81da-67a1d154ca17".parse().unwrap();
    let second: ProviderAccountId = "fd376b94-c493-4d27-81da-67a1d154ca18".parse().unwrap();
    assert!(super::super::snapshot(state, OWNER_ID).is_none());
    remember(state, OWNER_ID, &first);
    let stale_ticket = ticket(state, OWNER_ID, &first);
    remember(state, OWNER_ID, &second);
    publish(state, OWNER_ID, stale_ticket, &decision(&available(5.0), 1));
    assert!(
        snapshot(state, OWNER_ID).is_none(),
        "previous account cannot update the snapshot"
    );
    let current = ticket(state, OWNER_ID, &second);
    publish(state, OWNER_ID, current, &decision(&available(5.0), 1));
    assert!(super::super::snapshot(state, OWNER_ID).unwrap().available);
    assert!(snapshot(state, "another-owner").is_none());

    // The selected account has no usage (nor a binding in this fixture).
    // Merely projecting status doesn't read Store or change the snapshot.
    assert!(snapshot(state, OWNER_ID).unwrap().available);
    state.hub.broadcast_account_usage_changed(OWNER_ID);
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if snapshot(state, OWNER_ID).is_some_and(|snapshot| !snapshot.available) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("usage-change observer publishes unavailable evidence");
    assert_eq!(snapshot(state, OWNER_ID).unwrap().reason, QUOTA);
}
