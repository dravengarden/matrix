//! Read the watch's own turn from canonical durable events, even after its
//! echo has left the Controller's bounded transcript.
use super::{StorageBackend, Store};
use crate::store::observed_sql as sql;
use crate::store::transcript_steps::TURN_END;
use crate::store::transcripts::{Find, Kind, Order, Row, Transcript};
use anyhow::{Context, Result};
use serde_json::Value;
use std::ops::{ControlFlow, Range};

#[derive(Debug, PartialEq, Eq)]
pub enum DurablePromptBoundary {
    Open,
    Finished {
        stop_reason: String,
        end_seq: u64,
        final_text: String,
        tool_calls: u32,
        usage: Option<crate::agent_model::TurnUsage>,
    },
    Interrupted,
}

#[derive(Debug, PartialEq, Eq)]
pub struct DurablePromptEvidence {
    pub echo_seq: u64,
    pub boundary: DurablePromptBoundary,
}

/// The one turn of a managed call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallTurn {
    /// `None` while no end is stored, also after a crash.
    pub stop_reason: Option<String>,
    pub final_text: String,
    pub generated_images: Vec<Value>,
    pub usage: Option<crate::agent_model::TurnUsage>,
}

/// Collect the final assistant message walking backwards. This mirrors the
/// message-selection rule of the Hub's managed-turn reader: advisory and
/// steering updates do not end the answer, and a native message ID change
/// or a non-advisory update ends the preceding message.
pub struct FinalAssistantText {
    after_answer: bool,
    message_id: Option<String>,
    chunks: Vec<String>,
    identified_len: usize,
}

impl FinalAssistantText {
    pub fn new(provider: &str, version: &str) -> Self {
        Self {
            // This is the first Antigravity release whose proxy validates
            // the marker (stripping any native copy of it).
            after_answer: provider == "antigravity"
                && semver::Version::parse(version)
                    .is_ok_and(|version| version >= semver::Version::new(0, 2, 15)),
            message_id: None,
            chunks: Vec::new(),
            identified_len: 0,
        }
    }

    /// Returns false when the preceding rows cannot belong to the answer.
    pub fn push(&mut self, update: &Value) -> bool {
        match update["sessionUpdate"].as_str() {
            Some("agent_message_chunk") => {
                let id = update["messageId"].as_str();
                if id.is_some_and(|id| self.message_id.as_deref().is_some_and(|known| known != id))
                {
                    return false;
                }
                if let Some(text) = update.pointer("/content/text").and_then(Value::as_str) {
                    self.chunks.push(text.to_owned());
                }
                if let Some(id) = id {
                    self.message_id.get_or_insert_with(|| id.to_owned());
                    self.identified_len = self.chunks.len();
                }
                true
            }
            Some(
                "user_message_chunk"
                | "agent_thought_chunk"
                | "usage_update"
                | "available_commands_update"
                | "current_mode_update"
                | "config_option_update"
                | "notice",
            )
            | None => true,
            Some(_) => {
                self.after_answer
                    && update.pointer("/_meta/cowboy.dev~1afterAnswer") == Some(&Value::Bool(true))
            }
        }
    }

    pub fn finish(mut self) -> String {
        if self.message_id.is_some() {
            // Unlabelled chunks may continue a labelled message, but any
            // before its first ID belonged to the preceding message.
            self.chunks.truncate(self.identified_len);
        }
        self.chunks.into_iter().rev().collect()
    }
}

/// How many tools a turn called. Updates of a call without an ID belong to it.
#[derive(Default)]
struct ToolCalls {
    named: std::collections::HashSet<String>,
    unnamed: usize,
}

impl ToolCalls {
    fn push(&mut self, row: &Row) {
        match row.text("/update/toolCallId") {
            Some(id) if !id.is_empty() => {
                self.named.insert(id.to_owned());
            }
            _ if row.text("/update/sessionUpdate") == Some("tool_call") => self.unnamed += 1,
            _ => {}
        }
    }

    fn count(&self) -> u32 {
        u32::try_from(self.named.len() + self.unnamed).unwrap_or(u32::MAX)
    }
}

const TOOLS: [Kind; 2] = [Kind::Update("tool_call"), Kind::Update("tool_call_update")];

