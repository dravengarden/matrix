use super::*;
use serde_json::json;

fn fixture_record(owner: Option<&str>, ts: i64, code: &str, level: &str) -> String {
    let mut record = json!({
        "ts_ms":ts, "service":SERVICE_NAME, "code":code, "level":level,
        "trace_id":"s:fixture", "msg":"Authorization: Bearer not-for-display",
        "fields":{"surface":"desktop","build":"cowboy-v1", "offset_fallback": true}
    });
    if let Some(owner) = owner {
        record["fields"]["owner"] = owner_short_hash(owner).into();
    }
    format!("{record}\n")
}

#[test]
fn ui_anomalies_require_exact_owner_and_report_degraded_retention() {
    let dir = tempfile::tempdir().unwrap();
    ensure_dir(dir.path()).unwrap();
    let records = [
        fixture_record(Some("other"), 50, "draft.anomaly.other", "warning"),
        fixture_record(None, 60, "draft.anomaly.unowned", "error"),
        fixture_record(Some("mine"), 70, "network.load.bootstrap", "info"),
        fixture_record(
            Some("mine"),
            80,
            "transcript.scroll.viewport_restore",
            "info",
        ),
        fixture_record(Some("mine"), 90, "queue.anomaly.stale", "info"),
        fixture_record(Some("mine"), 100, "arbitrary.anomaly.invalid", "critical"),
        fixture_record(Some("mine"), 150, "draft.anomaly.future", "critical"),
    ]
    .concat();
    fs::write(dir.path().join("active.jsonl"), records).unwrap();
    fs::write(
        dir.path().join("active.prev.jsonl"),
        fixture_record(Some("mine"), 40, "network.anomaly.offline", "error"),
    )
    .unwrap();
    fs::write(
        dir.path().join("seg-001.jsonl"),
        fixture_record(Some("mine"), 30, "queue.anomaly.oldest", "warning"),
    )
    .unwrap();
    let report = read_anomalies(
        dir.path(),
        45,
        110,
        Some("mine"),
        &UiAnomalyFilter::default(),
    )
    .unwrap();
    assert_eq!(
        report.items.iter().map(|r| r.ts_ms).collect::<Vec<_>>(),
        [90, 80]
    );
    assert_eq!(
        report.items[1].code,
        "transcript.viewport_restore.offset_fallback"
    );
    assert_eq!(report.oldest_record_ms, Some(30));
    assert!(report.degraded_layout && report.retention_limited);
    assert!(!report.truncated);
    assert_eq!(report.segment_count, 3);
    let encoded = serde_json::to_string(&report).unwrap();
    assert!(!encoded.contains("not-for-display"));
    assert!(!encoded.contains(&owner_short_hash("mine")));
    let admin = read_anomalies(dir.path(), 45, 110, None, &UiAnomalyFilter::default()).unwrap();
    assert_eq!(admin.items.len(), 4);
    let filter = UiAnomalyFilter {
        domain: Some(BTreeSet::from(["draft".into()])),
        trace_id: Some("s:fixture".into()),
        limit: 1,
        ..Default::default()
    };
    let filtered = read_anomalies(dir.path(), 45, 110, None, &filter).unwrap();
    assert_eq!(filtered.items[0].ts_ms, 60);
    assert_eq!(filtered.omitted_items, 1);
}

