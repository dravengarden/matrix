use super::*;
use crate::store::eval_facts::tests::fixture;
use crate::store::experiments::{McpCallMode, McpCallStatus, McpProducerKind, McpServerKind};
use crate::store::{ProductUser, fixtures, observed_sql as sql};

pub(super) async fn full_channel_contract(store: &Store) {
    store.set_evals_mode(EvalsMode::Monitor);
    let capture = EvalCapture::new(store.clone(), EvalsMode::Monitor);
    for _ in 0..=CAPACITY {
        capture.emit(footprint());
    }
    assert_eq!(
        capture.counts(),
        CaptureCounts {
            emitted: CAPACITY as u64,
            dropped: 1
        }
    );
    assert_eq!(store.eval_health_counts(0).await.unwrap().rows, 0);
}

async fn seed_assignment(store: &Store) -> ExperimentExposure {
    const OWNER: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    store
        .insert_user(&ProductUser {
            id: OWNER.into(),
            username: "eval-capture-owner".into(),
            password_algo: "argon2id".into(),
            password_hash: "$argon2id$v=19$m=19456,t=2,p=1$dummy$dummy".into(),
            created_at_ms: 123,
            updated_at_ms: 123,
            disabled_at_ms: None,
        })
        .await
        .unwrap();
    let mut session = fixtures::session("sess-eval-capture");
    session.owner_user_id = Some(OWNER.into());
    session.created_at_ms = Some(123);
    store.insert_session(&session).await.unwrap();
    store.execute_for_test(
        "INSERT INTO experiments (id, owner_user_id, name, layer, state, spec_sha256, spec_json, created_at_ms, updated_at_ms)
         VALUES ('capture-exp', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 'Capture fixture', 'cowboy_mcp', 'running',
                 '0000000000000000000000000000000000000000000000000000000000000000', '{}', 123, 123)"
    ).await.unwrap();
    store.execute_for_test(
        "INSERT INTO session_experiment_assignments
            (session_id, session_created_at_ms, experiment_id, experiment_revision, layer, arm_id, assignment_source, resolved_target_json, assigned_at_ms)
         VALUES ('sess-eval-capture', 123, 'capture-exp', 1, 'cowboy_mcp', 'control', 'randomized', '{}', 123)"
    ).await.unwrap();
    ExperimentExposure {
        session_id: session.id,
        session_created_at_ms: 123,
        experiment_id: "capture-exp".into(),
    }
}

fn experiment_fact() -> ExperimentMcpCallFact {
    ExperimentMcpCallFact {
        agent_no: 1,
        session_id: "sess-eval-capture".into(),
        session_created_at_ms: 123,
        producer_kind: McpProducerKind::ControllerAgentApi,
        event_id: "capture-fixture".into(),
        subagent_id: None,
        occurred_at_ms: 1_000,
        ingested_at_ms: 1_000,
        provider: "codex".into(),
        model_bucket: "codex".into(),
        server: McpServerKind::Matrix,
        tool_name: "matrix_read".into(),
        mode: McpCallMode::Direct,
        inner_op: "sessions.info".into(),
        inner_call_bucket: "1".into(),
        help_topic: None,
        is_repeat_help: false,
        is_paginated: false,
        discovery_source: None,
        status: McpCallStatus::Ok,
        error_code: None,
        truncated: false,
        response_bytes: 123,
        duration_ms: 2,
        safety_flag: None,
    }
}

pub(super) async fn mode_off_contract(store: &Store) {
    let exposure = seed_assignment(store).await;
    let capture = EvalCapture::new(store.clone(), EvalsMode::Off);
    capture.emit(footprint());
    capture.mark_session_dirty(EvalSessionKey {
        session_id: exposure.session_id.clone(),
        session_created_at_ms: 123,
    });
    assert!(
        capture
            .dirty_rx
            .lock()
            .as_mut()
            .unwrap()
            .try_recv()
            .is_err()
    );
    capture.submit_experiment(experiment_fact(), Some(exposure.clone()));
    capture.submit_experiment(experiment_fact(), Some(exposure));
    capture.flush().await;

    let check = async {
        use crate::store::fixtures::TestPool;
        const FACTS: &str = "SELECT COUNT(*) FROM experiment_mcp_call_facts";
        const EXPOSURE: &str = "SELECT exposure_state FROM session_experiment_assignments";
        match store.test_pool() {
            TestPool::Postgres(pool) => (
                sql::query_scalar::<_, i64>(FACTS)
                    .fetch_one(pool)
                    .await
                    .unwrap(),
                sql::query_scalar::<_, String>(EXPOSURE)
                    .fetch_one(pool)
                    .await
                    .unwrap(),
            ),
            TestPool::Sqlite(pool) => (
                sql::query_scalar::<_, i64>(FACTS)
                    .fetch_one(pool)
                    .await
                    .unwrap(),
                sql::query_scalar::<_, String>(EXPOSURE)
                    .fetch_one(pool)
                    .await
                    .unwrap(),
            ),
        }
    };
    assert_eq!(check.await, (1, "exposed".to_owned()));
    assert_eq!(store.eval_health_counts(0).await.unwrap().rows, 0);
    assert_eq!(
        capture.counts(),
        CaptureCounts {
            emitted: 2,
            dropped: 0
        }
    );
}

fn footprint() -> EvalFact {
    let mut fact = EvalFact::new(
        Family::PromptFootprint,
        EvalLane::Capture,
        123,
        &("sess-eval-capture", "session_preamble", 123),
    )
    .unwrap();
    fact.dims
        .insert("component".into(), json!("session_preamble"));
    fact.measures.insert("bytes".into(), 42);
    fact
}

async fn shutdown_drain_contract(store: &Store) {
    store.set_evals_mode(EvalsMode::Monitor);
    let capture = EvalCapture::new(store.clone(), EvalsMode::Monitor);
    let mut invalid = footprint();
    invalid
        .dims
        .insert("component".into(), json!("unregistered"));
    capture.emit(invalid);
    capture.emit(footprint());
    let (stop, shutdown) = watch::channel(true);
    capture.run(shutdown).await;
    drop(stop);

    assert_eq!(store.eval_health_counts(0).await.unwrap().rows, 1);
    assert_eq!(
        capture.counts(),
        CaptureCounts {
            emitted: 2,
            dropped: 1
        }
    );
    capture.emit(footprint());
    assert_eq!(
        capture.counts(),
        CaptureCounts {
            emitted: 2,
            dropped: 2
        }
    );
}

#[tokio::test]
async fn sqlite_eval_capture_drains_on_shutdown() {
    let (_dir, store) = fixture("sqlite::memory:").await;
    shutdown_drain_contract(&store).await;
}
