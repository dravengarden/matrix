use super::store::records;
use super::*;
use crate::vela::{fixture::Vela, sql::Reader};

const WALL: Duration = Duration::from_secs(10);

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

async fn open() -> Option<(Vela, UiLogs)> {
    let vela = Vela::start().await?;
    let logs = UiLogs::new(&vela.url, Reader::new("vela".into(), vela.data_dir())).unwrap();
    Some((vela, logs))
}

fn batch(value: Value) -> UiLogBatch {
    serde_json::from_value(value).unwrap()
}

async fn submit(
    logs: &UiLogs,
    owner: &str,
    value: &Value,
) -> std::result::Result<UiLogAdmission, &'static str> {
    logs.submit(owner, batch(value.clone())).await
}

/// All records in the store, oldest first, with their attributes as JSON.
async fn stored(logs: &UiLogs) -> Vec<Value> {
    let sql = "SELECT ts_ms, level, event_name, attributes FROM logs ORDER BY ts_ms, vela_key";
    let reader = logs.reader().unwrap();
    let mut rows = reader.query::<Value>(sql, WALL).await.unwrap().rows;
    for row in &mut rows {
        row["attributes"] = serde_json::from_str(row["attributes"].as_str().unwrap()).unwrap();
    }
    rows
}

fn attributes(record: &Value) -> Map<String, Value> {
    let all = record["attributes"].as_array().unwrap();
    all.iter()
        .map(|one| {
            let value = one["value"].as_object().unwrap().values().next().unwrap();
            (one["key"].as_str().unwrap().to_owned(), value.clone())
        })
        .collect()
}

#[test]
fn admits_ui_domains_only() {
    for domain in UI_DOMAINS {
        assert!(valid_code(&format!("{domain}.event")));
        assert!(!valid_code(&format!("{domain}.")));
        assert!(!valid_code(domain));
    }
    assert!(!valid_code("other.foo"));
}

#[test]
fn records_have_only_declared_fields_and_registry_levels() {
    let at = now();
    let raw = json!({
        "platform": "ios", "surface": "mobile", "build": "main-abc123.js",
        "events": [
            {"ts_ms": at, "level": "warn", "code": "transcript.scroll.anomaly.unexpected_jump",
             "trace_id": "s:1234abcd", "msg": "Authorization: Bearer supersecret",
             "fields": {"delta_px": 420, "following": false, "prompt": "private",
                "clipboard_data": "private", "document_text": "private",
                "reason": "unexpected_jump", "nested": {"private": true},
                "owner": "private", "vela.key": "private"}},
            {"level": "info", "code": "network.future_failure", "msg": "private",
             "fields": {"token": "private"}},
            {"ts_ms": 1, "level": "debug", "code": "richtext.host_swap",
             "fields": {"caret_before": 12, "from": null}},
            {"code": "network.http_failed", "context_only": true},
            {"code": "signals.unknown_code", "level": "info",
             "fields": {"submitted_code": "not a code"}},
        ]
    });
    let records = records("user", &batch(raw), at).unwrap();
    assert!(!json!(records).to_string().contains("private"));
    assert!(!json!(records).to_string().contains("supersecret"));

    let first = attributes(&records[0]);
    assert_eq!(records[0]["severityNumber"], 13);
    assert_eq!(records[0]["timeUnixNano"], format!("{at}000000"));
    assert_eq!(first["owner"], signal_owner_key("user"));
    assert_eq!(first["trace"], "s:1234abcd");
    assert_eq!(first["platform"], "ios");
    assert_eq!(first["delta_px"], "420");
    assert_eq!(first["following"], false);

    assert_eq!(records[1]["eventName"], "signals.unknown_code");
    assert_eq!(records[1]["severityNumber"], 13);
    assert_eq!(
        attributes(&records[1])["submitted_code"],
        "network.future_failure"
    );

    let oldest = format!("{}000000", at - MAX_PAST_SKEW_MS);
    assert_eq!(records[2]["timeUnixNano"], oldest);
    assert_eq!(records[2]["severityNumber"], 5);
    assert!(!attributes(&records[2]).contains_key("from"));

    assert_eq!(records[3]["severityNumber"], 13);
    assert_eq!(attributes(&records[3])["context_only"], true);
    assert_eq!(records[4]["severityNumber"], 13);
    assert_eq!(attributes(&records[4])["submitted_code"], "invalid_syntax");
}

