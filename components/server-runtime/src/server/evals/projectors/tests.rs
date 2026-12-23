use std::collections::HashMap;

use serde_json::json;

use crate::agent_model::Event;
use crate::store::eval_facts::{EvalAccountWindow, EvalsMode, Family};
use crate::store::fixtures::session;
use cowboy::model::Envelope;

use super::*;

fn prompt(session: &str, seq: u64) -> Envelope {
    Envelope {
        session_id: session.to_owned(),
        seq,
        cmid: None,
        event: Event::Update {
            update: json!({
                "sessionUpdate":"user_message_chunk","content":{"type":"text","text":"fixture"},
            }),
        },
    }
}

fn end(session: &str, seq: u64) -> Envelope {
    Envelope {
        session_id: session.to_owned(),
        seq,
        cmid: None,
        event: Event::TurnEnd {
            stop_reason: "end_turn".into(),
            usage: None,
        },
    }
}

async fn events_resume_contract(store: &Store) {
    let id = "eval-projector-old";
    let mut meta = session(id);
    meta.created_at_ms = Some(1_700_000_000_000);
    store.insert_session(&meta).await.unwrap();
    store.set_evals_mode(EvalsMode::Monitor);
    store
        .upsert_event_batch(
            &[prompt(id, 0), end(id, 1), prompt(id, 2)],
            &HashMap::from([(id.to_owned(), 3)]),
        )
        .await
        .unwrap();
    let mut worker = events::Events::new(None);
    worker.step(store).await.unwrap();
    worker.step(store).await.unwrap();
    let key = EvalSessionKey {
        session_id: id.into(),
        session_created_at_ms: meta.created_at_ms.unwrap(),
    };
    assert_eq!(store.eval_session_cursor(&key).await.unwrap(), Some(1));
    assert_eq!(
        store.eval_health_counts(0).await.unwrap().facts[&Family::UserTurn],
        1
    );

    store
        .upsert_event_batch(&[end(id, 3)], &HashMap::from([(id.to_owned(), 4)]))
        .await
        .unwrap();
    let lower = "eval-projector-a";
    store.insert_session(&session(lower)).await.unwrap();
    store
        .upsert_event_batch(
            &[prompt(lower, 0), end(lower, 1)],
            &HashMap::from([(lower.to_owned(), 2)]),
        )
        .await
        .unwrap();

    for _ in 0..2 {
        let mut restarted = events::Events::new(None);
        for _ in 0..3 {
            restarted.step(store).await.unwrap();
        }
        let counts = store.eval_health_counts(0).await.unwrap();
        assert_eq!(counts.facts[&Family::Turn], 3);
        assert_eq!(counts.facts[&Family::UserTurn], 3);
        assert_eq!(counts.facts[&Family::Cost], 3);
        assert_eq!(store.eval_session_cursor(&key).await.unwrap(), Some(3));
        let text_keys = store.eval_user_turn_text_keys(&key).await.unwrap();
        assert_eq!(text_keys.len(), 2);
        assert_eq!(text_keys[0], text_keys[1]);
    }
}

async fn store(url: &str) -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect(url, dir.path().to_path_buf()).await.unwrap();
    store.migrate().await.unwrap();
    (dir, store)
}

#[tokio::test]
async fn projector_resumes_from_watermark_without_duplicates() {
    let (_dir, store) = store("sqlite::memory:").await;
    events_resume_contract(&store).await;
}

#[tokio::test]
#[ignore = "requires isolated COWBOY_TEST_POSTGRES_URL"]
async fn postgres_projector_resumes_from_watermark_without_duplicates() {
    let url = std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap();
    let (_dir, store) = store(&url).await;
    events_resume_contract(&store).await;
}

async fn window_reset_contract(store: &Store) {
    store.set_evals_mode(EvalsMode::Monitor);
    let now = now_ms() - 1000;
    let first = EvalAccountWindow {
        account_id: "eval-window-account".into(),
        provider: "claude-code".into(),
        limit_id: "claude.secondary".into(),
        used_ppm: 250_000,
        observed_at_ms: now - 500,
        resets_at_ms: Some(now),
    };
    let last = EvalAccountWindow {
        observed_at_ms: now - 100,
        used_ppm: 750_000,
        ..first.clone()
    };
    let next = EvalAccountWindow {
        observed_at_ms: now,
        used_ppm: 50_000,
        resets_at_ms: Some(now + 10_000),
        ..first.clone()
    };
    for row in [&first, &last, &next] {
        store.insert_eval_account_window(row).await.unwrap();
    }
    let previous = store.eval_account_window_before(&next).await.unwrap();
    assert_eq!(previous.as_ref(), Some(&last));
    let fact = windows::window_fact(&next, previous.as_ref()).unwrap();
    assert_eq!(fact.dims["phase"], "reset");
    assert_eq!(fact.dims["limit_id"], "claude");
    assert_eq!(fact.dims["window"], "secondary");
    assert_eq!(fact.measures["expired_unused_ppm"], 250_000);
    assert_eq!(fact.measures["used_ppm"], 50_000);
    assert_eq!(
        windows::window_fact(&last, Some(&first)).unwrap().dims["phase"],
        "observed"
    );
    for _ in 0..2 {
        assert_eq!(windows::step(store).await.unwrap(), Step::Idle);
    }
    assert_eq!(
        store.eval_health_counts(0).await.unwrap().facts[&Family::AccountWindow],
        3
    );
}

#[tokio::test]
async fn sqlite_account_window_reset_uses_last_pre_reset_snapshot() {
    let (_dir, store) = store("sqlite::memory:").await;
    window_reset_contract(&store).await;
}