#[test]
fn ui_anomaly_zstd_or_explicit_missing_decoder_and_byte_bounds() {
    let dir = tempfile::tempdir().unwrap();
    ensure_dir(dir.path()).unwrap();
    let source = dir.path().join("input");
    fs::write(
        &source,
        fixture_record(Some("mine"), 10, "draft.anomaly.fixture", "warning"),
    )
    .unwrap();
    let compressed = dir.path().join("seg-001.jsonl.zst");
    match Command::new("zstd")
        .args(["-q", "-f"])
        .arg(&source)
        .arg("-o")
        .arg(&compressed)
        .status()
    {
        Ok(status) => {
            assert!(status.success());
            let result =
                read_anomalies(dir.path(), 1, 20, Some("mine"), &UiAnomalyFilter::default())
                    .unwrap();
            assert_eq!(result.items.len(), 1);
            assert!(!result.truncated);
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::write(compressed, b"fixture").unwrap();
            let result =
                read_anomalies(dir.path(), 1, 20, None, &UiAnomalyFilter::default()).unwrap();
            assert!(result.truncated);
            assert!(result.issues.contains("zstd_unavailable"));
        }
        Err(error) => panic!("{error}"),
    }
    let file = dir.path().join("active.jsonl");
    fs::write(&file, vec![b'x'; READ_RECORD_BYTES as usize + 1]).unwrap();
    let result = read_anomalies(dir.path(), 1, 20, None, &UiAnomalyFilter::default()).unwrap();
    assert!(result.truncated);
    assert!(result.issues.contains("partial_or_oversized_ui_log_record"));

    let filter = UiAnomalyFilter::default();
    let mut scan = UiScan {
        from: 1,
        to: 20,
        owner: None,
        filter: &filter,
        until: Instant::now() + READ_TIME,
        limits: UiReadLimits::default(),
        bytes: READ_BYTES - 10,
        lines: 0,
        codes: BTreeMap::new(),
        seen: BTreeSet::new(),
        report: UiAnomalyReport::default(),
        digest: None,
    };
    scan.read(io::repeat(b'x')).unwrap();
    assert_eq!(scan.bytes, READ_BYTES);
    assert!(scan.report.issues.contains("scan_byte_budget_exhausted"));
}

const NOW: i64 = 1_796_820_000_000;
fn anomaly_line(at: i64, index: usize, surface: &str) -> String {
    let mut row: Value = serde_json::from_str(&fixture_record(
        Some("mine"),
        at,
        "transcript.viewport_restore.anomaly.fixture_with_long_code_for_pagination",
        "warning",
    ))
    .unwrap();
    // Two different records can share a persisted ID after a restart.
    row["id"] = format!("ui-{at}-{}", index / 2).into();
    row["fields"]["surface"] = surface.into();
    row["fields"]["build"] = format!("cowboy-v{}", 1 + index % 2).into();
    row["msg"] = format!("{index:03}-{}", "long summary ".repeat(10)).into();
    row["trace_id"] = format!("trace-{}", "x".repeat(57)).into();
    format!("{row}\n")
}