#[tokio::test]
async fn refuses_batches_that_no_retry_can_repair() {
    let logs = UiLogs::disabled();
    let event = json!({"code": "richtext.edit"});
    let many = vec![event.clone(); MAX_EVENTS_PER_BATCH + 1];
    for (value, message) in [
        (json!({"events": []}), "invalid UI log batch size"),
        (json!({"events": many}), "invalid UI log batch size"),
        (
            json!({"batch_id": "a b", "events": [event]}),
            "invalid UI batch identity",
        ),
        (
            json!({"principal": "other", "events": [event]}),
            "UI batch principal changed",
        ),
    ] {
        assert_eq!(submit(&logs, "user", &value).await, Err(message));
    }
    assert_eq!(logs.health().refused_batches(), 4);
    assert_eq!(logs.health().dropped_batches(), 0);
}

#[tokio::test]
async fn without_a_store_records_are_discarded_and_reads_say_so() {
    let logs = UiLogs::disabled();
    let value = json!({"events": [{"code": "network.http_failed"}]});
    assert_eq!(
        submit(&logs, "user", &value).await,
        Ok(UiLogAdmission::Discarded)
    );
    assert_eq!(logs.health().dropped_batches(), 1);
    let report = logs
        .anomalies(0, now(), None, &UiAnomalyFilter::default(), WALL)
        .await
        .unwrap();
    assert!(report.truncated && report.issues.contains("ui_logs_unavailable"));
    assert!(logs.read_settled_day(0, 1).await.is_err());
}

#[tokio::test]
async fn a_batch_that_vela_does_not_take_goes_back_to_the_browser() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let value = json!({"batch_id": "one", "events": [{"code": "network.http_failed"}]});
    let open = |port: u16| {
        let url = format!("http://127.0.0.1:{port}");
        UiLogs::new(&url, Reader::new("vela".into(), "/nonexistent".into())).unwrap()
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();

    // Vela hangs: only so many batches wait for it, others return at once.
    let hanging = open(port);
    let waiting: Vec<_> = (0..32)
        .map(|_| {
            let (logs, value) = (hanging.clone(), value.clone());
            tokio::spawn(async move { submit(&logs, "user", &value).await })
        })
        .collect();
    while hanging.free() > 0 {
        tokio::task::yield_now().await;
    }
    let started = std::time::Instant::now();
    assert_eq!(
        submit(&hanging, "user", &value).await,
        Ok(UiLogAdmission::Dropped)
    );
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(hanging.health().dropped_batches(), 1);
    assert_eq!(hanging.health().write_failures(), 0);
    waiting.iter().for_each(tokio::task::JoinHandle::abort);

    // Vela is down.
    drop(listener);
    let down = open(port);
    assert_eq!(
        submit(&down, "user", &value).await,
        Ok(UiLogAdmission::Dropped)
    );
    assert_eq!(down.health().write_failures(), 1);
    assert_eq!(down.health().dropped_batches(), 1);
    assert_eq!(down.health().accepted_batches(), 0);
}

