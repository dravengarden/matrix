use std::sync::{Arc, Mutex};

use axum::{Json, Router, extract::State, http::StatusCode, routing::post};

use super::super::projectors::now_ms;
use super::*;
use crate::store::eval_facts::{EvalFact, EvalLane, EvalsMode, Family};

#[derive(Default)]
struct Collector {
    answers: Vec<(StatusCode, Value)>,
    records: Vec<Value>,
}

fn client(url: &str) -> Result<Copy> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    Copy::new(url)
}

async fn collector() -> (Copy, Arc<Mutex<Collector>>) {
    async fn logs(
        State(state): State<Arc<Mutex<Collector>>>,
        Json(body): Json<Value>,
    ) -> (StatusCode, Json<Value>) {
        let mut state = state.lock().unwrap();
        let answer = state.answers.pop().unwrap_or((StatusCode::OK, json!({})));
        if answer == (StatusCode::OK, json!({})) {
            let scope = &body["resourceLogs"][0]["scopeLogs"][0];
            state
                .records
                .extend(scope["logRecords"].as_array().unwrap().iter().cloned());
        }
        (answer.0, Json(answer.1))
    }
    let state = Arc::new(Mutex::new(Collector::default()));
    let app = Router::new()
        .route("/v1/logs", post(logs))
        .with_state(Arc::clone(&state));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (client(&url).unwrap(), state)
}

async fn open(url: &str) -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect(url, dir.path().to_path_buf()).await.unwrap();
    store.migrate().await.unwrap();
    (dir, store)
}

fn fact(n: i64) -> EvalFact {
    let mut fact = EvalFact::new(Family::LaneHealth, EvalLane::Projector, 1_000 + n, &n).unwrap();
    fact.envelope.session_id = Some("sess-a".into());
    fact.dims.insert("lane".into(), json!("capture"));
    fact.measures.insert("dropped".into(), n);
    fact
}

fn sent(collector: &Mutex<Collector>) -> Vec<String> {
    let state = collector.lock().unwrap();
    let key = |record: &Value| {
        let mut all = record["attributes"].as_array().unwrap().iter();
        let key = all.find(|one| one["key"] == "vela.key").unwrap();
        key["value"]["stringValue"].as_str().unwrap().to_owned()
    };
    state.records.iter().map(key).collect()
}

async fn copy_contract(store: &Store) {
    let (copy, collector) = collector().await;
    store.set_evals_mode(EvalsMode::Monitor);
    let facts: Vec<_> = (0..1_001).map(fact).collect();
    store.insert_eval_facts(&facts).await.unwrap();

    // Nothing is read that a running write could still put facts before.
    assert!(!copy.step(store, now_ms() - SETTLE_MS).await.unwrap());
    assert!(sent(&collector).is_empty());

    // A failure, and facts that were refused, leave the cursor where it is.
    let later = now_ms() + 1;
    let refused = json!({"partialSuccess": {"rejectedLogRecords": "1"}});
    collector.lock().unwrap().answers = vec![
        (StatusCode::OK, refused),
        (StatusCode::SERVICE_UNAVAILABLE, json!({})),
    ];
    for _ in 0..2 {
        copy.step(store, later).await.unwrap_err();
        assert_eq!(
            store.eval_copy_cursor(LANE).await.unwrap(),
            EvalCopyCursor::default()
        );
    }

    assert!(copy.step(store, later).await.unwrap());
    assert!(!copy.step(store, later).await.unwrap());
    let mut keys = sent(&collector);
    keys.sort();
    let mut expected: Vec<_> = facts.iter().map(|fact| fact.fact_id.clone()).collect();
    expected.sort();
    assert_eq!(keys, expected);

    // Only what was written since, also if it happened long ago. A fact that is
    // there already is not written again.
    let old = EvalFact::new(Family::Turn, EvalLane::Projector, 1, &"old").unwrap();
    store
        .insert_eval_facts(&[old.clone(), fact(3)])
        .await
        .unwrap();
    assert!(!copy.step(store, now_ms() + 1).await.unwrap());
    assert_eq!(sent(&collector)[1_001..], [old.fact_id]);
    let state = store.eval_projector_cursor(LANE).await.unwrap().unwrap();
    assert_eq!((state.rows_projected, state.last_error_code), (1_002, None));
}

#[tokio::test]
async fn sqlite_facts_are_copied_once_and_in_order() {
    let (_dir, store) = open("sqlite::memory:").await;
    copy_contract(&store).await;
}

#[tokio::test]
#[ignore = "requires an isolated PostgreSQL database"]
async fn postgres_facts_are_copied_once_and_in_order() {
    let (_, url) = std::env::vars()
        .find(|(key, _)| key.ends_with("_TEST_POSTGRES_URL"))
        .expect("isolated PostgreSQL gate required");
    let (_dir, store) = open(&url).await;
    copy_contract(&store).await;
}

#[tokio::test]
async fn a_record_has_all_of_a_fact() {
    let (_dir, store) = open("sqlite::memory:").await;
    store.set_evals_mode(EvalsMode::Monitor);
    let mut source = fact(7);
    source.dims.insert("family".into(), json!("turn"));
    store
        .insert_eval_facts(std::slice::from_ref(&source))
        .await
        .unwrap();
    let stored = store
        .eval_facts_after(&EvalCopyCursor::default(), i64::MAX, 1)
        .await
        .unwrap();
    let record = record(&stored[0]).unwrap();
    assert_eq!(record["timeUnixNano"], "1007000000");
    let written = stored[0].ingested_at_ms.to_string();
    let id = source.fact_id.as_str();
    assert_eq!(
        record["attributes"],
        json!([
            {"key": "vela.key", "value": {"stringValue": id}},
            {"key": "family", "value": {"stringValue": "lane_health"}},
            {"key": "schema_version", "value": {"intValue": "1"}},
            {"key": "ingested_at_ms", "value": {"intValue": written}},
            {"key": "lane", "value": {"stringValue": "projector"}},
            {"key": "session_id", "value": {"stringValue": "sess-a"}},
            {"key": "dim.family", "value": {"stringValue": "turn"}},
            {"key": "dim.lane", "value": {"stringValue": "capture"}},
            {"key": "measure.dropped", "value": {"intValue": "7"}},
        ])
    );
}

#[test]
fn facts_leave_only_to_this_host() {
    for url in ["http://127.0.0.1:4318", "http://[::1]:4318/"] {
        let copy = client(url).map_err(|error| format!("{url}: {error}"));
        assert_eq!(copy.unwrap().endpoint.path(), "/v1/logs");
    }
    for url in [
        "https://127.0.0.1:4318",
        "http://192.0.2.1:4318",
        "http://localhost.example:4318",
        "vela",
    ] {
        assert!(client(url).is_err(), "{url}");
    }
}

#[test]
fn only_an_answer_that_accepts_all_moves_the_copy() {
    for answer in [
        "{}",
        r#"{"partialSuccess":{}}"#,
        r#"{"partialSuccess":{"rejectedLogRecords":"0","errorMessage":""}}"#,
        r#"{"partialSuccess":{"rejectedLogRecords":0}}"#,
    ] {
        assert!(accepts_all(answer.as_bytes()), "{answer}");
    }
    for answer in [
        "",
        "null",
        "[]",
        r#"[{"rejectedLogRecords":0}]"#,
        r#"{"error":"storage unavailable"}"#,
        r#"{"partialSuccess":{"rejectedLogRecords":"1"}}"#,
        r#"{"partialSuccess":{"rejectedLogRecords":2}}"#,
    ] {
        assert!(!accepts_all(answer.as_bytes()), "{answer}");
    }
}
