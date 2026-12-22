//! The bounded description of one request.

use serde_json::{Value, json};

fn first_line(text: &str, max_chars: usize) -> String {
    text.split(['\r', '\n', '\u{85}', '\u{2028}', '\u{2029}'])
        .next()
        .unwrap_or_default()
        .trim()
        .chars()
        .take(max_chars)
        .collect()
}

/// What a person needs to see to answer: title, one-line summary, choices and
/// a question's form.
#[must_use]
pub fn describe(tool_call: &Value, options: &Value, question: bool) -> Value {
    let default_title = if question {
        "Question"
    } else {
        "Permission requested"
    };
    let title = first_line(tool_call["title"].as_str().unwrap_or(default_title), 120);
    let mut summary = title.clone();
    if let Some((field, value)) = tool_call["rawInput"]
        .as_object()
        .and_then(|input| input.iter().next())
    {
        // The first argument's name is useful even for arbitrary tools. Only
        // show values for known display arguments: never copy file contents,
        // edit bodies, arbitrary objects, patches, or tool output into a row.
        let line = if matches!(
            field.as_str(),
            "command"
                | "cmd"
                | "description"
                | "path"
                | "file_path"
                | "filePath"
                | "cwd"
                | "directory"
                | "query"
                | "pattern"
                | "question"
                | "action"
                | "operation"
        ) && let Some(value) = value.as_str()
        {
            format!("{}: {}", first_line(field, 120), first_line(value, 120))
        } else {
            first_line(field, 120)
        };
        if !line.is_empty() {
            summary.push('\n');
            summary.extend(line.chars().take(239 - title.chars().count()));
        }
    }
    let options: Vec<_> = options
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|option| {
            Some(json!({
                "id": option["optionId"].as_str()?,
                "label": option["name"].as_str()?,
                "kind": option["kind"].as_str()?,
            }))
        })
        .collect();
    let mut metadata = json!({"title": title, "summary": summary, "options": options});
    if question && let Some(elicitation) = tool_call.pointer("/_cowboy/elicitation") {
        metadata["elicitation"] = elicitation.clone();
    }
    metadata
}
