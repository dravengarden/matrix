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
    use crate::server::{EventReducer, StoreWrite, store_writer_tests::test_session_meta};
    use serde_json::json;

    async fn writer(url: &str) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::connect(url, dir.path().to_owned()).await.unwrap();
        store.migrate().await.unwrap();
        store
            .insert_user(&crate::store::ProductUser {
                id: "11111111111111111111111111111111".into(),
                username: "piowner".into(),
                password_algo: "argon2id".into(),
                password_hash: "test-hash".into(),
                created_at_ms: 1000,
                updated_at_ms: 1000,
                disabled_at_ms: None,
            })
            .await
            .unwrap();
        let mut meta = test_session_meta("pi-writer");
        meta.provider = "matrix-pi-anthropic".into();
        meta.provider_account_id = "22222222-2222-2222-2222-222222222222".parse().unwrap();
        meta.owner_user_id = Some("11111111111111111111111111111111".into());
        store.insert_session(&meta).await.unwrap();
        let append = |seq, event| {
            StoreWrite::AppendEvent(Envelope {
                seq,
                session_id: meta.id.clone(),
                cmid: None,
                event,
            })
        };
        let mut queue = super::super::PendingQueue::new();
        let mut reducer = EventReducer::default();
        let error = append(
            1,
            Event::Update {
                update: json!({"sessionUpdate":"model_error","data":{"quota":{"rate_limit":{
                    "provider":"anthropic","observed_at":"2026-12-01T00:00:00Z","headers":{"retry-after":"30"},"status":429
                }}}}),
            },
        );
        let usage = append(
            3,
            Event::Update {
                update: json!({"sessionUpdate":"usage_update","_meta":{"quota":{
                    "model_usage":[{"model":"anthropic/claude-opus-5-5","token_count":{"inputTokens":100,"cachedInputTokens":20,"outputTokens":10,
                        "cache_write_5m_tokens":0,"cache_write_1h_tokens":30}}]
                }}}),
            },
        );
        let end = append(
            4,
            Event::TurnEnd {
                stop_reason: "EndTurn".into(),
                usage: Some(crate::agent_model::TurnUsage {
                    total_tokens: 110,
                    input_tokens: 100,
                    output_tokens: 10,
                    cached_input_tokens: Some(20),
                    cache_write_tokens: Some(30),
                    uncached_input_tokens: Some(80),
                    reasoning_tokens: Some(5),
                }),
            },
        );
        for batch in [
            vec![error],
            vec![
                append(
                    2,
                    Event::TurnEnd {
                        stop_reason: "Error".into(),
                        usage: None,
                    },
                ),
                usage,
            ],
            vec![end],
        ] {
            assert!(
                super::super::apply_store_batch_with_acks(
                    &store,
                    &mut reducer,
                    &mut queue,
                    batch,
                    None
                )
                .await
            );
        }
        let view = store
            .passive_usage(
                "11111111111111111111111111111111",
                &meta.provider,
                "22222222-2222-2222-2222-222222222222",
                chrono::Utc::now().timestamp_millis() + 1000,
            )
            .await
            .unwrap();
        assert_eq!(view["rate_limit"]["status"], 429, "{view}");
        assert_eq!(view["last_429"]["retry_after"], "30");
        assert_eq!(view["days_30"]["write_1h"], 30);
        assert_eq!(view["days_30"]["write_5m"], 0);
        assert_eq!(view["days_30"]["input"], 100);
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
