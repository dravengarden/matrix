use super::{BTreeMap, Envelope, Event, HashMap, Store};
use serde_json::Value;

/// Usage updates can be reduced away or coalesced before a separate end
/// batch. Consume a turn's metadata once, before either reduction.
#[derive(Default)]
pub(super) struct Pending(HashMap<String, Vec<u8>>);

impl Pending {
    pub fn usage(&mut self, session: &str, raw: Option<&Value>) {
        if let Some(raw) = raw {
            self.record(session, raw);
        } else {
            self.0.remove(session);
        }
    }

    /// Take over the usage of a session.
    pub fn take_from(&mut self, other: &mut Self, session: &str) {
        if let Some(usage) = other.0.remove(session) {
            self.0.insert(session.to_owned(), usage);
        }
    }

    pub fn observe(&mut self, env: &Envelope) -> Option<Vec<u8>> {
        match &env.event {
            Event::Update { update } => match update["sessionUpdate"].as_str() {
                Some("user_message_chunk") => self.usage(&env.session_id, None),
                Some("usage_update" | "model_error" | "cowboy_passive_usage") => {
                    self.record(&env.session_id, update)
                }
                _ => {}
            },
            Event::TurnEnd { .. } => return self.0.remove(&env.session_id),
            _ => {}
        }
        None
    }

    fn record(&mut self, session: &str, raw: &Value) {
        let Some(quota) = raw
            .pointer("/_meta/quota")
            .or_else(|| raw.pointer("/data/quota"))
            .or_else(|| raw.pointer("/error/data/quota"))
        else {
            return;
        };
        if quota.get("rate_limit").is_none() && quota.get("model_usage").is_none() {
            return;
        }
        if self.0.len() >= 512 && !self.0.contains_key(session) {
            return;
        }
        if let Ok(bytes) = serde_json::to_vec(quota)
            && bytes.len() <= 16_384
        {
            self.0.insert(session.to_owned(), bytes);
        }
    }
}

