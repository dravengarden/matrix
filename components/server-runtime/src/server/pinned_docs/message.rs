//! Pin a durable assistant Markdown row, not pending input or model-supplied
//! text. Legacy/no-ID transcript rows have the UI's "<session>:<seq>" identity.

use super::*;
use std::time::Duration;

const PAGE_ROWS: i64 = 4;
const MAX_PAGES: usize = 512;

pub(super) async fn read(
    state: &AppState,
    owner: &str,
    session_id: &str,
    message_id: &str,
) -> Result<Option<(String, bool)>> {
    session(state, owner, session_id)?;
    let epoch = state.hub.clear_epoch(session_id);
    // The hot log can contain chunks still in the persistence FIFO. Wait for
    // its existing writes; never substitute a queued/hot-only message.
    if let Some(barrier) = state.hub.store_barrier_for(&[session_id.to_owned()])
        && !matches!(
            tokio::time::timeout(Duration::from_secs(5), barrier).await,
            Ok(Ok(Ok(true)))
        )
    {
        return Err(Failure::unavailable(
            "Durable transcript is not yet available",
        ));
    }
    let store = store(state)?;
    let anchor = match message_id
        .strip_prefix(session_id)
        .and_then(|tail| tail.strip_prefix(':'))
    {
        Some(seq) => seq.parse::<i64>().ok().filter(|seq| *seq >= 0),
        None => {
            store
                .pinned_doc_message_anchor(owner, session_id, message_id)
                .await?
        }
    };
    let Some(anchor) = anchor else {
        return Ok(None);
    };
    let result = read_from(store, session_id, anchor).await?;
    if state.hub.clear_epoch(session_id) != epoch || epoch.is_none() {
        return Err(Failure::conflict(
            "Transcript changed during the source read",
        ));
    }
    session(state, owner, session_id)?;
    Ok(result)
}

#[derive(Default)]
struct Message {
    native_id: Option<String>,
    started: bool,
    text: String,
    truncated: bool,
}

enum Step {
    Continue,
    End,
    Invalid,
}

impl Message {
    fn push(&mut self, payload: &Value) -> Step {
        let Some(update) = payload.get("update") else {
            // Lifecycle repeats may arrive mid-word but are not transcript
            // rows, except a painted crash/interruption. Turn/permission
            // boundaries end the reply.
            return if self.started
                && (payload["kind"] == "permission_resolved"
                    || (payload["kind"] == "lifecycle"
                        && !matches!(payload["status"].as_str(), Some("crashed" | "interrupted"))))
            {
                Step::Continue
            } else {
                Step::End
            };
        };
        let kind = update["sessionUpdate"].as_str();
        if kind != Some("agent_message_chunk") || update.pointer("/_cowboy/subagent").is_some() {
            if !self.started {
                return Step::Invalid;
            }
            // Only a painted in-band row ends the rendered assistant reply.
            // Plan/config/usage and existing tool status updates are metadata;
            // Call/subagent observations never become its Markdown text.
            return match kind {
                Some(
                    "user_message_chunk"
                    | "agent_thought_chunk"
                    | "tool_call"
                    | "notice"
                    | "compaction_update"
                    | "compaction_summary_chunk"
                    | "cowboy_fork_origin",
                ) => Step::End,
                Some(kind) if crate::context_rollover::is_boundary_update(kind) => Step::End,
                _ => Step::Continue,
            };
        }
        let native = update["messageId"].as_str();
        if self.started && self.native_id.as_deref() != native {
            return Step::End;
        }
        self.started = true;
        self.native_id = native.map(str::to_owned);
        if update.pointer("/content/type").and_then(Value::as_str) == Some("text")
            && let Some(chunk) = update.pointer("/content/text").and_then(Value::as_str)
        {
            let room = MAX_SNAPSHOT_BYTES - self.text.len();
            let end = chunk.floor_char_boundary(chunk.len().min(room));
            self.text.push_str(&chunk[..end]);
            if end < chunk.len() {
                self.truncated = true;
                return Step::End;
            }
        }
        Step::Continue
    }

    fn finish(self) -> Option<(String, bool)> {
        (!self.text.trim().is_empty()).then_some((self.text, self.truncated))
    }
}

async fn read_from(store: &Store, session: &str, anchor: i64) -> Result<Option<(String, bool)>> {
    let mut after = anchor - 1;
    let mut message = Message::default();
    for _ in 0..MAX_PAGES {
        let rows = store
            .durable_session_events_after(session, after, PAGE_ROWS)
            .await?;
        if rows.is_empty() {
            return Ok(message.finish());
        }
        for (seq, payload) in rows {
            if !message.started && seq != anchor {
                return Ok(None);
            }
            match message.push(&payload) {
                Step::Continue => after = seq,
                Step::End => return Ok(message.finish()),
                Step::Invalid => return Ok(None),
            }
        }
    }
    Err(Failure::unavailable(
        "Durable message exceeds the bounded event scan",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_doc_message_joins_durable_chunks_across_invisible_observations() {
        let mut message = Message::default();
        let chunk = |text| {
            json!({"kind":"update","update":{
                "sessionUpdate":"agent_message_chunk","messageId":"reply","content":{"type":"text","text":text}
            }})
        };
        assert!(matches!(message.push(&chunk("First ")), Step::Continue));
        for row in [
            json!({"kind":"lifecycle","status":"busy"}),
            json!({"kind":"update","update":{"sessionUpdate":"plan"}}),
            json!({"kind":"update","update":{"sessionUpdate":"tool_call_update"}}),
            json!({"kind":"update","update":{"sessionUpdate":"cowboy_call_anchor"}}),
        ] {
            assert!(matches!(message.push(&row), Step::Continue));
        }
        assert!(matches!(message.push(&chunk("part")), Step::Continue));
        assert!(matches!(
            message.push(&json!({"kind":"turn_end"})),
            Step::End
        ));
        assert_eq!(message.finish(), Some(("First part".into(), false)));
    }
}