#[test]
fn analytical_ui_anomalies_content_keyset_survives_rotation_and_byte_trimming() {
    let dir = tempfile::tempdir().unwrap();
    ensure_dir(dir.path()).unwrap();
    let at = NOW - 60_000;
    let surfaces = ["desktop", "mobile", "tablet", "other"];
    let lines: Vec<_> = (0..100)
        .map(|i| anomaly_line(at, i, surfaces[i % 4]))
        .collect();
    fs::write(dir.path().join("active.jsonl"), lines.concat()).unwrap();
    let mut expected: Vec<_> = lines
        .iter()
        .map(|line| {
            let row: Value = serde_json::from_str(line).unwrap();
            project_anomaly(&row, at, query::content_hash(line.as_bytes())).unwrap()
        })
        .collect();
    expected.sort_by(|a, b| b.key.cmp(&a.key));
    assert!(
        expected
            .windows(2)
            .any(|w| w[0].key.id == w[1].key.id && w[0].key.line_hash != w[1].key.line_hash)
    );
    let mut raw = UiAnomaliesQuery {
        window: Some("2h".into()),
        domain: Some("transcript,network".into()),
        level: Some("error,warning".into()),
        surface: Some("desktop,mobile,tablet,other".into()),
        build: Some("cowboy-v1,cowboy-v2".into()),
        code_prefix: Some("transcript.viewport_restore.".into()),
        limit: Some("50".into()),
        ..Default::default()
    };
    let mut seen = vec![];
    let mut pages = 0;
    loop {
        let resolved = raw.resolve(NOW + pages * 120_000, Some("mine")).unwrap();
        assert_eq!(
            (resolved.range().from_ms, resolved.range().to_ms),
            (NOW - 2 * 3_600_000, NOW)
        );
        let report = read_anomalies(
            dir.path(),
            resolved.range().from_ms,
            resolved.range().to_ms,
            Some("mine"),
            resolved.filter(),
        )
        .unwrap();
        let report = report.fit_response(&resolved);
        assert!(serde_json::to_vec(&report).unwrap().len() <= RESPONSE_BYTES);
        let items = report["items"].as_array().unwrap();
        seen.extend(
            items
                .iter()
                .map(|row| row["summary"].as_str().unwrap().to_owned()),
        );
        assert_eq!(
            report["resolved_query"]["filters"]["surface"]
                .as_array()
                .unwrap()
                .len(),
            4
        );
        pages += 1;
        if pages == 1 {
            assert!(
                items.len() < 50,
                "fixture must hit byte trim before row limit"
            );
            assert!(
                report["issues"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|issue| issue == "response_budget_exhausted")
            );
            // Rename the segment and append a strictly newer item. The
            // cursor does not refer to an inode, and pins the first range.
            fs::rename(
                dir.path().join("active.jsonl"),
                dir.path().join(format!("seg-{at:016}-{at:016}-0001.jsonl")),
            )
            .unwrap();
            fs::write(
                dir.path().join("active.jsonl"),
                anomaly_line(NOW + 1, 200, "mobile"),
            )
            .unwrap();
        }
        let Some(cursor) = report["next_cursor"].as_str() else {
            assert_eq!(report["omitted_items"], 0);
            break;
        };
        assert!(cursor.len() <= CURSOR_CHARS);
        assert!(report["omitted_items"].as_u64().unwrap() > 0);
        raw.cursor = Some(cursor.into());
        assert_eq!(
            raw.resolve(NOW + 900_000, Some("other")).err(),
            Some(CURSOR_ERROR)
        );
        let mismatched = UiAnomaliesQuery {
            build: Some("cowboy-v3".into()),
            ..raw.clone()
        };
        assert_eq!(
            mismatched.resolve(NOW + 900_000, Some("mine")).err(),
            Some(CURSOR_ERROR)
        );
        // Equivalent CSV order/duplicates don't change the filter hash.
        raw.surface = Some("other,tablet,mobile,desktop,desktop".into());
        assert!(pages < 10, "page must advance");
    }
    assert!(pages > 2);
    assert_eq!(
        seen,
        expected
            .into_iter()
            .map(|row| row.summary)
            .collect::<Vec<_>>()
    );
}

#[test]
fn analytical_ui_anomalies_prune_segments_by_time_not_filename_order() {
    let dir = tempfile::tempdir().unwrap();
    ensure_dir(dir.path()).unwrap();
    let from = NOW - 3_600_000;
    let old = from - 1;
    let future = NOW + MAX_PAST_SKEW_MS + 1;
    for (start, end) in [(old, old), (future, future)] {
        fs::write(
            dir.path()
                .join(format!("seg-{start:016}-{end:016}-0001.jsonl")),
            b"must not scan this invalid line\n",
        )
        .unwrap();
    }
    let recent = NOW - 1;
    fs::write(
        dir.path()
            .join(format!("seg-{recent:016}-{recent:016}-0001.jsonl")),
        anomaly_line(recent, 1, "tablet"),
    )
    .unwrap();
    let prev = dir.path().join("active.prev.jsonl");
    fs::write(&prev, b"must not scan this invalid line\n").unwrap();
    File::open(&prev)
        .unwrap()
        .set_modified(
            std::time::UNIX_EPOCH + Duration::from_millis((from - MAX_FUTURE_SKEW_MS - 1) as u64),
        )
        .unwrap();
    let report = read_anomalies(
        dir.path(),
        from,
        NOW,
        Some("mine"),
        &UiAnomalyFilter::default(),
    )
    .unwrap();
    assert_eq!(report.segment_count, 4);
    assert_eq!(report.items.len(), 1);
    assert_eq!(report.items[0].surface, "tablet");
    assert!(!report.truncated, "{:?}", report.issues);
}

