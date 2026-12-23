use super::*;
use crate::core::SessionRegistration;
use crate::logs::{EvidenceSink, Query as LogQuery};
use crate::otlp::RequestControllerExt as _;
use crate::runtime_trace::{Outcome, SpanTimer, Stage, TraceContext};
use crate::trace_evidence::LocalTraceScope;
use serde_json::{Value, json};

fn session(hub: &Hub, id: &str, owner: &str) {
    hub.create_session(SessionRegistration {
        id: id.into(),
        provider: "codex".into(),
        provider_version: String::new(),
        provider_generation_digest: String::new(),
        provider_account_id: Default::default(),
        provider_auth_generation: None,
        provider_behavior: None,
        machine_id: "hawk".into(),
        workspace_id: None,
        workspace_name: None,
        workspace_source_path: None,
        execution_binding: None,
        cwd: "/tmp".into(),
        title: "private fixture".into(),
        origin: crate::model::SessionOrigin::Web,
        system: false,
        owner_user_id: Some(owner.into()),
        owner_username: None,
    });
}

fn make_span(parent: &TraceContext, started_ns: u64) -> crate::runtime_trace::SpanRecord {
    let mut span = SpanTimer::start(parent, Stage::WorkerPrompt)
        .unwrap()
        .finish(Outcome::Ok)
        .unwrap();
    span.started_ns = started_ns;
    span.duration_ns = 2_000_000;
    span
}

#[tokio::test]
async fn retained_trace_scopes_separate_owners_and_freeze_authorized_cursor_pages() {
    let root = tempfile::tempdir().unwrap();
    let mut store = SqliteStore::open(root.path().join("logs"), true).unwrap();
    let hub = Hub::new();
    session(&hub, "sess-mine", "mine");
    session(&hub, "sess-other", "other");
    let now = crate::logs::now_ms();
    let parent =
        TraceContext::from_browser("00-11111111111111111111111111111111-2222222222222222-01")
            .unwrap();
    for (id, at) in [
        ("sess-mine", now - 3),
        ("sess-mine", now - 2),
        ("sess-other", now - 1),
    ] {
        let scope = hub.retained_trace_session(id).unwrap();
        let span = make_span(&parent, crate::runtime_trace::now_ns() + 600_000_000_000);
        let mut request = crate::otlp::runtime_span(&scope.owner_hash, &span);
        crate::otlp::stamp_local_runtime_trace(
            &mut request,
            &LocalTraceScope {
                session: scope,
                correlation_key: "c".repeat(64),
                emitter_machine: Some("hawk".into()),
            },
        );
        store.write(&request.records(), at).unwrap();
    }
    // Explicit projected log and protobuf reads cannot export the binding.
    let legacy = store
        .query(&LogQuery {
            id: None,
            from_ms: now - 60_000,
            to_ms: now + 1,
            session: None,
            machine: None,
            environment: None,
            trace_id: None,
            event: None,
            service: None,
            signal: Some("traces".into()),
            min_severity: 0,
            contains: None,
            limit: 100,
            after: None,
            include_protobuf: true,
        })
        .unwrap();
    assert!(legacy.items.iter().all(|entry| {
        !entry
            .attributes
            .contains_key(crate::logs::LOCAL_TRACE_SCOPE)
            && !entry
                .protobuf
                .windows(crate::logs::LOCAL_TRACE_SCOPE.len())
                .any(|window| window == crate::logs::LOCAL_TRACE_SCOPE.as_bytes())
    }));
    let sources = Sources {
        frontend: None,
        frontend_pilot_scope: "off",
        logs: Some(store.directory.clone()),
        ui_logs: UiLogs::disabled(),
        store: None,
        hub,
        connected_machines: vec!["hawk".into()],
    };
    let request: Query = serde_json::from_value(json!({
        "kind":"trace", "trace_id":parent.trace_id(), "window":"5m", "limit":1,
    }))
    .unwrap();
    let reader = Reader::default();
    let owned = PrincipalScope::Product("mine".into());
    let next = reader
        .read(sources.clone(), owned.clone(), "mine".into(), request)
        .await
        .unwrap();
    assert_eq!(next.result.rows.len(), 1);
    let row = &next.result.rows[0];
    assert_eq!(row["session_id"], "sess-mine");
    assert_eq!(row["duration_ns"], "2000000");
    assert_eq!(row["clock"], "unaligned");
    assert!(!row.to_string().contains("owner_hash"));
    let cursor = next.next_cursor.clone().unwrap();
    let follow: Query = serde_json::from_value(json!({"kind":"trace","cursor":cursor})).unwrap();
    let foreign = reader
        .read(
            sources.clone(),
            PrincipalScope::Product("other".into()),
            "other".into(),
            follow.clone(),
        )
        .await;
    assert!(matches!(foreign, Err(Error::CursorExpired)));
    let second = reader
        .read(
            sources.clone(),
            owned.clone(),
            "mine".into(),
            follow.clone(),
        )
        .await
        .unwrap();
    let replay = reader
        .read(sources, owned, "mine".into(), follow)
        .await
        .unwrap();
    assert!(Arc::ptr_eq(&second, &replay));
    assert_eq!(second.result.rows[0]["session_id"], "sess-mine");
    assert_eq!(second.result.rows[0]["group"], row["group"]);
    assert!(second.next_cursor.is_none());
}