#[tokio::test]
#[ignore = "requires isolated COWBOY_TEST_POSTGRES_URL"]
async fn postgres_account_window_reset_uses_last_pre_reset_snapshot() {
    let url = std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap();
    let (_dir, store) = store(&url).await;
    window_reset_contract(&store).await;
}

async fn request_and_incident_contract(store: &Store) {
    store.set_evals_mode(EvalsMode::Monitor);
    let id = "eval-request-session";
    let mut meta = session(id);
    meta.provider = "claude-code".into();
    store.insert_session(&meta).await.unwrap();
    let now = now_ms() - 2_000;
    let attempt = crate::store::cache_events::Attempt {
        id: "req".into(),
        native: "native".into(),
        native_turn: None,
        cowboy_turn: None,
        account: "account".into(),
        effort: Some("high".into()),
        start_ms: now,
        end_ms: now + 200,
        start_source: "source".into(),
        usage_source: "source".into(),
        index: None,
        success: true,
        role: "parent".into(),
        model: Some("claude-opus-5-5".into()),
        epoch: "ep".into(),
        generation: "gen".into(),
        route: "route".into(),
        prefix: "prefix".into(),
        compacted: None,
        date: None,
        input: Some(5),
        read: Some(30),
        write: Some(10),
        write_5m: Some(0),
        write_1h: Some(10),
        output: Some(20),
    };
    let payload = serde_json::to_string(&attempt).unwrap();
    store.execute_for_test(&format!(
        "INSERT INTO session_cache_events
         (session_id, event_id, owner_user_id, provider, account_id, at_ms, kind, payload, agent_no)
         VALUES ('{id}', 'attempt:ep:req', 'owner', 'claude-code', 'account', {now}, 'request_observed', '{payload}', 1),
                ('{id}', 'turn:t', 'owner', 'claude-code', 'account', {now}, 'request_observed', '{{}}', 1),
                ('{id}', 't', 'owner', 'claude-code', 'account', {now}, 'wake_classified',
                 '{{\"class\":\"warm\",\"gap_ms\":150,\"context_tokens\":27}}', 1)"
    )).await.unwrap();
    let gateway: crate::machine_protocol::ProviderUsageEvent = serde_json::from_value(json!({
        "schema_version":1,"producer_id":"projector-gateway","sequence":1,"occurred_at_ms":now,
        "account_fingerprint":"0123456789abcdef","provider":"deepseek","agent":"claude",
        "model":"deepseek-flash","status":200,"input_tokens":80,"output_tokens":20,
        "reasoning_tokens":10,"cache_hit_tokens":50,"cache_miss_tokens":30
    }))
    .unwrap();
    store
        .ingest_provider_usage("hawk", "projector-gateway", &[gateway])
        .await
        .unwrap();
    let incident = crate::store::RuntimeIncidentWrite {
        id: "eval-incident".into(),
        occurred_at_ms: now,
        source: "runtime".into(),
        classification: "runtime_failure".into(),
        severity: "error".into(),
        state: "active".into(),
        summary: "Runtime stopped".into(),
        fingerprint: "fixture".into(),
        session_id: Some(id.into()),
        client_id: None,
        machine_id: Some("hawk".into()),
        trace_id: None,
        build: None,
        evidence_start_ms: now,
        evidence_end_ms: now,
        detail: json!({}),
    };
    store.upsert_runtime_incident(&incident).await.unwrap();
    for _ in 0..2 {
        assert_eq!(requests::cache_step(store, true).await.unwrap(), Step::Idle);
        assert_eq!(
            requests::cache_step(store, false).await.unwrap(),
            Step::Idle
        );
        assert_eq!(requests::gateway_step(store).await.unwrap(), Step::Work);
        assert_eq!(requests::gateway_step(store).await.unwrap(), Step::Idle);
        assert_eq!(historical::incident_step(store).await.unwrap(), Step::Idle);
    }
    let counts = store.eval_health_counts(0).await.unwrap();
    assert_eq!(counts.facts[&Family::LlmRequest], 2);
    assert_eq!(counts.facts[&Family::Cost], 2);
    assert_eq!(counts.facts[&Family::CacheEvent], 1);
    assert_eq!(counts.facts[&Family::ExecutionEvent], 1);
    let source = crate::store::eval_sources::EvalProducer {
        machine_id: "hawk".into(),
        producer_id: "projector-gateway".into(),
    };
    let requests = store
        .usage_requests((&source.machine_id, &source.producer_id), 0, 1)
        .await
        .unwrap();
    let [fact, _] = requests[0].facts(&source).unwrap();
    assert_eq!(fact.measures["input"], 80);
    assert_eq!(fact.measures["uncached_input"], 30);
    let requests = store
        .cache_observations(true, 0, now, EvalTimeKey::default().parts(), 10)
        .await
        .unwrap();
    let request = requests.iter().find(|row| row.is_claude_request()).unwrap();
    let [fact, _] = request.claude_facts(Default::default()).unwrap();
    assert_eq!(fact.measures["input"], 45);
    assert_eq!(fact.measures["uncached_input"], 5);
    assert_eq!(fact.dims["retention"], "1h");
}

#[tokio::test]
async fn sqlite_eval_durable_request_and_incident_replays() {
    let (_dir, store) = store("sqlite::memory:").await;
    request_and_incident_contract(&store).await;
}

#[tokio::test]
#[ignore = "requires isolated COWBOY_TEST_POSTGRES_URL"]
async fn postgres_eval_durable_request_and_incident_replays() {
    let url = std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap();
    let (_dir, store) = store(&url).await;
    request_and_incident_contract(&store).await;
}
