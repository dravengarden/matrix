//! The refusals of the old control.apply and control.read, with their texts.
use super::super::answer::NO;
use serde_json::{Value, json};

/// A code, and what is wrong in this request if that can be said.
#[derive(Debug)]
pub(super) struct Error {
    pub(super) code: String,
    pub(super) detail: Option<String>,
}

impl From<&str> for Error {
    fn from(code: &str) -> Self {
        Self {
            code: code.into(),
            detail: None,
        }
    }
}

/// The old reads and validators say `code: detail`.
impl From<String> for Error {
    fn from(text: String) -> Self {
        match text.split_once(": ") {
            Some((code, detail)) => Self {
                code: code.into(),
                detail: Some(detail.into()),
            },
            None => text.as_str().into(),
        }
    }
}

pub(super) fn argument(detail: impl Into<String>) -> Error {
    Error {
        code: "invalid_argument".into(),
        detail: Some(detail.into()),
    }
}

fn field(name: &str) -> &str {
    let known = !name.is_empty()
        && name.len() <= 40
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b));
    if known { name } else { "unknown field" }
}

pub(super) fn only_keys(args: &Value, allowed: &[&str]) -> Result<(), Error> {
    let Value::Object(map) = args else {
        return Err(argument("options must be an object"));
    };
    match map.keys().find(|key| !allowed.contains(&key.as_str())) {
        None => Ok(()),
        Some(key) if allowed.is_empty() => Err(argument(format!(
            "{} is not accepted; this operation takes no options",
            field(key)
        ))),
        Some(key) => Err(argument(format!(
            "{} is not accepted; options are {}",
            field(key),
            allowed.join(", ")
        ))),
    }
}

pub(super) fn text<'a>(args: &'a Value, key: &str) -> Result<&'a str, Error> {
    args[key]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 128 && id.is_ascii())
        .ok_or_else(|| argument(format!("{key} must be an id string")))
}

/// What to do after a refused or uncertain write.
pub(super) fn hint(code: &str) -> String {
    let advice = match code {
        "invalid_operation" => {
            "supply a stable operation ID (1–128 letters, digits, dots, underscores or hyphens) for writes"
        }
        "operation_conflict" => {
            "the operation is already bound to different input; inspect matrix_receipt or replay only the original identical input"
        }
        "read_only" => {
            "use matrix.control.read for read-only control operations; discover their contracts with matrix.control.describe"
        }
        "unknown_operation" => {
            "discover action names with matrix_read({help:\"actions\"}) and control names with matrix.control.list(domain)"
        }
        "invalid_argument" => "check the write input contract with matrix.control.describe(name)",
        "owner_only_preference" => {
            "only the person with authority over this change may make it directly. An agent cannot retry it on their behalf"
        }
        "would_interrupt_caller" => {
            "do not interrupt, reset or remove the currently executing session; arrange the change after its turn"
        }
        "not_found" => {
            "discover current visible IDs or operations; an inaccessible target is also reported as not found"
        }
        "permission_denied" => {
            "the current session or caller is not authorized; use only operations available to this session"
        }
        "machine_scope_denied" => {
            "the target must be within the caller's permitted Machine/workspace scope; inspect session.info and allowed placements"
        }
        "capability_disabled" => {
            "use the native tool if available, or discover the capabilities permitted in this session with matrix_status and matrix_read({help:\"index\"})"
        }
        "agent_initiated_use_denied" => {
            "this Account is owner-started only; choose an Agent on an allowed Account, or ask the owner to allow agent-initiated use in Settings > Accounts"
        }
        "fable_explicit_user_request_required" => {
            "only a person starts Fable; name another model, or ask the owner in chat"
        }
        "agent_target_not_allowed" => {
            "choose a provider that the owner allows for agents, or ask the owner to tick this one in Settings > Agents; do not try another way to it"
        }
        "invalid_preset" => {
            "give preset as provider/preset; see matrix.control.describe('sessions.delegate') and matrix_read({help:\"models\"}) for available presets"
        }
        "invalid_task_id" => {
            "task_id must be 1 to 64 letters, digits, dots, underscores or hyphens"
        }
        "invalid_base" => {
            "base must be {commit: full 40- or 64-hex SHA} or {branch: valid branch name}, not a bare ref"
        }
        "model_retired" => {
            "GPT 6.2 is retired for new Codex work: name an astra-6-3-* preset (astra-6-3-medium by default, astra-6-3-high only for the critical class); existing 6.2 children can still be continued"
        }
        "astra_max_approval_required" => {
            "Astra efforts above high (xhigh, max, ultra, persistent) need the owner's explicit request or approval in this turn; use astra-6-3-medium (or astra-6-3-high for the critical class), or ask the owner in chat first"
        }
        "unknown_workspace" | "provider_not_installed" => {
            "inspect current allowed project placements and Provider presets before retrying"
        }
        "unavailable" | "capacity" => {
            "the dependency or capacity is temporarily unavailable; check matrix_status and try later; use the original operation/receipt for a submitted write"
        }
        "outcome_unknown" => {
            "query matrix_receipt with the original domain and operation; unknown does not prove failure; never retry under a new ID"
        }
        _ => {
            "inspect the current state and the operation contract before retrying; reconcile any uncertain effect with matrix_receipt"
        }
    };
    format!("{advice}; see matrix_read({{help:\"control\"}})")
}

