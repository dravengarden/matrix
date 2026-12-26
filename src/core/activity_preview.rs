//! Bounded one-line progress projection for the Background dock. The caller
//! does not hydrate the child conversation or read its durable transcript.
use super::{Envelope, Event, Hub};

pub const EVENTS: usize = 64;
const MESSAGE_CHARS: usize = 640;
const PREVIEW_CHARS: usize = 320;

impl Hub {
    /// None means no such session; an empty string means no activity was
    /// retained for the current turn. Only user-visible assistant/tool updates
    /// contribute, never thought chunks, prompts or tool arguments/output.
    #[must_use]
    pub fn session_activity_preview(&self, session_id: &str) -> Option<String> {
        let sessions = self.inner.sessions.lock();
        let session = sessions.get(session_id)?;
        Some(activity_preview(&session.log))
    }
}

fn compact_line(text: &str) -> String {
    text.chars()
        .take(MESSAGE_CHARS)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(PREVIEW_CHARS)
        .collect()
}

pub fn activity_preview(events: &[Envelope]) -> String {
    let mut reversed = Vec::new();
    for event in events.iter().rev().take(EVENTS) {
        let Event::Update { update } = &event.event else {
            if matches!(event.event, Event::TurnEnd { .. } | Event::Lifecycle { .. }) {
                break;
            }
            continue;
        };
        match update
            .get("sessionUpdate")
            .and_then(serde_json::Value::as_str)
        {
            Some("user_message_chunk" | crate::context_rollover::CLEAR_UPDATE) => break,
            Some("agent_message_chunk") => {
                if let Some(text) = update
                    .get("content")
                    .filter(|content| {
                        content.get("type").and_then(serde_json::Value::as_str) == Some("text")
                    })
                    .and_then(|content| content.get("text"))
                    .and_then(serde_json::Value::as_str)
                {
                    reversed.extend(text.chars().rev().take(MESSAGE_CHARS - reversed.len()));
                    if reversed.len() == MESSAGE_CHARS {
                        break;
                    }
                }
            }
            Some("tool_call" | "tool_call_update") => {
                if !reversed.is_empty() {
                    break;
                }
                if let Some(title) = update.get("title").and_then(serde_json::Value::as_str) {
                    let line = compact_line(title);
                    if !line.is_empty() {
                        return line;
                    }
                }
            }
            _ => {}
        }
    }
    let text: String = reversed.into_iter().rev().collect();
    text.lines()
        .rev()
        .map(compact_line)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn update(kind: &str, fields: serde_json::Value) -> Envelope {
        let mut update = fields.as_object().unwrap().clone();
        update.insert("sessionUpdate".into(), json!(kind));
        Envelope {
            session_id: "fixture".into(),
            seq: 1,
            cmid: None,
            event: Event::Update {
                update: serde_json::Value::Object(update),
            },
        }
    }

    #[test]
    fn activity_preview_uses_recent_visible_text_and_tool_title_only() {
        let mut events = vec![
            update(
                "user_message_chunk",
                json!({"content":{"type":"text","text":"prompt"}}),
            ),
            update(
                "agent_message_chunk",
                json!({"content":{"type":"text","text":"Earlier line\nVerifying "}}),
            ),
            update(
                "agent_message_chunk",
                json!({"content":{"type":"text","text":"the layout\n"}}),
            ),
            update(
                "agent_thought_chunk",
                json!({"content":{"type":"text","text":"not a preview"}}),
            ),
        ];
        assert_eq!(activity_preview(&events), "Verifying the layout");
        events.push(update(
            "tool_call",
            json!({"title":"Run tests","rawInput":{"command":"not a preview"}}),
        ));
        events.push(update("tool_call_update", json!({"status":"in_progress"})));
        assert_eq!(activity_preview(&events), "Run tests");
        events.push(update(
            "user_message_chunk",
            json!({"content":{"type":"text","text":"next"}}),
        ));
        assert_eq!(activity_preview(&events), "");
    }

    #[test]
    fn activity_preview_is_bounded_and_never_looks_back_beyond_the_window() {
        let mut events = vec![update(
            "agent_message_chunk",
            json!({"content":{"type":"text","text":"測".repeat(10_000)}}),
        )];
        assert_eq!(activity_preview(&events).chars().count(), PREVIEW_CHARS);
        events.extend((0..EVENTS).map(|_| update("usage_update", json!({}))));
        assert_eq!(activity_preview(&events), "");
    }
}
