//! Recovery hints for local refusals and code-only replies from older gateways.
//! Keep the wire code and admission unchanged, and never echo action arguments.
use serde_json::{Value, json};

pub(super) const UNKNOWN_TOOL: &str = "unknown tool; use matrix_status, matrix_read, matrix_execute or matrix_receipt (cowboy_status, cowboy_read, cowboy_execute and cowboy_receipt are aliases; see tools/list)";

fn hint(code: &str, admission: Option<&str>) -> &'static str {
    match code {
        "unsupported_capability" | "capability_disabled" => {
            "the tool is not available in this session; use matrix_status and matrix_read({help:\"index\"}) to discover permitted operations or use the native tool"
        }
        "context_unavailable" | "invalid_context" => {
            "the live Matrix session context is unavailable; use the tool from a connected Matrix session and retry after it is ready"
        }
        "outcome_unknown" => {
            "query matrix_receipt with the original domain and operation; never retry an uncertain effect under a new ID"
        }
        "gateway_unavailable" if admission == Some("not_submitted") => {
            "the gateway was unavailable before submission; check matrix_status, then retry the same request when connected"
        }
        "gateway_unavailable" => {
            "the gateway reply was lost or unavailable; check matrix_status and query matrix_receipt for any submitted effect using its original domain and operation"
        }
        "permission_denied" | "grant_revoked" => {
            "the current session grant does not authorize this request; use only the capabilities permitted to this session"
        }
        "timeout" => {
            "reduce the read scope or use timeout_ms up to 60000; resolve any uncertain write using its original matrix_receipt"
        }
        "runtime_unavailable" | "sandbox_failed" | "runtime_failed" => {
            "the read runtime could not run the program; retry a smaller read later and report persistent failures to the operator"
        }
        "call_limit" => {
            "a read program permits at most 16 SDK calls; split it into separate matrix_read programs"
        }
        "reply_too_large" => {
            "the 256 KiB single-reply limit was exceeded; use describe:true, a deeper path or smaller limit/chars"
        }
        "budget_exceeded" => {
            "the 1 MiB broker byte budget was exceeded; split into smaller read programs"
        }
        "result_too_large" => {
            "return a projection of needed fields (16 KiB inline limit), or paginate the read"
        }
        "revision_conflict" => {
            "re-read the current revision and rebase the selection or intended edit before retrying"
        }
        "operation_conflict" => {
            "the operation is already bound to different input; consult matrix_receipt and replay only identical input with that ID"
        }
        "invalid_argument" | "invalid_contract" => {
            "check the tool schema with tools/list and the operation contract with matrix_read({help:\"index\"})"
        }
        "unknown_operation" => "discover operation names with matrix_read({help:\"index\"})",
        "not_found" => {
            "discover current visible IDs with the corresponding read operation; use matrix_read({help:\"index\"})"
        }
        _ => {
            "check matrix_status and the operation contract with matrix_read({help:\"index\"}); reconcile any uncertain write with matrix_receipt before retrying"
        }
    }
}

pub(super) fn error(code: &str) -> Value {
    json!({"schema":1,"state":"error","error":{"code":code,"message":hint(code,None)}})
}

/// Old Controllers and the transport can return code-only errors. Fill a
/// missing message at the shim boundary without changing the existing reply
/// schema, admission or a newer Controller's more precise diagnosis.
pub(super) fn complete(reply: &mut Value) {
    if let Some(code) = reply.pointer("/error/code").and_then(Value::as_str)
        && reply["error"]["message"].as_str().is_none_or(str::is_empty)
    {
        let message = hint(code, reply["error"]["admission"].as_str());
        reply["error"]["message"] = json!(message);
    }
}

pub(super) fn invalid_contract(tool: &str) -> String {
    let hint = match tool {
        "cowboy_execute" => {
            "pass action (a declared name), arguments (an object) and a stable operation ID of 1–128 letters, digits, dots, underscores or hyphens; see matrix_read({help:\"actions\"})"
        }
        "cowboy_receipt" => {
            "pass exactly domain and the original operation; see matrix_read({help:\"actions\"})"
        }
        "cowboy_read" => {
            "pass code (non-empty JS/TS body or module) or help, and timeout_ms in 1..=60000; see matrix_read({help:\"index\"})"
        }
        "cowboy_status" => "this tool takes no arguments",
        _ => UNKNOWN_TOOL,
    };
    format!("invalid arguments: {hint}")
}

pub(super) fn argument_message(tool: &str, error: &serde_json::Error) -> String {
    // Serde's type errors can quote the invalid value. Keep only conservative
    // missing/unknown field names; never return its raw error text.
    let message = error.to_string();
    let hint = invalid_contract(tool);
    for (prefix, rule) in [
        ("missing field `", "is required"),
        ("unknown field `", "is not accepted"),
    ] {
        if let Some((field, _)) = message
            .strip_prefix(prefix)
            .and_then(|tail| tail.split_once('`'))
            && !field.is_empty()
            && field.len() <= 40
            && field
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
        {
            return format!("{field} {rule}; {hint}");
        }
    }
    hint
}
