use std::collections::HashMap;

use super::*;
use crate::{agent_model::Event, model::Envelope, store::fixtures::session};

fn row(seq: i64, payload: Value) -> EventRow {
    EventRow {
        seq,
        at_ms: seq * 100,
        payload: Some(payload),
    }
}

fn update(seq: i64, update: Value) -> EventRow {
    let mut payload = json!({"kind":"update"});
    payload["update"] = update;
    row(seq, payload)
}

fn user(seq: i64, text: &str, cmid: Option<&str>) -> EventRow {
    row(
        seq,
        json!({
            "kind":"update", "cmid":cmid,
            "update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":text}},
        }),
    )
}

fn end(seq: i64, reason: &str) -> EventRow {
    row(seq, json!({"kind":"turn_end","stop_reason":reason}))
}

fn key() -> EvalSessionKey {
    EvalSessionKey {
        session_id: "sess-eval-events".into(),
        session_created_at_ms: 10,
    }
}

#[test]
fn events_map_pairs_tools_with_their_last_update() {
    let session = key();
    let env = BTreeMap::new();
    let mut mapper = EventMapper::new(
        &session,
        &[3; 32],
        &env,
        &[(0, 1), (1, 2)],
        HashSet::new(),
        None,
    );
    for event in [
        update(
            1,
            json!({"sessionUpdate":"tool_call", "toolCallId":"t", "status":"pending", "kind":"search",
                         "name":"mcp__zion__memory_search"}),
        ),
        update(
            2,
            json!({"sessionUpdate":"tool_call_update", "toolCallId":"t", "status":"failed"}),
        ),
        update(
            3,
            json!({"sessionUpdate":"tool_call_update", "toolCallId":"t", "status":"completed",
                         "content":[{"type":"content","content":{"type":"text","text":"private bytes"}}]}),
        ),
        update(
            4,
            json!({"sessionUpdate":"tool_call_update", "toolCallId":"orphan", "status":"completed"}),
        ),
    ] {
        assert!(mapper.push(&event, None).unwrap().is_empty());
    }
    let facts = mapper.push(&end(5, "end_turn"), None).unwrap();
    let tools: Vec<_> = facts
        .iter()
        .filter(|fact| fact.family == Family::ToolCall)
        .collect();
    assert_eq!(tools.len(), 1);
    let tool = tools[0];
    assert_eq!(tool.dims["status"], "completed");
    assert_eq!(tool.dims["tool_kind"], "search");
    assert_eq!(tool.dims["tool_origin"], "zion_mcp");
    assert_eq!(tool.dims["tool_name"], "memory_search");
    assert_eq!(tool.measures["duration_ms"], 200);
    assert!(tool.measures["response_bytes"] > 13);
    assert_eq!(tool.envelope.agent_no, Some(2));
    assert_eq!(tool.envelope.turn_seq, Some(5));
    assert!(
        !serde_json::to_string(tool)
            .unwrap()
            .contains("private bytes")
    );
    for fact in facts {
        fact.validate().unwrap();
    }
}