async fn final_text(
    rows: &mut Transcript<'_>,
    turn: Range<u64>,
    mut answer: FinalAssistantText,
) -> Result<String> {
    let newest = Find {
        range: turn,
        order: Order::Newest,
        ..Find::default()
    };
    rows.each(newest, |row| match row.payload.get("update") {
        Some(update) if !answer.push(update) => ControlFlow::Break(()),
        _ => ControlFlow::Continue(()),
    })
    .await?;
    Ok(answer.finish())
}

fn usage(end: &Row) -> Option<crate::agent_model::TurnUsage> {
    let usage = end.payload.get("usage").filter(|value| !value.is_null())?;
    serde_json::from_value(usage.clone()).ok()
}

async fn finished(
    rows: &mut Transcript<'_>,
    turn: Range<u64>,
    end: &Row,
    answer: FinalAssistantText,
) -> Result<DurablePromptBoundary> {
    let stop_reason = end
        .text("/stop_reason")
        .context("missing durable prompt stop reason")?;
    let mut tools = ToolCalls::default();
    let calls = Find {
        range: turn.clone(),
        kinds: &TOOLS,
        ..Find::default()
    };
    rows.each(calls, |row| {
        tools.push(row);
        ControlFlow::Continue(())
    })
    .await?;
    Ok(DurablePromptBoundary::Finished {
        stop_reason: stop_reason.to_owned(),
        end_seq: end.seq,
        final_text: final_text(rows, turn, answer).await?,
        tool_calls: tools.count(),
        usage: usage(end),
    })
}

impl Store {
    /// The turn of the session from `from_seq` on, until its first end: the same
    /// as `Hub::managed_turn` reads from memory. Without an end it is what was
    /// said so far.
    ///
    /// # Errors
    /// When a row cannot be read or decoded. That is not an empty answer.
    pub async fn call_turn(&self, session_id: &str, from_seq: u64) -> Result<CallTurn> {
        let (provider, version) = self
            .answering_provider(session_id)
            .await?
            .context("session of a call")?;
        let mut rows = self.transcript(session_id).await?;
        let first_end = Find {
            range: from_seq..u64::MAX,
            kinds: &[TURN_END],
            limit: 1,
            ..Find::default()
        };
        let end = rows.find(&first_end).await?.pop();
        let turn = from_seq..end.as_ref().map_or(u64::MAX, |end| end.seq);
        let final_text = final_text(
            &mut rows,
            turn.clone(),
            FinalAssistantText::new(&provider, &version),
        )
        .await?;
        let mut generated_images = Vec::new();
        let tools = Find {
            range: turn,
            kinds: &TOOLS,
            ..Find::default()
        };
        rows.each(tools, |row| {
            let update = &row.payload["update"];
            if crate::managed_calls::media::generated_update(update) {
                generated_images.push(update.clone());
            }
            ControlFlow::Continue(())
        })
        .await?;
        let stop_reason = |end: &Row| end.text("/stop_reason").map(str::to_owned);
        Ok(CallTurn {
            stop_reason: match &end {
                Some(end) => Some(stop_reason(end).context("missing stop reason")?),
                None => None,
            },
            final_text,
            generated_images,
            usage: end.as_ref().and_then(usage),
        })
    }

