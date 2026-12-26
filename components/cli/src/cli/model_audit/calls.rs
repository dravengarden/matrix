//! Completed calls, as the audit counts them.

use anyhow::Context as _;
use clap::Args;
use serde_json::{Value, json};

use super::{StoresArgs, open};

/// Rows read at once: a document has the whole result of its call.
const STEP_ROWS: i64 = 100;

#[derive(Args)]
pub struct CompletedCallsArgs {
    #[command(flatten)]
    pub stores: StoresArgs,
    /// Only calls that were created at this time or later (Unix milliseconds).
    #[arg(long)]
    pub since_ms: i64,
    /// The `next` of the page before.
    #[arg(long)]
    pub after: Option<String>,
    /// Calls on one page.
    #[arg(long, default_value_t = 500, value_parser = clap::value_parser!(u16).range(1..=2000))]
    pub limit: u16,
}

pub async fn completed_calls(args: &CompletedCallsArgs) -> anyhow::Result<Value> {
    let mut after: i64 = match &args.after {
        None => 0,
        Some(after) => after.parse().context("--after is the next of a page")?,
    };
    let store = open(&args.stores).await?;
    let mut calls = Vec::new();
    let mut last = false;
    while !last && calls.len() < usize::from(args.limit) {
        let rows = store
            .audit_completed_calls(&args.stores.home, after, STEP_ROWS)
            .await?;
        last = rows.is_empty();
        for row in rows {
            if calls.len() == usize::from(args.limit) {
                break;
            }
            after = row.admission_order;
            let call = facts(&row.document, &row.request_document)
                .with_context(|| format!("the completed call {after} cannot be read"))?;
            if call["created_at_ms"].as_i64() >= Some(args.since_ms) {
                calls.push(call);
            }
        }
    }
    Ok(json!({
        "since_ms": args.since_ms,
        "calls": calls,
        "next": (!last).then(|| after.to_string()),
    }))
}

/// Only these fields leave the stores.
fn facts(document: &str, request: &str) -> anyhow::Result<Value> {
    let call: Value = serde_json::from_str(document)?;
    let request: Value = serde_json::from_str(request)?;
    let set = |value: &Value| (!value.is_null()).then(|| value.clone());
    let configured = |name: &str| set(&call["configuration"][name]);
    let effort = ["reasoning_effort", "effort", "thought_level"]
        .into_iter()
        .find_map(configured);
    let result = &call["result"];
    let time = |name: &str| call[name].as_i64();
    let ran_ms = time("finished_at_ms")
        .zip(time("started_at_ms"))
        .map(|(end, start)| end - start);
    let verdict = set(&result["structured"]["verdict"]).map(|verdict| match verdict.as_str() {
        Some("approve" | "needs-attention" | "incomplete") => verdict,
        // Free text of a model stays here.
        _ => json!("other"),
    });
    Ok(json!({
        "created_at_ms": call["created_at_ms"],
        "provider": call["provider"],
        "purpose": call["purpose"],
        "model": call["configuration"]["model"],
        "effort": effort.unwrap_or_else(|| json!("default")),
        "risk": set(&request["labels"]["review_risk"]).unwrap_or_else(|| json!("undeclared")),
        "selection": call["selection"],
        "tokens": result["usage"]["total_tokens"],
        "uncached": result["usage"]["uncached_input_tokens"],
        "ran_ms": ran_ms,
        "verdict": verdict,
        "findings": result["structured"]["findings"].as_array().map(Vec::len),
        "reused": !result["reused_from"].is_null(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_shows_its_cost_and_none_of_its_text() {
        let call = json!({
            "call_id": "secret-call", "child_session_id": "secret-child",
            "placement": {"cwd": "/secret/path"},
            "provider": "codex", "purpose": "review", "selection": "auto",
            "configuration": {"model": "m", "effort": "high", "thought_level": "low"},
            "created_at_ms": 1_000, "started_at_ms": 2_000, "finished_at_ms": 62_000,
            "result": {
                "text": "secret answer",
                "usage": {"total_tokens": 9, "uncached_input_tokens": 4},
                "structured": {"verdict": "approve", "findings": [{"title": "secret"}, {}]},
            },
        });
        let request = json!({"instruction": "secret words", "labels": {"review_risk": "high"}});
        let shown = facts(&call.to_string(), &request.to_string()).unwrap();
        assert_eq!(
            shown,
            json!({
                "created_at_ms": 1_000, "provider": "codex", "purpose": "review",
                "model": "m", "effort": "high", "risk": "high",
                "selection": "auto", "tokens": 9, "uncached": 4,
                "ran_ms": 60_000, "verdict": "approve", "findings": 2, "reused": false,
            })
        );
        assert!(!shown.to_string().contains("secret"));
    }

    #[test]
    fn what_is_missing_stays_unknown() {
        let call = json!({"created_at_ms": 1, "result": {
            "reused_from": "another", "structured": {"verdict": "words of a model"}}});
        let shown = facts(&call.to_string(), "{}").unwrap();
        for name in [
            "provider",
            "purpose",
            "model",
            "selection",
            "tokens",
            "uncached",
        ] {
            assert!(shown[name].is_null(), "{name}");
        }
        assert!(shown["ran_ms"].is_null() && shown["findings"].is_null());
        assert_eq!(shown["effort"], "default");
        assert_eq!(shown["risk"], "undeclared");
        assert_eq!(shown["verdict"], "other");
        assert_eq!(shown["reused"], true);
        assert!(facts("{", "{}").is_err());
    }
}