#[test]
fn analytical_ui_anomalies_fixed_validation_and_no_cursor_on_incomplete_scan() {
    for raw in [
        UiAnomaliesQuery {
            code: Some("draft.anomaly.fixture".into()),
            code_prefix: Some("draft.".into()),
            ..Default::default()
        },
        UiAnomaliesQuery {
            limit: Some("51".into()),
            ..Default::default()
        },
        UiAnomaliesQuery {
            domain: Some("draft,unknown".into()),
            ..Default::default()
        },
        UiAnomaliesQuery {
            level: Some("info".into()),
            ..Default::default()
        },
        UiAnomaliesQuery {
            surface: Some("all,other".into()),
            ..Default::default()
        },
        UiAnomaliesQuery {
            cursor: Some("a".repeat(257)),
            ..Default::default()
        },
    ] {
        assert!(raw.resolve(NOW, None).err().unwrap().len() <= 280);
    }
    let query = UiAnomaliesQuery::default().resolve(NOW, None).unwrap();
    let mut report = UiAnomalyReport::default();
    let at = NOW - 60_000;
    let line = anomaly_line(at, 1, "desktop");
    report.items.push(
        project_anomaly(
            &serde_json::from_str(&line).unwrap(),
            at,
            query::content_hash(line.as_bytes()),
        )
        .unwrap(),
    );
    report.omitted_items = 1;
    report.issue("scan_line_budget_exhausted");
    let view = report.fit_response(&query);
    assert_eq!(view["next_cursor"], Value::Null);
    assert_eq!(view["truncated"], true);
    assert!(
        view["next_hint"]
            .as_str()
            .unwrap()
            .contains("narrow from_ms/to_ms")
    );
}

