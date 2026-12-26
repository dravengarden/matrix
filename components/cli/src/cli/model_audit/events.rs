//! Transcript inputs for local reports. Session keys join to the audit's local
//! snapshot. No prompt text, tool input or generated content leaves the reader.
use super::{StoresArgs, open};
use crate::context_rollover::{CLEAR_UPDATE, MARKER};
use crate::store::transcripts::{Find, Kind, Row};
use serde_json::{Value, json};

const KINDS: &[Kind] = &[
    Kind::Event("turn_end"),
    Kind::Update(CLEAR_UPDATE),
    Kind::Update(MARKER),
    Kind::Update("compaction_update"),
    Kind::Update("user_message_chunk"),
];

fn project(event: &Value) -> Value {
    if event["kind"] == "turn_end" {
        let usage = &event["usage"];
        return json!({
            "kind":"turn_end", "stop_reason":event["stop_reason"].as_str(),
            "usage":{
                "input_tokens":usage["input_tokens"].as_i64(),
                "cached_input_tokens":usage["cached_input_tokens"].as_i64(),
                "cache_write_tokens":usage["cache_write_tokens"].as_i64(),
                "uncached_input_tokens":usage["uncached_input_tokens"].as_i64(),
            }
        });
    }
    let update = &event["update"];
    let reminder = "<system-reminder>";
    let text = update["content"]["text"].as_str().unwrap_or_default();
    let reminder = text
        .get(..reminder.len())
        .filter(|head| head.eq_ignore_ascii_case(reminder));
    json!({"kind":"update","update":{
        "sessionUpdate":update["sessionUpdate"].as_str(),
        "status":update["status"].as_str(),
        "autoResumed":update["autoResumed"].as_bool(),
        "promptOrigin":{"actor":update["promptOrigin"]["actor"].as_str()},
        "content":{"text":reminder},
        "_meta":{
            (Row::LEGACY_DELIVERY_FIELD):update["_meta"][Row::LEGACY_DELIVERY_FIELD].as_str(),
            "matrixDelivery":update["_meta"]["matrixDelivery"].as_str(),
        }
    }})
}

/// Include even an empty transcript so the report hides all its old rows.
pub async fn moved_events(args: &StoresArgs) -> anyhow::Result<Value> {
    let store = open(args).await?;
    let mut sessions = Vec::new();
    for id in store.sessions_beside_main().await? {
        let mut transcript = store.transcript(&id).await?;
        let mut find = Find {
            kinds: KINDS,
            bytes: 2 * 1024 * 1024,
            ..Find::default()
        };
        let mut rows = Vec::new();
        loop {
            let page = transcript.find(&find).await?;
            let Some(last) = page.last() else { break };
            find.range.start = last.seq + 1;
            for row in page {
                rows.push(json!([row.seq, row.at_ms, project(&row.payload)]));
            }
        }
        sessions.push(json!({"id":id, "rows":rows}));
    }
    Ok(json!({"schema":1, "sessions":sessions}))
}