/// Vela removes what looks like a credential. No declared field may.
#[tokio::test]
async fn vela_keeps_every_declared_field_unchanged() {
    let Some((_vela, logs)) = open().await else {
        return;
    };
    let at = now() - 60_000;
    let mut events = Vec::new();
    for definition in signal_codes::DEFINITIONS {
        if !definition.ui() || definition.code == SignalCode::SignalsUnknownCode {
            continue;
        }
        let fields: Map<_, _> = definition
            .fields
            .iter()
            .map(|(name, kind)| {
                let value = match kind {
                    FieldKind::Scalar | FieldKind::String => json!("visible"),
                    FieldKind::Integer => json!(1234),
                    FieldKind::Number => json!(12.5),
                    FieldKind::Boolean => json!(true),
                };
                ((*name).to_owned(), value)
            })
            .collect();
        events.push(
            json!({"ts_ms": at, "level": "critical", "code": definition.name,
            "trace_id": "s:sess-eqf2emh5", "fields": fields}),
        );
    }
    let mut expected = std::collections::BTreeMap::new();
    for (index, events) in events.chunks(MAX_EVENTS_PER_BATCH).enumerate() {
        let value = json!({"batch_id": format!("batch-{index}"), "platform": "macos",
            "surface": "desktop", "build": "main-uz-DmmH7.js", "events": events});
        for record in records("user", &batch(value.clone()), now()).unwrap() {
            let mut all = attributes(&record);
            // OTLP has integers as strings.
            for value in all.values_mut().filter(|value| **value == "1234") {
                *value = 1234.into();
            }
            expected.insert(all["vela.key"].as_str().unwrap().to_owned(), all);
        }
        let count = events.len();
        assert_eq!(
            submit(&logs, "user", &value).await,
            Ok(UiLogAdmission::Accepted(count))
        );
    }
    let stored = stored(&logs).await;
    assert_eq!(stored.len(), expected.len());
    assert!(stored.len() > 40);
    for mut row in stored {
        // Vela adds what it thinks of an error. It may not change anything.
        let all = row["attributes"].as_object_mut().unwrap();
        all.retain(|name, _| !name.starts_with("vela.error."));
        let key = row["attributes"]["vela.key"].as_str().unwrap();
        assert_eq!(row["attributes"], json!(expected[key]), "{row}");
        assert_eq!(
            (&row["level"], &row["ts_ms"]),
            (&"critical".into(), &at.into())
        );
    }
}

#[tokio::test]
async fn a_retry_is_one_record_and_a_different_batch_hides_none() {
    let Some((vela, logs)) = open().await else {
        return;
    };
    let mut value = json!({"batch_id": "same", "principal": "a",
        "events": [{"ts_ms": now(), "code": "network.http_failed"}]});
    // The second time after a restart of Matrix.
    let restarted = UiLogs::new(&vela.url, Reader::new("vela".into(), vela.data_dir())).unwrap();
    for logs in [&logs, &logs, &restarted] {
        assert_eq!(
            submit(logs, "a", &value).await,
            Ok(UiLogAdmission::Accepted(1))
        );
    }
    assert_eq!(stored(&logs).await.len(), 1);
    value["events"][0]["code"] = "network.anomaly.offline".into();
    submit(&logs, "a", &value).await.unwrap();
    assert_eq!(stored(&logs).await.len(), 2);
    value["principal"] = "b".into();
    submit(&logs, "b", &value).await.unwrap();
    assert_eq!(stored(&logs).await.len(), 3);
}

fn event(ts_ms: i64, code: &str, level: &str, fields: Value) -> Value {
    json!({"ts_ms": ts_ms, "code": code, "level": level, "trace_id": "s:fixture",
        "fields": fields})
}

async fn write(logs: &UiLogs, owner: &str, events: Vec<Value>) {
    let count = events.len();
    let value = json!({"batch_id": uuid::Uuid::new_v4().to_string(), "surface": "desktop",
        "build": "main-v1", "events": events});
    assert_eq!(
        submit(logs, owner, &value).await,
        Ok(UiLogAdmission::Accepted(count))
    );
}