#[test]
fn stalled_decompressor_pipe_obeys_deadline_and_is_reaped() {
    let mut child = ChildGuard(
        Command::new("sleep")
            .arg("10")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut pipe = DeadlinePipe {
        stdout: child.0.stdout.take().unwrap(),
        until: Instant::now() + Duration::from_millis(20),
    };
    pipe.nonblocking().unwrap();
    assert_eq!(
        pipe.read(&mut [0; 32]).unwrap_err().kind(),
        io::ErrorKind::TimedOut
    );
    // The same guard is used for all early returns, including byte caps.
    let started = Instant::now();
    drop(child);
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn admits_ui_domains_only() {
    for domain in [
        "transcript",
        "richtext",
        "draft",
        "queue",
        "delivery",
        "network",
    ] {
        assert!(valid_code(&format!("{domain}.event")));
        assert!(!valid_code(&format!("{domain}.")));
        assert!(!valid_code(domain));
    }
    assert!(!valid_code("other.foo"));
}

#[tokio::test]
async fn writes_clio_record_v1_and_sanitizes_fields() {
    let temp = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o750)).unwrap();
    let writer = UiLogWriter::start(temp.path().to_path_buf(), UiLogPolicy::default()).unwrap();

    let mut batch = UiLogBatch {
        batch_id: None,
        principal: None,
        platform: Some("ios".into()),
        surface: Some("mobile".into()),
        build: Some("main-abc123.js".into()),
        events: vec![
            UiLogEvent {
                context_only: None,
                ts_ms: Some(chrono::Utc::now().timestamp_millis()),
                level: Some("warn".into()),
                code: "transcript.scroll.anomaly.unexpected_jump".into(),
                trace_id: Some("s:1234abcd".into()),
                msg: Some("Unexpected jump Authorization: Bearer supersecret".into()),
                fields: json!({
                    "delta_px": 420,
                    "following": false,
                    "prompt": "must-be-dropped",
                    "clipboard_data": "must-be-dropped",
                    "document_text": "must-be-dropped",
                    "reason": "unexpected_jump",
                    "nested": { "ignored": true }
                }),
            },
            UiLogEvent {
                context_only: None,
                ts_ms: None,
                level: Some("info".into()),
                code: "arbitrary.disallowed".into(),
                trace_id: None,
                msg: Some("should be rejected".into()),
                fields: json!({}),
            },
            UiLogEvent {
                context_only: None,
                ts_ms: Some(1), // far in the past -> clamped
                level: Some("debug".into()),
                code: "richtext.host_swap".into(),
                trace_id: Some("ed:5678".into()),
                msg: None,
                fields: json!({
                    "from": "textarea",
                    "to": "cm6",
                    "caret_before": 12,
                    "caret_after": 12
                }),
            },
        ],
    };

    for code in [
        "draft.local.persist",
        "queue.mutation",
        "delivery.send.captured",
        "network.load.bootstrap",
    ] {
        batch.events.push(UiLogEvent {
            context_only: None,
            ts_ms: None,
            level: Some("info".into()),
            code: code.into(),
            trace_id: Some("s:1234abcd".into()),
            msg: None,
            fields: json!({ "doc_len": 12, "prompt": "private", "token": "private" }),
        });
    }
    let admitted = writer.submit("user-principal-1", batch).await.unwrap();
    assert_eq!(admitted, UiLogAdmission::Accepted(7));
    writer.drain().await;
    assert_eq!(writer.health().pending_bytes(), 0);

    assert!(temp.path().join("policy.json").exists());
    #[cfg(unix)]
    for (path, mode) in [("", 0o700), ("policy.json", 0o600), ("active.jsonl", 0o600)] {
        assert_eq!(
            fs::metadata(temp.path().join(path))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            mode
        );
    }
    let raw = fs::read_to_string(temp.path().join("active.jsonl")).unwrap();
    let lines: Vec<Value> = raw
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 7);
    assert_eq!(lines[1]["code"], "signals.unknown_code");
    assert_eq!(lines[1]["fields"]["submitted_code"], "arbitrary.disallowed");
    for row in &lines[3..6] {
        assert_eq!(row["fields"]["doc_len"], 12);
        assert!(row["fields"].get("prompt").is_none());
        assert!(row["fields"].get("token").is_none());
    }

    let first = &lines[0];
    assert_eq!(first["service"], "cowboy-web-ui");
    assert_eq!(first["level"], "warning");
    assert_eq!(first["code"], "transcript.scroll.anomaly.unexpected_jump");
    assert_eq!(first["trace_id"], "s:1234abcd");
    assert!(!first["msg"].as_str().unwrap().contains("supersecret"));
    assert_eq!(first["fields"]["platform"], "ios");
    assert_eq!(first["fields"]["surface"], "mobile");
    assert_eq!(first["fields"]["build"], "main-abc123.js");
    assert_eq!(first["fields"]["delta_px"], 420);
    assert_eq!(first["fields"]["following"], false);
    assert!(first["fields"].get("prompt").is_none());
    assert!(first["fields"].get("clipboard_data").is_none());
    assert!(first["fields"].get("document_text").is_none());
    assert!(first["fields"].get("nested").is_none());

    let second = &lines[2];
    assert_eq!(second["code"], "richtext.host_swap");
    assert_eq!(second["level"], "debug");
    assert!(
        second["ts_ms"].as_i64().unwrap()
            > chrono::Utc::now().timestamp_millis() - MAX_PAST_SKEW_MS - 5000
    );
}