#[test]
fn events_map_waits_for_turn_end_and_excludes_notices() {
    let session = key();
    let env = BTreeMap::new();
    let mut mapper = EventMapper::new(&session, &[7; 32], &env, &[], HashSet::new(), None);
    for (index, cmid) in [
        "call-notice:1",
        "bg-command-notice:2",
        "subagent-notice:3",
        "swarm-notice:4",
        "workflow-notice:5",
        "session-notice:6",
    ]
    .iter()
    .enumerate()
    {
        assert!(
            mapper
                .push(
                    &user(i64::try_from(index).unwrap(), "private notice", Some(cmid)),
                    None
                )
                .unwrap()
                .is_empty()
        );
    }
    let facts = mapper.push(&end(6, "end_turn"), None).unwrap();
    assert_eq!(facts.len(), 2);
    assert!(
        mapper
            .push(&user(7, "genuine prompt still in flight", None), None)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn events_map_aggregates_runs_and_tracks_cancellation_and_repeats() {
    let session = key();
    let env = BTreeMap::new();
    let mut mapper = EventMapper::new(&session, &[1; 32], &env, &[], HashSet::new(), None);
    assert!(
        mapper
            .push(&user(1, "test", Some("u")), None)
            .unwrap()
            .is_empty()
    );
    assert!(
        mapper
            .push(&user(2, "  prompt ", None), None)
            .unwrap()
            .is_empty()
    );
    let first = mapper.push(&end(3, "cancelled"), None).unwrap();
    assert!(
        mapper
            .push(&user(4, " test prompt", Some("v")), None)
            .unwrap()
            .is_empty()
    );
    let second = mapper.push(&end(5, "end_turn"), None).unwrap();
    let find = |facts: Vec<EvalFact>| {
        facts
            .into_iter()
            .find(|fact| fact.family == Family::UserTurn)
            .unwrap()
    };
    let first = find(first);
    let second = find(second);
    assert_eq!(first.dims["text_key"], second.dims["text_key"]);
    assert_eq!(first.dims["repeat_of_prior"], false);
    assert_eq!(first.dims["after_cancel"], false);
    assert_eq!(second.dims["repeat_of_prior"], true);
    assert_eq!(second.dims["after_cancel"], true);
    assert_eq!(second.measures["latency_since_turn_end_ms"], 100);
}

#[test]
fn events_map_normalizes_pascal_case_stop_reasons_and_preserves_envelope_model() {
    let session = key();
    let mut env = BTreeMap::new();
    env.insert(
        1,
        EvalEnvelope {
            provider: Some("claude-code".into()),
            model: Some("claude-opus-5-6".into()),
            ..Default::default()
        },
    );
    let mut mapper = EventMapper::new(&session, &[2; 32], &env, &[(0, 1)], HashSet::new(), None);
    assert!(
        mapper
            .push(&user(1, "first attempt", Some("u1")), None)
            .unwrap()
            .is_empty()
    );
    // TurnRow has provider but model = None (legacy row before model fix):
    // envelope model must stay preserved rather than being cleared to None.
    let cache = TurnRow {
        seq: 2,
        provider: Some("claude-code".into()),
        provider_version: Some("3.20.187".into()),
        provider_account_id: Some("acct-1".into()),
        model: None,
        prompt_origin: Some("human".into()),
        idle_gap_ms: None,
        renewed: Some(false),
        compacted: Some(false),
        resume_cause: None,
        input: Some(100),
        uncached_input: Some(20),
        cache_read: Some(80),
        cache_write: Some(0),
        output: Some(50),
        reasoning: None,
    };
    let cancelled = mapper.push(&end(2, "Cancelled"), Some(&cache)).unwrap();
    let turn1 = cancelled
        .iter()
        .find(|fact| fact.family == Family::Turn)
        .unwrap();
    assert_eq!(turn1.dims["stop_reason"], "cancelled");
    assert_eq!(turn1.envelope.model.as_deref(), Some("claude-opus-5-6"));

    assert!(
        mapper
            .push(&user(3, "retry after cancel", Some("u2")), None)
            .unwrap()
            .is_empty()
    );
    let finished = mapper.push(&end(4, "EndTurn"), None).unwrap();
    let turn2 = finished
        .iter()
        .find(|fact| fact.family == Family::Turn)
        .unwrap();
    let user2 = finished
        .iter()
        .find(|fact| fact.family == Family::UserTurn)
        .unwrap();
    assert_eq!(turn2.dims["stop_reason"], "end_turn");
    assert_eq!(user2.dims["after_cancel"], true);
    for fact in cancelled.into_iter().chain(finished) {
        fact.validate().unwrap();
    }
}

#[test]
fn hmac_key_matches_sha256_fixture() {
    // HMAC-SHA256 with a 20-byte key padded out to the ledger's 32 bytes.
    let mut key = [0; 32];
    key[..20].fill(0x0b);
    assert_eq!(hmac_key(&key, b"Hi There"), "b0344c61d8db3853");
}

async fn clear_and_purge_contract(store: &crate::store::Store) {
    use super::super::EvalsMode;
    for (mode, label) in [(EvalsMode::Off, "off"), (EvalsMode::Monitor, "monitor")] {
        store.set_evals_mode(mode);
        for operation in ["clear", "purge"] {
            let id = format!("evt-{label}-{operation}");
            store.insert_session(&session(&id)).await.unwrap();
            let events = [
                Envelope {
                    session_id: id.clone(),
                    seq: 0,
                    cmid: None,
                    event: Event::Update {
                        update: json!({
                            "sessionUpdate":"user_message_chunk","content":{"type":"text","text":"prompt"},
                        }),
                    },
                },
                Envelope {
                    session_id: id.clone(),
                    seq: 1,
                    cmid: None,
                    event: Event::TurnEnd {
                        stop_reason: "end_turn".into(),
                        usage: None,
                    },
                },
            ];
            store
                .upsert_event_batch(&events, &HashMap::from([(id.clone(), 2)]))
                .await
                .unwrap();
            let ids = store.eval_ledger_session_ids().await.unwrap();
            assert!(!ids.contains(&id));
            if operation == "clear" {
                store
                    .clear_conversation(&id, 0, None, None, None)
                    .await
                    .unwrap();
                store.clear_events(&id, 0).await.unwrap();
            } else {
                store.delete_session(&id).await.unwrap();
                assert_eq!(store.purge_deleted(-1).await.unwrap(), 1);
            }
            let ids = store.eval_ledger_session_ids().await.unwrap();
            assert_eq!(ids.contains(&id), mode.enabled());
        }
        let counts = store.eval_health_counts(0).await.unwrap();
        if mode.enabled() {
            assert_eq!(counts.facts[&Family::Turn], 2);
            assert_eq!(counts.facts[&Family::UserTurn], 2);
            assert_eq!(counts.facts[&Family::Cost], 2);
        } else {
            assert_eq!(counts.rows, 0);
        }
    }
}

#[tokio::test]
async fn sqlite_clear_and_purge_keep_eval_facts_and_skip_mode_off() {
    let (_dir, store) = super::super::tests::fixture("sqlite::memory:").await;
    clear_and_purge_contract(&store).await;
}

#[tokio::test]
#[ignore = "requires isolated COWBOY_TEST_POSTGRES_URL"]
async fn postgres_clear_and_purge_keep_eval_facts_and_skip_mode_off() {
    let (_dir, store) = super::super::tests::fixture(&super::super::tests::postgres_url()).await;
    clear_and_purge_contract(&store).await;
}