#[tokio::test]
async fn an_owner_sees_only_own_anomalies() {
    let Some((_vela, logs)) = open().await else {
        return;
    };
    let at = now() - 100_000;
    write(
        &logs,
        "mine",
        vec![
            event(at + 1, "network.anomaly.offline", "error", json!({})),
            event(at + 60, "network.load.bootstrap", "info", json!({})),
            event(
                at + 70,
                "transcript.scroll.viewport_restore",
                "info",
                json!({"offset_fallback": true}),
            ),
            event(at + 80, "network.anomaly.ws_error", "info", json!({})),
            event(
                at + 85,
                "network.load.review",
                "warning",
                json!({"breadcrumb": true}),
            ),
            event(at + 90, "network.http_failed", "info", json!({})),
            event(at + 200, "network.http_failed", "critical", json!({})),
        ],
    )
    .await;
    write(
        &logs,
        "o'ther",
        vec![
            event(at + 65, "network.http_failed", "error", json!({})),
            event(at + 66, "network.future_failure", "error", json!({})),
        ],
    )
    .await;

    let all = UiAnomalyFilter::default();
    let read = |owner, filter| {
        let logs = &logs;
        async move {
            let report = logs.anomalies(at + 50, at + 100, owner, filter, WALL).await;
            let report = report.unwrap();
            assert!(!report.truncated, "{:?}", report.issues);
            report
        }
    };
    let times = |report: &UiAnomalyReport| -> Vec<_> {
        report.items.iter().map(|item| item.ts_ms - at).collect()
    };
    let mine = read(Some("mine"), &all).await;
    assert_eq!(times(&mine), [80, 70]);
    assert_eq!(
        mine.items[1].code,
        "transcript.viewport_restore.offset_fallback"
    );
    assert_eq!(mine.oldest_record_ms, Some(at + 1));
    assert!(!mine.retention_limited);
    let encoded = serde_json::to_string(&mine).unwrap();
    assert!(!encoded.contains(&signal_owner_key("mine")));

    let other = read(Some("o'ther"), &all).await;
    assert_eq!(times(&other), [66, 65]);
    assert_eq!(other.items[0].summary, "network.future_failure");
    // The first record of this owner, not the first of all.
    assert_eq!(other.oldest_record_ms, Some(at + 65));
    assert!(other.retention_limited);
    for nobody in ["", "min", "' OR '1'='1"] {
        let report = read(Some(nobody), &all).await;
        assert!(report.items.is_empty() && report.oldest_record_ms.is_none());
        assert_eq!(report.omitted_items, 0);
    }
    assert_eq!(times(&read(None, &all).await), [80, 70, 66, 65]);

    let filter = UiAnomalyFilter {
        domain: Some(BTreeSet::from(["network".into()])),
        level: Some(BTreeSet::from(["warning".into(), "error".into()])),
        surface: Some(BTreeSet::from(["desktop".into()])),
        build: Some(BTreeSet::from(["main-v1".into()])),
        code_prefix: Some("network.".into()),
        trace_id: Some("s:fixture".into()),
        limit: 1,
        ..Default::default()
    };
    let filtered = read(None, &filter).await;
    assert_eq!((times(&filtered), filtered.omitted_items), (vec![80], 1));

    let rollups = |owner| logs.anomaly_rollups(at + 50, at + 300, owner, WALL);
    let mine = rollups(Some("mine")).await.unwrap();
    assert!(!mine.truncated);
    let counts: Vec<_> = mine
        .rollups
        .iter()
        .map(|row| (row.code.as_str(), row.count, row.level, row.latest_ms - at))
        .collect();
    assert_eq!(
        counts,
        [
            ("network.anomaly.ws_error", 1, UiAnomalyLevel::Warning, 80),
            ("network.http_failed", 1, UiAnomalyLevel::Critical, 200),
            (
                "transcript.viewport_restore.offset_fallback",
                1,
                UiAnomalyLevel::Warning,
                70
            ),
        ]
    );
    let everyone = rollups(None).await.unwrap();
    assert_eq!(everyone.rollups[0].code, "network.http_failed");
    assert_eq!(everyone.rollups[0].count, 2);
}

