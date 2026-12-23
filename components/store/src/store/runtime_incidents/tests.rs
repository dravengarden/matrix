//! The same answers from both backends.
use serde_json::{Value, json};

use crate::store::{DiagnosticLogFilter, RuntimeIncident, RuntimeIncidentWrite, Store};

const T: i64 = 1_900_000_000_000;

fn incident(id: &str, at: i64, session: Option<&str>, detail: Value) -> RuntimeIncidentWrite {
    RuntimeIncidentWrite {
        id: id.into(),
        occurred_at_ms: at,
        source: "controller".into(),
        classification: "worker_lost".into(),
        severity: "warning".into(),
        state: "active".into(),
        summary: "a summary".into(),
        fingerprint: "f".into(),
        session_id: session.map(Into::into),
        client_id: None,
        machine_id: None,
        trace_id: None,
        build: None,
        evidence_start_ms: at - 5,
        evidence_end_ms: at + 5,
        detail,
    }
}

async fn one(store: &Store, id: &str) -> RuntimeIncident {
    let all = store.runtime_incidents(500).await.unwrap();
    all.into_iter().find(|row| row.id == id).unwrap()
}

async fn ids(store: &Store, limit: i64) -> Vec<String> {
    let rows = store.runtime_incidents(limit).await.unwrap();
    rows.into_iter().map(|row| row.id).collect()
}

async fn contract(url: &str) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::connect(url, root.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    assert!(store.runtime_incidents(10).await.unwrap().is_empty());

    // A repeat joins the details and extends the evidence. Nothing else changes.
    let first = incident("a\0b", T, None, json!({"kept": 1, "text": "x\0y"}));
    store.upsert_runtime_incident(&first).await.unwrap();
    let mut again = incident("ab", T + 9, None, json!({"text": null, "new": [2]}));
    again.severity = "critical".into();
    again.evidence_end_ms = T + 1;
    store.upsert_runtime_incident(&again).await.unwrap();
    let row = one(&store, "ab").await;
    assert_eq!(row.detail, json!({"kept": 1, "text": null, "new": [2]}));
    assert_eq!((row.occurred_at_ms, row.evidence_end_ms), (T, T + 5));
    assert_eq!(
        (row.severity.as_str(), row.state.as_str()),
        ("warning", "active")
    );
    assert_eq!((row.recovered_at_ms, row.recovery_outcome), (None, None));

    for (id, before, after, joined) in [
        ("lists", json!([1]), json!([2]), json!([1, 2])),
        (
            "into-list",
            json!([1]),
            json!({"a": 2}),
            json!([1, {"a": 2}]),
        ),
        (
            "onto-list",
            json!({"a": 1}),
            json!([2]),
            json!([{"a": 1}, 2]),
        ),
        ("scalars", json!(1), json!("b"), json!([1, "b"])),
    ] {
        for detail in [before, after] {
            let write = incident(id, T - 100, None, detail);
            store.upsert_runtime_incident(&write).await.unwrap();
        }
        assert_eq!(one(&store, id).await.detail, joined, "{id}");
    }

    // Newest first, and never without a limit.
    let newest = incident("newest", T + 100, Some("gone"), json!({}));
    store.upsert_runtime_incident(&newest).await.unwrap();
    assert_eq!(ids(&store, 2).await, ["newest", "ab"]);
    assert_eq!(ids(&store, 0).await, ["newest"]);
    assert_eq!(ids(&store, i64::MAX).await.len(), 6);

    // The end of an outage concerns active rows of the Controller only.
    let mut worker = incident("worker", T, Some("gone"), json!({}));
    worker.source = "worker".into();
    let mut failed = incident("failed", T, Some("gone"), json!({}));
    failed.state = "failed".into();
    let other = incident("other", T, Some("else"), json!({}));
    for write in [&worker, &failed, &other] {
        store.upsert_runtime_incident(write).await.unwrap();
    }
    let recover = || store.recover_runtime_incident("gone", T + 500, "back");
    assert_eq!(recover().await.unwrap(), 1);
    assert_eq!(recover().await.unwrap(), 0);
    let row = one(&store, "newest").await;
    assert_eq!(row.state, "recovered");
    assert_eq!(row.recovered_at_ms, Some(T + 500));
    assert_eq!(row.recovery_outcome.as_deref(), Some("back"));
    for (id, state) in [
        ("worker", "active"),
        ("failed", "failed"),
        ("other", "active"),
    ] {
        assert_eq!(one(&store, id).await.state, state, "{id}");
    }

    let filter = DiagnosticLogFilter {
        since_ms: T,
        until_ms: T + 100,
        kinds: Vec::new(),
        severities: Vec::new(),
        states: Vec::new(),
        agents: Vec::new(),
        session_ref: None,
        cursor_ms: None,
        cursor_id: None,
        limit: 20,
    };
    let logs = store.diagnostic_logs(&filter).await.unwrap();
    assert_eq!(logs.len(), 5);
    assert!(
        logs.iter()
            .all(|log| log.title.eq_ignore_ascii_case("worker lost")),
        "{logs:?}"
    );
    let detail = store.diagnostic_log_detail("runtime:ab").await.unwrap();
    assert_eq!(detail.unwrap().summary, "a summary");
    let none = store.diagnostic_log_detail("runtime:none").await.unwrap();
    assert!(none.is_none());
}

#[tokio::test]
async fn sqlite_runtime_incident_contract() {
    contract("sqlite::memory:").await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_runtime_incident_contract() {
    let (_, url) = std::env::vars()
        .find(|(key, _)| key.ends_with("_TEST_POSTGRES_URL"))
        .expect("the PostgreSQL gate names an isolated empty database");
    contract(&url).await;
}