pub(super) async fn committed(store: &Store, quotas: BTreeMap<(String, u64), Vec<u8>>) {
    for ((session, seq), quota) in quotas {
        let Ok(quota) = serde_json::from_slice(&quota) else {
            continue;
        };
        if let Err(error) = store.capture_passive_quota(&session, seq, &quota).await {
            tracing::warn!(%error,session,seq,"passive turn evidence write failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime_wire::{Frame, RuntimeEvent, read_frame};
    use crate::server::{EventReducer, store_writer_tests::test_session_meta};
    use crate::server::{Hub, RestoredSession, StoreSink};
    use cowboy::{
        agent_sink::AgentSink,
        worker::{RemoteSink, send_outbox},
    };
    use serde_json::json;

    const OWNER: &str = "11111111111111111111111111111111";
    const ACCOUNT: &str = "22222222-2222-2222-2222-222222222222";

    // Follow the two settlement paths in acp_prompt_finish: r.meta for
    // success, error.data for an error. Exercise the real worker outbox
    // and binary frame codec, without a network or any provider process.
    async fn frames(provider: &str) -> Vec<Frame> {
        let sink = RemoteSink::for_provider_test(provider);
        let usage = crate::agent_model::TurnUsage {
            total_tokens: 110,
            input_tokens: 100,
            output_tokens: 10,
            cached_input_tokens: Some(20),
            cache_write_tokens: Some(30),
            uncached_input_tokens: Some(80),
            reasoning_tokens: Some(5),
        };
        let error = json!({"quota":{"rate_limit":{
            "provider":"anthropic","observed_at":"2026-12-01T00:00:00Z","headers":{"retry-after":"30","authorization":"private"},"status":429
        }},"error":"private"});
        let success = json!({"_meta":{"quota":{
            "rate_limit":{"provider":"anthropic","observed_at":"2026-12-01T00:01:00Z","status":200,
                "headers":{"anthropic-ratelimit-requests-remaining":"12","anthropic-ratelimit-tokens-reset":"2026-12-01T00:02:00Z"}},
            "model_usage":[{"model":"anthropic/claude-opus-5-5","token_count":{"inputTokens":100,"cachedInputTokens":20,"outputTokens":10,
                "cache_write_5m_tokens":0,"cache_write_1h_tokens":30,"extra":"private"}}]
        }}});
        // The second request failed after a prior model call was metered.
        let mut partial = error.clone();
        partial["quota"]["rate_limit"]["observed_at"] = json!("2026-12-01T00:00:30Z");
        partial["quota"]["rate_limit"]["headers"]["retry-after"] = json!("15");
        partial["quota"]["model_usage"] = success["_meta"]["quota"]["model_usage"].clone();
        let counts = &mut partial["quota"]["model_usage"][0]["token_count"];
        counts["cache_write_5m_tokens"] = json!(30);
        counts["cache_write_1h_tokens"] = json!(0);
        for (turn, reason, meta, counts) in [
            ("t1", "error: model request failed", &error, None),
            ("t2", "error: throttled", &partial, Some(usage)),
            ("t3", "EndTurn", &success["_meta"], Some(usage)),
        ] {
            sink.begin_turn("sess-1", turn, turn, None).unwrap();
            sink.record_prompt_observation("sess-1", reason, counts, meta.as_object());
            sink.end_turn("sess-1", Some(turn), counts, reason.into());
        }
        let mut bytes = Vec::new();
        let mut last = 0;
        send_outbox(&sink.shared, &mut bytes, &mut last)
            .await
            .unwrap();
        assert_eq!(last, 9);
        let mut reader = bytes.as_slice();
        let mut frames = Vec::new();
        while let Some(frame) = read_frame(&mut reader).await.unwrap() {
            frames.push(frame);
        }
        frames
    }

    fn project(hub: &Hub, frame: Frame) {
        let Frame::WorkerEvent {
            session_id, event, ..
        } = frame
        else {
            panic!("expected worker frame")
        };
        match event {
            RuntimeEvent::TurnStarted { turn_id, .. } => {
                hub.note_turn_started(&session_id, &turn_id)
            }
            RuntimeEvent::Update { update, cmid } => {
                assert_eq!(update["sessionUpdate"], "usage_update");
                assert!(!update.to_string().contains("private"));
                hub.push_tagged_from_worker(&session_id, Event::Update { update }, cmid);
            }
            RuntimeEvent::TurnEnded {
                turn_id,
                usage,
                stop_reason,
            } => {
                assert!(hub.push_turn_end_if_current(&session_id, &turn_id, stop_reason, usage));
            }
            _ => panic!("unexpected event"),
        }
    }

    async fn writer(url: &str) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::connect(url, dir.path().to_owned()).await.unwrap();
        store.migrate().await.unwrap();
        store
            .insert_user(&crate::store::ProductUser {
                id: OWNER.into(),
                username: "piowner".into(),
                password_algo: "argon2id".into(),
                password_hash: "test-hash".into(),
                created_at_ms: 1000,
                updated_at_ms: 1000,
                disabled_at_ms: None,
            })
            .await
            .unwrap();
        let mut meta = test_session_meta("sess-1");
        meta.provider = "matrix-pi-anthropic".into();
        meta.provider_account_id = ACCOUNT.parse().unwrap();
        meta.owner_user_id = Some(OWNER.into());
        store.insert_session(&meta).await.unwrap();
        let (tx, mut rx) = StoreSink::channel(64, Default::default());
        let hub = Hub::with_store(Some(tx));
        hub.restore_reconciling_runtime(vec![RestoredSession {
            meta: meta.clone(),
            log: vec![],
            event_count: 0,
            reached_start: true,
            next_seq: 1,
            queue: vec![],
            drafts: vec![],
            config_options: None,
            config_preferences: Default::default(),
            mobile_review_state: Value::Null,
            folder_id: None,
            last_event_at_ms: None,
        }]);
        let mut queue = super::super::PendingQueue::new();
        let mut reducer = EventReducer::default();
        let now = || chrono::Utc::now().timestamp_millis() + 1000;
        for (index, frame) in frames(&meta.provider).await.into_iter().enumerate() {
            project(&hub, frame);
            // Force usage and end into different batches. The reducer drops
            // the transient frame while the writer retains its scoped quota.
            while let Ok(write) = rx.try_recv() {
                assert!(
                    super::super::apply_store_batch_with_acks(
                        &store,
                        &mut reducer,
                        &mut queue,
                        vec![write],
                        None
                    )
                    .await
                );
            }
            if index == 2 {
                let error = store
                    .passive_usage(OWNER, &meta.provider, ACCOUNT, now())
                    .await
                    .unwrap();
                assert_eq!(error["rate_limit"]["status"], 429, "{error}");
                assert_eq!(error["days_30"]["turns"], 0);
            }
        }
        let events = store
            .heartbeat_events(OWNER, Some("sess-1"), 0, now())
            .await
            .unwrap();
        assert_eq!(events.len(), 3);
        let payloads: Vec<Value> = events
            .iter()
            .map(|event| serde_json::from_str(&event.payload).unwrap())
            .collect();
        let success = payloads
            .iter()
            .find(|e| e["rate_limit"]["status"] == 200)
            .unwrap();
        assert_eq!(success["models"][0]["write_5m"], 0);
        assert_eq!(success["models"][0]["write_1h"], 30);
        let partial = payloads
            .iter()
            .find(|e| e["rate_limit"]["status"] == 429 && e["models"].is_array())
            .unwrap();
        assert_eq!(partial["models"][0]["write_5m"], 30);
        assert_eq!(partial["models"][0]["write_1h"], 0);
        let view = store
            .passive_usage(OWNER, &meta.provider, ACCOUNT, now())
            .await
            .unwrap();
        assert_eq!(view["rate_limit"]["status"], 200, "{view}");
        assert_eq!(
            view["rate_limit"]["headers"]["anthropic-ratelimit-requests-remaining"],
            "12"
        );
        assert_eq!(view["last_429"]["retry_after"], "15");
        assert_eq!(view["days_30"]["turns"], 2);
        assert_eq!(view["days_30"]["write_1h"], 30);
        assert_eq!(view["days_30"]["write_5m"], 30);
        assert_eq!(view["days_30"]["input"], 200);
        assert_eq!(view["days_30"]["estimated_usd"], 0.001198);
    }

    #[tokio::test]
    async fn sqlite_passive_writer_across_batches() {
        writer("sqlite::memory:").await;
    }
    #[tokio::test]
    #[ignore = "run nix develop -c just test-postgres"]
    async fn postgres_passive_writer_across_batches() {
        writer(&std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap()).await;
    }
}
