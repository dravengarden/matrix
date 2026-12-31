//! The answer of one program, copied from the old agent_api.rs at 530e337180.
use super::errors::{self, bounded};
use serde_json::{Value, json};

/// The JSON a program returns to the model, and its console log.
pub(super) const MAX_RESULT_BYTES: usize = 16 * 1024;
const MAX_LOG_BYTES: usize = 4 * 1024;

/// The three largest top-level fields (or array items) of an oversized
/// result, so the caller can project it in one retry instead of guessing.
pub(super) fn largest_fields(result: &Value) -> Value {
    let size = |value: &Value| serde_json::to_vec(value).map_or(0, |bytes| bytes.len());
    let mut fields: Vec<(String, usize)> = match result {
        Value::Object(map) => map
            .iter()
            .map(|(key, value)| (bounded(key, 40), size(value)))
            .collect(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(index, value)| (format!("[{index}]"), size(value)))
            .collect(),
        _ => Vec::new(),
    };
    fields.sort_by_key(|field| std::cmp::Reverse(field.1));
    fields.truncate(3);
    Value::Array(
        fields
            .into_iter()
            .map(|(field, bytes)| json!({"field":field,"bytes":bytes}))
            .collect(),
    )
}

pub(super) fn finish(
    done: bool,
    mut frame: Value,
    spill: impl FnOnce(&Value) -> Option<Value>,
) -> Value {
    let logs = frame
        .get("logs")
        .and_then(Value::as_str)
        .filter(|logs| !logs.is_empty())
        .map(|logs| logs[..logs.floor_char_boundary(MAX_LOG_BYTES.min(logs.len()))].to_owned());
    let mut value = if done {
        let result = frame.get_mut("value").map_or(Value::Null, Value::take);
        let size = serde_json::to_vec(&result).map_or(usize::MAX, |bytes| bytes.len());
        if size > MAX_RESULT_BYTES {
            spill(&result).unwrap_or_else(|| json!({"schema":1,"state":"error","error":{"code":"result_too_large","bytes":size,
                "limit":MAX_RESULT_BYTES,"largest":largest_fields(&result),
                "message":"return a projection: map to the needed fields or pass a smaller limit; calls.result accepts up to chars:12000 (auto-fitted to 16 KiB) and other text reads up to chars:4000, continuing from range.next"}}))
        } else {
            json!({"schema":1,"state":"ok","value":result})
        }
    } else {
        // Only a bounded code and message cross back; a thrown object is
        // program-controlled and must not bypass the result budget.
        let failure = frame.get("error");
        let code = failure
            .and_then(|error| error.get("code"))
            .and_then(Value::as_str)
            .filter(|code| {
                !code.is_empty()
                    && code.len() <= 64
                    && code
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
            })
            .unwrap_or("program_error");
        let mut error = errors::read_problem(code);
        if let Some(message) = failure
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
            .filter(|message| !message.is_empty())
        {
            error["message"] =
                if matches!(code, "program_error" | "compile_error" | "result_not_json") {
                    json!(format!(
                        "{}; {}",
                        bounded(message, 1700),
                        error["message"].as_str().unwrap_or_default()
                    ))
                } else {
                    json!(message.chars().take(2000).collect::<String>())
                };
        }
        json!({"schema":1,"state":"error","error":error})
    };
    if let Some(logs) = logs {
        value["logs"] = json!(logs);
    }
    value
}