#[tokio::test]
async fn unknown_codes_are_retained_with_submitted_code_and_batches_dedupe() {
    let dir = tempfile::tempdir().unwrap();
    let writer = UiLogWriter::start(dir.path().into(), UiLogPolicy::default()).unwrap();
    let raw = serde_json::json!({
        "batch_id":"immutable-retry","principal":"owner-a",
        "events":[{"code":"network.future_failure","msg":"private error body","fields":{"token":"private"}}]
    });
    async fn submit(
        writer: &UiLogWriter,
        principal: &str,
        body: &Value,
    ) -> std::result::Result<UiLogAdmission, &'static str> {
        writer
            .submit(principal, serde_json::from_value(body.clone()).unwrap())
            .await
    }
    assert_eq!(
        submit(&writer, "owner-a", &raw).await.unwrap(),
        UiLogAdmission::Accepted(1)
    );
    assert_eq!(
        submit(&writer, "owner-a", &raw).await.unwrap(),
        UiLogAdmission::Duplicate
    );
    let mut changed = raw.clone();
    changed["events"][0]["code"] = "network.other".into();
    assert!(submit(&writer, "owner-a", &changed).await.is_err());
    assert_eq!(
        submit(&writer, "owner-b", &raw).await,
        Err("UI batch principal changed")
    );
    let mut other = raw.clone();
    other["principal"] = "owner-b".into();
    assert_eq!(
        submit(&writer, "owner-b", &other).await.unwrap(),
        UiLogAdmission::Accepted(1)
    );
    writer.drain().await;
    let rows = fs::read_to_string(dir.path().join("active.jsonl")).unwrap();
    assert_eq!(rows.lines().count(), 2);
    assert_eq!(writer.health().duplicate_batches(), 1);
    assert!(!rows.contains("private"));
    for line in rows.lines() {
        let row: Value = serde_json::from_str(line).unwrap();
        assert_eq!(row["code"], "signals.unknown_code");
        assert_eq!(row["fields"]["submitted_code"], "network.future_failure");
        assert_eq!(row["level"], "warning");
    }
}

#[tokio::test]
async fn ui_batch_receipt_survives_writer_restart() {
    let dir = tempfile::tempdir().unwrap();
    let batch = json!({
        "batch_id":"retry-after-restart","principal":"owner-a",
        "events":[{"code":"network.http_failed","fields":{"kind":"http"}}]
    });
    let writer = UiLogWriter::start(dir.path().into(), UiLogPolicy::default()).unwrap();
    assert_eq!(
        writer
            .submit("owner-a", serde_json::from_value(batch.clone()).unwrap())
            .await
            .unwrap(),
        UiLogAdmission::Accepted(1)
    );
    writer.drain().await;
    drop(writer);
    let writer = UiLogWriter::start(dir.path().into(), UiLogPolicy::default()).unwrap();
    assert_eq!(
        writer
            .submit("owner-a", serde_json::from_value(batch).unwrap())
            .await
            .unwrap(),
        UiLogAdmission::Duplicate
    );
    writer.drain().await;
    assert_eq!(
        fs::read_to_string(dir.path().join("active.jsonl"))
            .unwrap()
            .lines()
            .count(),
        1
    );
}

#[test]
fn numbered_rotation_keeps_legacy_read_only_and_prunes_by_age_and_bytes() {
    let dir = tempfile::tempdir().unwrap();
    ensure_dir(dir.path()).unwrap();
    let active = dir.path().join("active.jsonl");
    let backup = dir.path().join("active.prev.jsonl");
    let mut policy = UiLogPolicy {
        segment_bytes: 4,
        ..Default::default()
    };
    let row = fixture_record(Some("mine"), 40, "network.anomaly.offline", "error");
    fs::write(&backup, &row).unwrap();
    for i in 1..=2 {
        fs::write(
            &active,
            fixture_record(Some("mine"), 40 + i, "network.anomaly.offline", "error"),
        )
        .unwrap();
        rotation::seal_active(dir.path(), &policy).unwrap();
    }
    let first = dir.path().join("active-00000000000000000001.jsonl");
    let second = dir.path().join("active-00000000000000000002.jsonl");
    let report = read_anomalies(
        dir.path(),
        30,
        50,
        Some("mine"),
        &UiAnomalyFilter::default(),
    )
    .unwrap();
    assert_eq!(report.items.len(), 3);
    assert!(report.degraded_layout);
    policy.max_bytes = second.metadata().unwrap().len();
    rotation::prune_numbered(dir.path(), &policy).unwrap();
    assert!(!first.exists());
    File::open(&second)
        .unwrap()
        .set_modified(std::time::SystemTime::UNIX_EPOCH)
        .unwrap();
    rotation::prune_numbered(dir.path(), &policy).unwrap();
    assert!(!second.exists());
    assert_eq!(fs::read_to_string(backup).unwrap(), row);
}