    async fn answering_provider(&self, session_id: &str) -> Result<Option<(String, String)>> {
        let query = "SELECT provider, provider_version FROM sessions WHERE id = $1";
        macro_rules! read {
            ($db:expr) => {
                sql::query_as(query)
                    .bind(session_id)
                    .fetch_optional(&$db.pool)
                    .await?
            };
        }
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => read!(db),
            StorageBackend::Sqlite(db) => read!(db),
        })
    }

    pub async fn prompt_turn_evidence(
        &self,
        session_id: &str,
        cmid: &str,
    ) -> Result<Option<DurablePromptEvidence>> {
        let provider = self.answering_provider(session_id).await?;
        let mut rows = self.transcript(session_id).await?;
        let Some(echo_seq) = rows.latest_echo(cmid).await? else {
            return Ok(None);
        };
        let boundary = match rows.turn_boundary(echo_seq, cmid).await? {
            None => DurablePromptBoundary::Open,
            Some(end) if end.payload["kind"] == "turn_end" => {
                let (provider, version) = provider.context("session of a durable prompt")?;
                let answer = FinalAssistantText::new(&provider, &version);
                finished(&mut rows, echo_seq + 1..end.seq, &end, answer).await?
            }
            Some(_) => DurablePromptBoundary::Interrupted,
        };
        Ok(Some(DurablePromptEvidence { echo_seq, boundary }))
    }

    pub async fn has_unretired_prompt_dispatch(
        &self,
        session_id: &str,
        cmid: &str,
    ) -> Result<bool> {
        // The existing PostgreSQL and SQLite retirement migrations both use
        // INTEGER (0/1), not a PostgreSQL boolean.
        match &self.backend {
            StorageBackend::Postgres(db) => Ok(sql::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM prompt_dispatches WHERE session_id = $1 AND cmid = $2 AND undelivered_retired = 0)",
            ).bind(session_id).bind(cmid).fetch_one(&db.pool).await?),
            StorageBackend::Sqlite(db) => Ok(sql::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM prompt_dispatches WHERE session_id = ?1 AND cmid = ?2 AND undelivered_retired = 0)",
            ).bind(session_id).bind(cmid).fetch_one(&db.pool).await?),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_model::Event;
    use crate::model::Envelope;
    use crate::prompt_origin::{DeliveryOrigin, PromptDispatchRecord};
    use serde_json::json;

    const SESSION: &str = "prompt-evidence-target";

    fn update(seq: u64, cmid: Option<&str>, update: Value) -> Envelope {
        Envelope {
            session_id: SESSION.into(),
            seq,
            event: Event::Update { update },
            cmid: cmid.map(str::to_owned),
        }
    }

    fn echo(seq: u64, cmid: &str, steering: bool) -> Envelope {
        let mut row = json!({
            "sessionUpdate": "user_message_chunk",
            "content": {"type": "text", "text": "brief"}
        });
        if steering {
            row["_meta"] = json!({"cowboyDelivery":"current_turn"});
        }
        update(seq, Some(cmid), row)
    }

    fn message(seq: u64, id: Option<&str>, text: &str) -> Envelope {
        let mut row =
            json!({"sessionUpdate":"agent_message_chunk", "content":{"type":"text", "text":text}});
        if let Some(id) = id {
            row["messageId"] = json!(id);
        }
        update(seq, None, row)
    }

    fn end(seq: u64) -> Envelope {
        Envelope {
            session_id: SESSION.into(),
            seq,
            event: Event::TurnEnd {
                stop_reason: "end_turn".into(),
                usage: None,
            },
            cmid: None,
        }
    }

    async fn append(store: &Store, events: &[Envelope]) {
        store
            .upsert_event_batch(events, &std::collections::HashMap::new())
            .await
            .unwrap();
    }

    async fn evidence(store: &Store, cmid: &str) -> Option<DurablePromptEvidence> {
        store.prompt_turn_evidence(SESSION, cmid).await.unwrap()
    }

    #[tokio::test]
    async fn sqlite_prompt_evidence() {
        exercise("sqlite::memory:").await;
    }

    #[tokio::test]
    #[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
    async fn postgres_prompt_evidence() {
        exercise(&std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap()).await;
    }

    async fn exercise(url: &str) {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::connect(url, directory.path().to_owned())
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let mut meta = crate::store::fixtures::session(SESSION);
        meta.provider = "antigravity".into();
        meta.provider_version = "0.2.15".into();
        store.insert_session(&meta).await.unwrap();

        exercise_open(&store).await;
        exercise_finished(&store).await;
        exercise_interrupted(&store).await;
        exercise_dispatch(&store).await;
    }

    async fn exercise_open(store: &Store) {
        assert_eq!(evidence(store, "brief").await, None);
        append(
            store,
            &[
                echo(1, "brief", false),
                echo(2, "brief", false),
                echo(3, "steer", true),
            ],
        )
        .await;
        assert_eq!(
            evidence(store, "brief").await,
            Some(DurablePromptEvidence {
                echo_seq: 2,
                boundary: DurablePromptBoundary::Open,
            })
        );
    }

    async fn exercise_finished(store: &Store) {
        append(
            store,
            &[
                update(
                    4,
                    None,
                    json!({"sessionUpdate":"tool_call", "toolCallId":"first"}),
                ),
                update(
                    5,
                    None,
                    json!({"sessionUpdate":"tool_call_update", "toolCallId":"first"}),
                ),
                update(
                    6,
                    None,
                    json!({"sessionUpdate":"tool_call_update", "toolCallId":"second"}),
                ),
                update(7, None, json!({"sessionUpdate":"tool_call"})),
                update(
                    8,
                    None,
                    json!({"sessionUpdate":"tool_call", "toolCallId":""}),
                ),
                update(
                    9,
                    None,
                    json!({"sessionUpdate":"tool_call_update", "toolCallId":""}),
                ),
                message(10, Some("old"), "not the final answer"),
                message(11, None, "nor this unlabelled continuation"),
                message(12, Some("final"), "last "),
            ],
        )
        .await;
        // A long final block crosses the 256-row backwards page boundary.
        let chunks: Vec<_> = (13..=280).map(|seq| message(seq, None, "x")).collect();
        append(store, &chunks).await;
        append(
            store,
            &[
                message(281, Some("final"), " reply"),
                update(
                    282,
                    None,
                    json!({
                        "sessionUpdate":"tool_call_update", "toolCallId":"first",
                        "_meta": {"cowboy.dev/afterAnswer": true}
                    }),
                ),
                update(283, None, json!({"sessionUpdate":"notice"})),
                end(284),
                echo(285, "later", false),
                message(286, None, "not part of the watched turn"),
            ],
        )
        .await;
        assert_eq!(
            evidence(store, "brief").await,
            Some(DurablePromptEvidence {
                echo_seq: 2,
                boundary: DurablePromptBoundary::Finished {
                    stop_reason: "end_turn".into(),
                    end_seq: 284,
                    final_text: format!("last {} reply", "x".repeat(chunks.len())),
                    tool_calls: 4,
                    usage: None,
                },
            })
        );
        assert_eq!(evidence(store, "missing").await, None);
        assert_eq!(
            store
                .prompt_turn_evidence("other-session", "brief")
                .await
                .unwrap(),
            None
        );
    }

    async fn exercise_interrupted(store: &Store) {
        append(store, &[echo(287, "replacement", false), end(288)]).await;
        assert_eq!(
            evidence(store, "later").await,
            Some(DurablePromptEvidence {
                echo_seq: 285,
                boundary: DurablePromptBoundary::Interrupted,
            })
        );
        assert_eq!(
            evidence(store, "replacement").await,
            Some(DurablePromptEvidence {
                echo_seq: 287,
                boundary: DurablePromptBoundary::Finished {
                    stop_reason: "end_turn".into(),
                    end_seq: 288,
                    final_text: String::new(),
                    tool_calls: 0,
                    usage: None,
                },
            })
        );
    }

    async fn exercise_dispatch(store: &Store) {
        let cmid = "dispatch";
        assert!(
            !store
                .has_unretired_prompt_dispatch(SESSION, cmid)
                .await
                .unwrap()
        );
        let origin = DeliveryOrigin::cowboy("session_notice");
        store
            .record_prompt_dispatch(&PromptDispatchRecord {
                session_id: SESSION.into(),
                cmid: cmid.into(),
                origin: origin.clone(),
                trigger: origin,
                dispatched_at_ms: 100,
                undelivered_retired: false,
                dispatch_seq: 0,
            })
            .await
            .unwrap();
        assert!(
            store
                .has_unretired_prompt_dispatch(SESSION, cmid)
                .await
                .unwrap()
        );
        assert!(
            !store
                .has_unretired_prompt_dispatch("other-session", cmid)
                .await
                .unwrap()
        );
        assert_eq!(evidence(store, cmid).await, None);
        store
            .update_pending_with_notice_ops(SESSION, &[], &[], &[], &[], &[cmid.into()])
            .await
            .unwrap();
        assert!(
            !store
                .has_unretired_prompt_dispatch(SESSION, cmid)
                .await
                .unwrap()
        );
    }

    #[test]
    fn prompt_evidence_ignores_after_answer_only_for_the_validated_proxy() {
        let answer = json!({"sessionUpdate":"agent_message_chunk","content":{"text":"answer"}});
        let late_tool =
            json!({"sessionUpdate":"tool_call_update","_meta":{"cowboy.dev/afterAnswer":true}});
        for (provider, version, trusted) in [
            ("antigravity", "0.2.15", true),
            ("antigravity", "0.2.14", false),
            ("codex", "0.2.15", false),
        ] {
            let mut text = FinalAssistantText::new(provider, version);
            assert_eq!(text.push(&late_tool), trusted);
            if trusted {
                assert!(text.push(&answer));
            }
            assert_eq!(text.finish(), if trusted { "answer" } else { "" });
        }
    }
}
