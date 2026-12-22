//! Random transcript events, weighted towards the ones that join or rewrite
//! rows. A few identities are shared on purpose so that they collide.

use rand::{Rng, rngs::StdRng, seq::SliceRandom};
use serde_json::{Value, json};

use crate::agent_model::{Event, Status};
use crate::transcript_anchors::{CALL_ANCHOR_UPDATE, SUBAGENT_UPDATE, WIDGET_ID_POINTER};

fn pick<'a>(rng: &mut StdRng, items: &[&'a str]) -> &'a str {
    items.choose(rng).copied().unwrap_or_default()
}

fn text_chunk(rng: &mut StdRng) -> Value {
    let kind = pick(
        rng,
        &[
            "agent_message_chunk",
            "agent_message_chunk",
            "agent_thought_chunk",
            "compaction_summary_chunk",
        ],
    );
    let mut update = json!({
        "sessionUpdate": kind,
        "content": {"type": "text", "text": format!("{}{} ", pick(rng, &["α", "b", "\"c\"", ""]), rng.gen_range(0..1000))},
    });
    let id = if kind == "compaction_summary_chunk" {
        "compactionId"
    } else {
        "messageId"
    };
    if rng.gen_bool(0.7) {
        update[id] = json!(pick(rng, &["m0", "m0", "m0", "m1"]));
    }
    update
}

fn tool(rng: &mut StdRng) -> Value {
    let mut update = json!({
        "sessionUpdate": pick(rng, &["tool_call", "tool_call_update", "tool_call_update"]),
        "toolCallId": pick(rng, &["t0", "t0", "t1", "t2", ""]),
    });
    if rng.gen_bool(0.6) {
        update["status"] = json!(pick(
            rng,
            &[
                "pending",
                "in_progress",
                "in_progress",
                "completed",
                "failed"
            ]
        ));
    }
    if rng.gen_bool(0.4) {
        update["title"] = json!(format!("title {}", rng.gen_range(0..100)));
    }
    if rng.gen_bool(0.3) {
        update["content"] = match rng.gen_range(0..3) {
            0 => json!([]),
            1 => Value::Null,
            _ => json!([{"type": "content", "text": rng.gen_range(0..100).to_string()}]),
        };
    }
    if rng.gen_bool(0.3) {
        update["rawOutput"] = match rng.gen_range(0..3) {
            0 => json!({"formatted_output": "out", "exit": 0}),
            1 => json!({"result": rng.gen_range(0..100)}),
            _ => json!("plain"),
        };
    }
    update
}

fn anchored(rng: &mut StdRng) -> Value {
    let body = rng.gen_range(0..1000);
    if rng.gen_bool(0.6) {
        json!({"sessionUpdate": SUBAGENT_UPDATE,
            "sessionId": pick(rng, &["c0", "c1", "c2"]), "state": "running", "revision": body})
    } else {
        json!({"sessionUpdate": CALL_ANCHOR_UPDATE,
            "callId": pick(rng, &["k0", "k1"]), "body": body})
    }
}

/// A notice, usually with the widget whose row it replaces. An invalid widget
/// id leaves an ordinary notice, which gets a row of its own.
fn notice(rng: &mut StdRng) -> Value {
    let mut update = json!({"sessionUpdate": "notice", "level": "info",
        "title": format!("notice {}", rng.gen_range(0..1000))});
    if rng.gen_bool(0.15) {
        return update;
    }
    let long = "w".repeat(300);
    let id = pick(
        rng,
        &["w0", "w0", "w0", "w1", "w1", "w2", "", "a\nb", &long],
    );
    let (parent, field) = WIDGET_ID_POINTER.rsplit_once('/').unwrap_or_default();
    let mut nested = json!({field: id, "version": rng.gen_range(1..50),
        "state": pick(rng, &["open", "answered", "closed"]),
        "document": {"text": rng.gen_range(0..1000).to_string()}});
    for name in parent.rsplit('/').filter(|name| !name.is_empty()) {
        nested = json!({name: nested});
    }
    if let (Some(update), Value::Object(nested)) = (update.as_object_mut(), nested) {
        update.extend(nested);
    }
    update
}

/// Events that keep no row, and rows that never join.
fn other(rng: &mut StdRng) -> Value {
    match rng.gen_range(0..6) {
        0 => json!({"sessionUpdate": "usage_update", "used": rng.gen_range(0..1000)}),
        1 => json!({"sessionUpdate": "session_info_update", "title": "t"}),
        2 => json!({"sessionUpdate": "tool_call_update", "toolCallId": "t0",
            "_meta": {"terminal_output_delta": {"terminal_id": "t0", "data": "line\n"}}}),
        3 => json!({"sessionUpdate": "plan", "entries": [rng.gen_range(0..100)]}),
        4 => json!({"sessionUpdate": "user_message_chunk",
            "content": {"type": "text", "text": "ask"}}),
        // An image chunk has no text and ends the text block.
        _ => json!({"sessionUpdate": "agent_message_chunk", "messageId": "m0",
            "content": {"type": "image", "uri": "artifact"}}),
    }
}

pub fn random_event(rng: &mut StdRng) -> Event {
    let update = match rng.gen_range(0..100) {
        0..=39 => text_chunk(rng),
        40..=59 => tool(rng),
        60..=66 => anchored(rng),
        67..=74 => notice(rng),
        75..=86 => other(rng),
        87..=90 => {
            return Event::TurnEnd {
                stop_reason: "end_turn".to_owned(),
                usage: None,
            };
        }
        91..=94 => {
            let status = *[
                Status::Starting,
                Status::Running,
                Status::Busy,
                Status::Exited,
                Status::Crashed,
            ]
            .choose(rng)
            .unwrap_or(&Status::Running);
            return Event::Lifecycle {
                status,
                detail: None,
            };
        }
        95..=97 => {
            return Event::PermissionRequest {
                request_id: rng.gen_range(0..3).to_string(),
                tool_call: json!({"toolCallId": "t0", "title": "run"}),
                options: json!([{"optionId": "allow"}]),
            };
        }
        _ => {
            return Event::PermissionResolved {
                request_id: rng.gen_range(0..3).to_string(),
                option_id: Some("allow".to_owned()),
            };
        }
    };
    Event::Update { update }
}