/// Nothing was submitted.
pub(super) fn write(error: Error) -> Value {
    let hint = hint(&error.code);
    let message = match error.detail {
        Some(detail) => format!("{detail}; {hint}"),
        None => hint,
    };
    json!({"schema":1,"state":"error","error":{
        "code":error.code,"admission":"not_submitted","message":message}})
}

/// Nobody knows whether it was submitted.
pub(super) fn uncertain() -> Value {
    json!({"schema":1,"state":"error","error":{
        "code":"outcome_unknown","admission":"unknown","message":hint("outcome_unknown")}})
}

pub(super) fn read(op: &str, args: &Value, error: Error) -> Value {
    let received: String = args.to_string().chars().take(300).collect();
    let help = "see matrix_read({help:\"control\"})";
    let detail = error
        .detail
        .map(|detail| format!(": {}", detail.chars().take(1200).collect::<String>()))
        .unwrap_or_default();
    let hint = match error.code.as_str() {
        "invalid_argument" if op == "control.read" => {
            let name = args["name"].as_str().filter(|name| super::find(name).is_some());
            let of = name.map_or("name".into(), |name| format!("\"{name}\""));
            format!("; received {received}; inspect the contract with matrix.control.describe({of}); {help}")
        }
        "invalid_argument" | "not_found" => format!("; received {received}; {help}"),
        "unknown_operation" => "; discover SDK methods with matrix_read({help:\"index\"}) or control names with matrix.control.list(domain)".into(),
        "read_only" => "; read-only operations use matrix.control.read; effects must use matrix_execute, if authorized".into(),
        "selection_too_large" => "; pass {describe:true} first, then a deeper path or smaller limit/chars".into(),
        _ => format!("; {NO}"),
    };
    json!({"schema":1,"state":"error","error":{
        "code":error.code,"message":format!("{op}: {}{detail}{hint}", error.code)}})
}

/// Rejected and unknown receipts say what to do next.
pub(super) fn complete(receipt: &mut Value) {
    if !matches!(receipt["status"].as_str(), Some("rejected" | "unknown"))
        || receipt["message"].as_str().is_some_and(|m| !m.is_empty())
    {
        return;
    }
    if let Some(code) = receipt["error"].as_str() {
        receipt["message"] = json!(hint(code));
    } else if receipt["status"] == "rejected" {
        receipt["message"] = json!(
            "the operation was rejected; inspect its receipt and matrix.control.describe(name) before retrying"
        );
    }
}