#[test]
fn rotation_preserves_clio_coverage_and_daily_arrivals() {
    let dir = tempfile::tempdir().unwrap();
    ensure_dir(dir.path()).unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    let row = json!({
        "service": SERVICE_NAME, "ts_ms": now-86_400_000, "level":"warning",
        "code":"network.http_failed", "id":"fixture-one", "msg":"failure",
        "fields":{"owner":signal_owner_key("owner-one"), "observed_ms":now,
            "build":"main-new.js","route_class":"session"}
    });
    let active = dir.path().join("active.jsonl");
    fs::write(&active, format!("{row}\n")).unwrap();
    let policy = UiLogPolicy::default();
    File::open(&active)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(policy.rotate_seconds + 1))
        .unwrap();
    assert!(maintain_store(dir.path(), &policy));
    assert!(!active.exists());
    assert!(!dir.path().join("active.prev.jsonl").exists());
    assert_eq!(
        retained_segment_names(dir.path()).unwrap(),
        BTreeSet::from(["seg-00000000000000000001.jsonl".into()])
    );
    let daily = read_daily_signals(dir.path(), now - 1, now + 1).unwrap();
    assert_eq!(daily.counts.len(), 1);
    assert_eq!(daily.counts[0].1.count, 1);
    fs::write(&active, format!("{row}\n")).unwrap();
    if let Ok(output) = Command::new("clio")
        .args(["schema", "--json", "--dir"])
        .arg(dir.path())
        .output()
    {
        assert!(output.status.success());
        let schema: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(schema["coverage"], "complete");
        assert_eq!(schema["records"], 2);
    }
}

#[tokio::test]
async fn disabled_writer_drops_silently() {
    let writer = UiLogWriter::disabled();
    let batch = UiLogBatch {
        batch_id: None,
        principal: None,
        platform: None,
        surface: None,
        build: None,
        events: vec![UiLogEvent {
            context_only: None,
            ts_ms: None,
            level: None,
            code: "transcript.scroll.gesture".into(),
            trace_id: None,
            msg: None,
            fields: json!({}),
        }],
    };
    assert_eq!(
        writer.submit("user-1", batch).await.unwrap(),
        UiLogAdmission::Dropped
    );
    assert_eq!(writer.health().dropped_batches(), 1);
}

#[tokio::test]
async fn rejects_empty_or_oversized_batches() {
    let writer = UiLogWriter::disabled();
    let empty = UiLogBatch {
        batch_id: None,
        principal: None,
        platform: None,
        surface: None,
        build: None,
        events: vec![],
    };
    assert!(writer.submit("user-1", empty).await.is_err());

    let too_many = UiLogBatch {
        batch_id: None,
        principal: None,
        platform: None,
        surface: None,
        build: None,
        events: (0..=MAX_EVENTS_PER_BATCH)
            .map(|_| UiLogEvent {
                context_only: None,
                ts_ms: None,
                level: None,
                code: "richtext.edit".into(),
                trace_id: None,
                msg: None,
                fields: json!({}),
            })
            .collect(),
    };
    assert!(writer.submit("user-1", too_many).await.is_err());
}