/// Even if the store did not select by owner, no foreign record gets out.
#[tokio::test]
async fn an_answer_with_a_foreign_record_is_refused() {
    use std::os::unix::fs::PermissionsExt as _;
    let _ = rustls::crypto::ring::default_provider().install_default();
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("vela");
    let owner = signal_owner_key("other");
    let answer = json!({"coverage": "complete", "truncated": false, "rows": [{
        "oldest_ms": 1, "total": 1, "ts_ms": 5, "key": "0".repeat(32), "owner": owner,
        "first_owner": owner, "last_owner": owner, "code": "network.http_failed",
        "severity": "error", "surface": "desktop", "build": "main", "count": 1, "latest_ms": 5,
    }]});
    std::fs::write(
        &program,
        format!("#!/bin/sh\ncat > /dev/null\necho '{answer}'\n"),
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let logs = UiLogs::new(
        "http://127.0.0.1:1",
        Reader::new(program, dir.path().into()),
    )
    .unwrap();
    let filter = UiAnomalyFilter::default();
    let read = |owner| logs.anomalies(0, 10, owner, &filter, WALL);
    assert!(read(Some("mine")).await.is_err());
    assert_eq!(read(Some("other")).await.unwrap().items.len(), 1);
    assert_eq!(read(None).await.unwrap().items.len(), 1);
    let rollups = |owner| logs.anomaly_rollups(0, 10, owner, WALL);
    assert!(rollups(Some("mine")).await.is_err());
    assert_eq!(rollups(Some("other")).await.unwrap().rollups.len(), 1);
}

#[tokio::test]
async fn pages_neither_skip_nor_repeat_equal_times() {
    let Some((_vela, logs)) = open().await else {
        return;
    };
    let at = now() - 60_000;
    for _ in 0..2 {
        let events = vec![event(at, "network.http_failed", "warning", json!({})); 60];
        write(&logs, "mine", events).await;
    }
    let mut raw = UiAnomaliesQuery {
        window: Some("2h".into()),
        domain: Some("transcript,network".into()),
        limit: Some("50".into()),
        ..Default::default()
    };
    let mut seen = BTreeSet::new();
    let mut pages = 0;
    loop {
        let resolved = raw.resolve(now(), Some("mine")).unwrap();
        let range = resolved.range();
        let (from, to) = (range.from_ms, range.to_ms);
        let report = logs
            .anomalies(from, to, Some("mine"), resolved.filter(), WALL)
            .await
            .unwrap();
        let keys: Vec<_> = report.items.iter().map(|item| item.key.clone()).collect();
        let view = report.fit_response(&resolved);
        assert!(serde_json::to_vec(&view).unwrap().len() <= RESPONSE_BYTES);
        let shown = view["items"].as_array().unwrap().len();
        for key in &keys[..shown] {
            assert!(seen.insert(key.clone()), "repeated");
        }
        pages += 1;
        // A newer record does not move the pages.
        write(
            &logs,
            "mine",
            vec![event(now(), "network.http_failed", "error", json!({}))],
        )
        .await;
        let Some(cursor) = view["next_cursor"].as_str() else {
            break;
        };
        assert!(cursor.len() <= CURSOR_CHARS);
        raw.cursor = Some(cursor.into());
        let foreign = raw.resolve(now(), Some("other"));
        assert_eq!(foreign.err(), Some(CURSOR_ERROR));
        let other_filter = UiAnomaliesQuery {
            build: Some("main-v3".into()),
            ..raw.clone()
        };
        assert_eq!(
            other_filter.resolve(now(), Some("mine")).err(),
            Some(CURSOR_ERROR)
        );
        assert!(pages < 10);
    }
    assert!(pages > 2);
    assert_eq!(seen.len(), 120);
}

#[test]
fn queries_are_validated_and_an_incomplete_scan_has_no_cursor() {
    let at = now();
    let query = UiAnomaliesQuery::default();
    for raw in [
        UiAnomaliesQuery {
            code: Some("draft.anomaly.fixture".into()),
            code_prefix: Some("draft.".into()),
            ..query.clone()
        },
        UiAnomaliesQuery {
            limit: Some("51".into()),
            ..query.clone()
        },
        UiAnomaliesQuery {
            domain: Some("draft,unknown".into()),
            ..query.clone()
        },
        UiAnomaliesQuery {
            level: Some("info".into()),
            ..query.clone()
        },
        UiAnomaliesQuery {
            surface: Some("all,other".into()),
            ..query.clone()
        },
        UiAnomaliesQuery {
            code_prefix: Some("a' OR 'b".into()),
            ..query.clone()
        },
        UiAnomaliesQuery {
            cursor: Some("a".repeat(257)),
            ..query.clone()
        },
    ] {
        assert!(raw.resolve(at, None).err().unwrap().len() <= 280);
    }
    let query = query.resolve(at, None).unwrap();
    let mut report = UiAnomalyReport::default();
    report.items.push(UiAnomaly {
        key: AnomalyKey {
            ts_ms: at,
            key: "0".repeat(32),
        },
        ts_ms: at,
        level: UiAnomalyLevel::Error,
        domain: UiDomain::Network,
        code: "network.http_failed".into(),
        surface: "desktop",
        build: "main".into(),
        trace_id: None,
        summary: String::new(),
    });
    report.omitted_items = 1;
    assert!(report.clone().fit_response(&query)["next_cursor"].is_string());
    report.issue("ui_log_scan_incomplete");
    let view = report.fit_response(&query);
    assert_eq!(view["next_cursor"], Value::Null);
    assert_eq!(view["truncated"], true);
    assert!(view["next_hint"].as_str().unwrap().contains("narrow"));
}

#[tokio::test]
async fn daily_signals_count_by_arrival_and_keep_owner_and_loss() {
    let Some((_vela, logs)) = open().await else {
        return;
    };
    write(
        &logs,
        "one",
        vec![event(now(), "network.load.bootstrap", "info", json!({}))],
    )
    .await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    let from = now();
    // An event of long ago belongs to the day on which it arrives.
    let old = from - 2 * 86_400_000;
    let restore = "transcript.scroll.viewport_restore";
    write(
        &logs,
        "one",
        vec![
            event(
                old,
                "network.http_failed",
                "warning",
                json!({"route_class": "session"}),
            ),
            event(
                old,
                "network.http_failed",
                "info",
                json!({"route_class": "session"}),
            ),
            event(
                old,
                "network.http_failed",
                "warning",
                json!({"route_class": "surprise"}),
            ),
            event(from, restore, "info", json!({"offset_fallback": true})),
            event(
                from,
                restore,
                "info",
                json!({"timed_out": true, "breadcrumb": true}),
            ),
            event(from, "network.future_failure", "info", json!({})),
        ],
    )
    .await;
    write(
        &logs,
        "two",
        vec![event(
            from,
            "signals.client_dropped",
            "warning",
            json!({"cause": "overflow", "channel": "ui", "count": 7}),
        )],
    )
    .await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    let to = now();
    tokio::time::sleep(Duration::from_millis(5)).await;
    write(
        &logs,
        "one",
        vec![event(from, "network.http_failed", "warning", json!({}))],
    )
    .await;

    let daily = logs.read_settled_day(from, to).await.unwrap().unwrap();
    assert_eq!(daily.issues, ["client_signal_loss"]);
    let mut rows: Vec<_> = daily
        .counts
        .iter()
        .map(|(key, n)| {
            let owner = if key.owner == signal_owner_key("one") {
                1
            } else {
                2
            };
            let code = key.code.as_str();
            (owner, code, key.path.as_str(), n.count, n.failures, n.lost)
        })
        .collect();
    rows.sort_unstable();
    assert_eq!(
        rows,
        [
            (1, "network.http_failed", "session", 2, 1, 0),
            (1, "network.http_failed", "unknown", 1, 1, 0),
            (1, "signals.unknown_code", "", 1, 1, 0),
            (
                1,
                "transcript.viewport_restore.offset_fallback",
                "",
                1,
                1,
                0
            ),
            (2, "signals.client_dropped", "overflow:ui", 1, 1, 7),
        ]
    );
    assert!(
        daily
            .counts
            .iter()
            .any(|(key, _)| key.submitted_code.as_deref() == Some("network.future_failure"))
    );

    // Before the first record, and up to a time that is not over.
    let early = logs.read_settled_day(from - 86_400_000, to).await;
    let early = early.unwrap().unwrap();
    assert!(!early.complete);
    assert_eq!(
        early.issues,
        ["client_signal_loss", "retained_window_unproven"]
    );
    let later = chrono::Utc::now().timestamp_millis() + 60_000;
    assert!(logs.read_settled_day(from, later).await.unwrap().is_none());
}