#[test]
fn flat_queries_resolve_half_open_ranges_and_reject_conflicting_scopes() {
    let now = 1_790_000_000_000_i64;
    let query: Query = serde_json::from_value(json!({
        "kind":"series","window":"1m","metric_ids":crate::otlp::SESSION_SWITCH_DURATION
    }))
    .unwrap();
    let relative = query.resolve(now).unwrap().window.unwrap();
    assert_eq!(relative.from_ms, now - 60_000);
    let query: Query = serde_json::from_value(json!({
        "kind":"series","from_ms":(now-60_000).to_string(),"to_ms":now.to_string(),
        "metric_ids":crate::otlp::SESSION_SWITCH_DURATION
    }))
    .unwrap();
    let window = query.resolve(now).unwrap().window.unwrap();
    assert!(window.contains(now - 60_000));
    assert!(!window.contains(now));
    assert_eq!(relative, window);
    let cursor: Query =
        serde_json::from_value(json!({"kind":"trace","cursor":"a".repeat(32),"window":"1h"}))
            .unwrap();
    assert!(cursor.continuation().is_err());
    assert!(serde_json::from_value::<Query>(json!({"kind":"find","owner":"untrusted"})).is_err());
}

#[test]
fn diagnostic_snapshot_excludes_late_rows_and_releases_the_writer_between_slices() {
    let tmp = tempfile::tempdir().unwrap();
    let mut writer = SqliteStore::open(tmp.path().join("logs"), true).unwrap();
    let diagnostic = writer.clone();
    let now = crate::logs::now_ms();
    let trace =
        TraceContext::from_browser("00-11111111111111111111111111111111-2222222222222222-01")
            .unwrap();
    let request = |start| crate::otlp::runtime_span("snapshot-test", &make_span(&trace, start));
    let start_ns = crate::runtime_trace::now_ns();
    let first: String = (0..129)
        .map(|offset| request(start_ns + offset).records())
        .collect();
    writer.write(&first, now).unwrap();
    writer
        .write(&request(start_ns + 1).records(), now + 2)
        .unwrap();
    let mut count = 0;
    let mut budget = crate::logs::storage::diagnostics::ScanBudget::new(
        Instant::now() + SOURCE_DEADLINE,
        Arc::new(AtomicBool::new(false)),
    );
    let result = diagnostic.scan_diagnostics(
        now,
        now + 2,
        crate::logs::storage::diagnostics::Selector::Trace {
            trace_id: None,
            record_id: None,
        },
        &mut budget,
        |entry| {
            count += 1;
            assert_eq!(entry.observed_ms, now);
            if count == 1 {
                // Reenter the writer from projection. The caller must never
                // hold a store read lock while processing a retained record.
                writer
                    .write(&request(start_ns + 2).records(), now + 1)
                    .unwrap();
            }
            true
        },
    );
    assert!(result.complete, "{result:?}");
    assert_eq!(count, 129);
}

#[tokio::test]
async fn absent_providers_and_unnegotiated_machines_return_coverage_instead_of_data() {
    let reader = Reader::default();
    let sources = Sources {
        frontend: None,
        frontend_pilot_scope: "off",
        logs: None,
        ui_logs: UiLogs::disabled(),
        store: None,
        hub: Hub::new(),
        connected_machines: vec!["hawk".into()],
    };
    let query = serde_json::from_value(
        json!({"kind":"find","population":"server_resource","machines":"controller,hawk"}),
    )
    .unwrap();
    let page: Value = serde_json::to_value(
        reader
            .read(sources, PrincipalScope::All, "operator".into(), query)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(page["providers"][1]["acquisition"], "not_installed");
    assert_eq!(page["targets"][1]["availability"], "unsupported");
    assert!(page["result"]["rows"].as_array().unwrap().is_empty());
    assert_eq!(page["coverage"]["population"], "unavailable");
    assert!(page["next_cursor"].is_null());
}
