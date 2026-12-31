//! Model-facing diagnostics of the read programs, copied from the old
//! agent_api/errors.rs at 530e337180. The machine-readable code (and the caller's
//! authority) is independent of the advice we give for recovering from it.
use serde_json::{Value, json};

pub(super) fn bounded(text: &str, chars: usize) -> String {
    match text.char_indices().nth(chars) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

fn help_topic(op: &str, fallback: &'static str) -> &'static str {
    let namespace = op.split('.').next().unwrap_or(op);
    super::super::help::HELP_TOPICS
        .iter()
        .copied()
        .find(|topic| *topic == namespace)
        .unwrap_or(fallback)
}

// Advice common to reads and actions. In particular, a refusal is never
// advice to work around the caller's grant, and an uncertain write is never
// advice to retry with a different operation.
fn shared_hint(code: &str) -> Option<&'static str> {
    Some(match code {
        "revision_conflict" => {
            "re-read the current revision and rebase the intended change or selection before retrying"
        }
        "agent_initiated_use_denied" => {
            "this Account is owner-started only; choose an Agent on an allowed Account, or ask the owner to allow agent-initiated use in Settings > Accounts"
        }
        "permission_denied" => {
            "the current session or caller is not authorized; use only operations available to this session"
        }
        "not_owner" => {
            "the target must belong to the current owner, or be this session for self-only operations"
        }
        "machine_scope_denied" => {
            "the target must be within the caller's permitted Machine/workspace scope; inspect session.info and allowed placements"
        }
        "superagent_scope_denied" => {
            "use the permitted SuperAgent operations; see help for superagent"
        }
        "automation_scope_denied" => {
            "operate only within the assigned automation/run and its allowed operations; see help for automations"
        }
        "session_has_moved" => {
            "this session has moved to the new session store, which cannot start calls or watches yet, or it is moving now; nothing was started; do the work in this session itself, or tell the owner"
        }
        "preferences_unavailable" => {
            "the owner's preference snapshot is unavailable; do not assume defaults; retry the read later or report the missing context"
        }
        "skill_not_found" => {
            "discover available IDs and URIs with matrix.skills.list() (help: skills)"
        }
        "capability_fenced_safety" => {
            "this capability is currently fenced; do not retry the effect; use matrix_receipt for any previously submitted operation"
        }
        "capability_disabled" | "unsupported_capability" => {
            "use the native tool if available, or discover the capabilities permitted in this session with matrix_status and matrix_read({help:\"index\"})"
        }
        "unavailable" | "capacity" => {
            "the dependency or capacity is temporarily unavailable; check matrix_status and try later; use the original operation/receipt for a submitted write"
        }
        "outcome_unknown" => {
            "query matrix_receipt with the original domain and operation; unknown does not prove failure; never retry under a new ID"
        }
        "session_not_found" => "use matrix.sessions.list() to discover current visible session IDs",
        "reply_too_large" => {
            "the 256 KiB reply limit was exceeded; request describe:true, a deeper path or a smaller limit/chars"
        }
        "budget_exceeded" => {
            "the program's 1 MiB aggregate broker budget was exceeded; split the read into smaller programs"
        }
        "timeout" => "reduce the scope or use a larger timeout_ms (maximum 60000)",
        "runtime_unavailable" | "runtime_failed" | "sandbox_failed" => {
            "the contained read runtime is unavailable or failed; retry a smaller read later and report persistent failures to the operator"
        }
        "runtime_protocol" | "protocol" => {
            "use the Matrix SDK methods from matrix_read({help:\"read\"}); report a persistent runtime protocol failure"
        }
        "result_too_large" => {
            "return a projection of the needed fields (at most 16 KiB), or paginate the read"
        }
        "call_limit" => {
            "a read program can make at most 16 SDK calls; split the work into separate matrix_read programs"
        }
        "code_context_changed" => {
            "the session execution context changed; re-read session.info and the code view before retrying"
        }
        "not_ready" => {
            "the call is still running or queued; use calls.inspect or calls.wait, then calls.result when terminal"
        }
        "notice_dispatching" => {
            "the completion notice is being delivered; read calls.inspect or retry calls.result for the same call"
        }
        _ => return None,
    })
}

/// A top-level read error (runtime startup, overflow etc.).
pub(super) fn error(code: &str) -> Value {
    json!({"schema":1,"state":"error","error":read_problem(code)})
}

pub(super) fn read_problem(code: &str) -> Value {
    let message = match code {
        "not_found" => "the selection or overflow link is unavailable; repeat the read with a narrower projection or discover the current visible IDs",
        "program_error" => "the read program failed; inspect its SDK calls and return a JSON-serializable value",
        "compile_error" => "check JavaScript/TypeScript syntax and export an async default function for module format",
        "result_not_json" => "return a JSON-serializable projection; avoid cycles and non-JSON values",
        _ => shared_hint(code).unwrap_or("inspect matrix_status and matrix_read({help:\"index\"}) for available operations before retrying"),
    };
    json!({"code":code,"message":message})
}

fn control_read_describe_hint(echo: &str) -> String {
    let op_name = serde_json::from_str::<Value>(echo)
        .ok()
        .and_then(|value| value.get("name").and_then(Value::as_str).map(str::to_owned))
        .filter(|name| {
            !name.is_empty()
                && name.len() <= 64
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        });
    match op_name {
        Some(name) => format!("inspect the contract with matrix.control.describe(\"{name}\"); "),
        None => "inspect the contract with matrix.control.describe(name); ".to_owned(),
    }
}

/// A failed SDK operation names the operation and, for argument and cursor
/// errors, what the broker received. Only reads get the argument echo.
pub(super) fn call_error(op: &str, echo: &str, error: String) -> Value {
    let (code, detail) = error.split_once(": ").unwrap_or((&error, ""));
    // JSON-pointer diagnostics include a bounded list of keys plus recovery
    // guidance. Keep all of that detail, not just the first few keys.
    let detail = if detail.is_empty() {
        String::new()
    } else {
        format!(": {}", bounded(detail, 1200))
    };
    let topic = help_topic(op, "index");
    let help = format!("see matrix_read({{help:\"{topic}\"}})");
    let hint = match code {
        "invalid_argument" | "not_found" | "invalid_cursor" => {
            let guidance = match (code, op, detail.is_empty()) {
                ("invalid_cursor", _, true) => {
                    "use the last returned cursor or a valid offset; restart without after/before/offset if the selection changed; ".to_owned()
                }
                (
                    "not_found",
                    "calls.inspect" | "calls.wait" | "calls.result" | "calls.observe",
                    true,
                ) => "managed calls are scoped to the session that started them; this call_id was not found in the current session (use matrix.calls.list() for calls started here; delegated/child sessions cannot read calls started by their parent); ".to_owned(),
                ("not_found", _, true) => {
                    "discover the current visible IDs or JSON shape before retrying; ".to_owned()
                }
                ("invalid_argument", "control.read", _) => control_read_describe_hint(echo),
                _ => String::new(),
            };
            format!("; received {}; {guidance}{help}", bounded(echo, 300))
        }
        "invalid_help" => "; see matrix_read({help:\"index\"})".to_owned(),
        "unknown_operation" => "; discover SDK methods with matrix_read({help:\"index\"}) or control names with matrix.control.list(domain)".to_owned(),
        "read_only" => "; read-only operations use matrix.control.read; effects must use matrix_execute, if authorized".to_owned(),
        "swarm_worker_read_forbidden" => "; swarm workers may read swarm.status, swarm.models, swarm.read, session.info and swarm/index help only".to_owned(),
        "selection_too_large" => "; pass {describe:true} first, then a deeper path or smaller limit/chars".to_owned(),
        "page_required" => "; pass an explicit limit and continue from the returned cursor".to_owned(),
        "text_window_required" => {
            // List reads take chars only; a single text read also pages with
            // offset. A hint starting with offset made list callers retry.
            "; pass {chars:1000} (max 4000; calls.result up to 12000, auto-fitted to 16 KiB); a single text read also takes {offset} and continues from range.next".to_owned()
        }
        _ => match shared_hint(code) {
            Some(hint) => format!("; {hint}"),
            None if !detail.is_empty() => String::new(),
            None => format!("; check the current state and {help} before retrying"),
        },
    };
    json!({"code":code,"message":format!("{op}: {code}{detail}{hint}")})
}
