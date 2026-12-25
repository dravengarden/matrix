//! Model-facing diagnostics. The machine-readable code (and the caller's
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
    crate::agent_api::HELP_TOPICS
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
            "this session has moved to the new session store, which cannot start calls, subagents, workflows or watches yet, or it is moving now; nothing was started; do the work in this session itself, or tell the owner"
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

/// Explicit effects may only include safe diagnostics, never a serialization
/// of the rejected arguments or arbitrary parser/domain error details.
#[derive(Debug)]
pub(super) struct ActionError {
    pub(super) code: &'static str,
    detail: Option<String>,
}

impl From<&'static str> for ActionError {
    fn from(code: &'static str) -> Self {
        Self { code, detail: None }
    }
}

impl ActionError {
    /// A typed refusal whose `detail` is already safe to show (never a credential).
    pub(super) fn with_detail(code: &'static str, detail: String) -> Self {
        Self {
            code,
            detail: Some(detail),
        }
    }

    pub(super) fn argument(detail: impl Into<String>) -> Self {
        Self {
            code: "invalid_argument",
            detail: Some(detail.into()),
        }
    }

    /// Only for our own field-name/bound validators (only_keys, arg_str,
    /// paths etc.). Do not pass a domain error or a Serde error string here.
    pub(super) fn validation(error: String) -> Self {
        match error.strip_prefix("invalid_argument: ") {
            Some(detail) => Self::argument(detail),
            None => "invalid_argument".into(),
        }
    }
}

impl From<serde_json::Error> for ActionError {
    fn from(error: serde_json::Error) -> Self {
        // Serde can quote the actual rejected value (including arbitrary
        // instructions or credentials). Only extract conservative field names
        // from its missing/unknown field diagnostics. Other type/enum faults
        // use a fixed hint to consult the typed operation contract.
        let message = error.to_string();
        for (prefix, rule) in [
            ("missing field `", "is required"),
            ("unknown field `", "is not accepted"),
        ] {
            if let Some((field, _)) = message.strip_prefix(prefix).and_then(|s| s.split_once('`'))
                && valid_field_name(field)
            {
                return Self::argument(format!("{field} {rule}"));
            }
        }
        Self::argument("check required fields, argument types and accepted enum options")
    }
}

impl From<ActionError> for String {
    fn from(error: ActionError) -> String {
        match error.detail {
            Some(detail) => format!("{}: {detail}", error.code),
            None => error.code.to_owned(),
        }
    }
}

fn valid_field_name(field: &str) -> bool {
    !field.is_empty()
        && field.len() <= 40
        && field
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

/// Use only a field name, never arbitrary text from an argument key.
pub(super) fn rejected_field(field: &str) -> &str {
    if valid_field_name(field) {
        field
    } else {
        "unknown field"
    }
}

pub(super) fn action_hint(action: &str, code: &str) -> String {
    let topic = if action == "sessions.delegate" {
        "control"
    } else {
        help_topic(action, "actions")
    };
    let advice = match code {
        "invalid_operation" => "supply a stable operation ID (1–128 letters, digits, dots, underscores or hyphens) for writes",
        "reserved_operation_prefix" => "operation IDs beginning with sa- are reserved; choose an unreserved ID for a new effect",
        "operation_must_be_call_id" => "calls.cancel requires operation to equal arguments.call_id",
        "operation_conflict" => "the operation is already bound to different input; inspect matrix_receipt or replay only the original identical input",
        "invalid_preset" => "give preset as provider/preset; see matrix.control.describe('sessions.delegate') and matrix_read({help:\"models\"}) for available presets",
        "invalid_task_id" => "task_id must be 1 to 64 letters, digits, dots, underscores or hyphens",
        "invalid_base" => "base must be {commit: full 40- or 64-hex SHA} or {branch: valid branch name}, not a bare ref",
        "read_only" => "use matrix.control.read for read-only control operations; discover their contracts with matrix.control.describe",
        "unknown_operation" => "discover action names with matrix_read({help:\"actions\"}) and control names with matrix.control.list(domain)",
        "invalid_argument" if topic == "control" => "check the write input contract with matrix.control.describe(name)",
        "invalid_argument" if action == "receipts.get" => "matrix_receipt takes exactly domain and the original operation",
        "invalid_argument" => "check the declared argument names, types and bounds",
        "owner_only_preference" => "only the person with authority over this change may make it directly. An agent cannot retry it on their behalf",
        "swarm_worker_mutation_forbidden" | "swarm_worker_policy_missing" => "use only operations permitted by the swarm worker's own policy; let the coordinator perform other effects",
        "subagent_mutation_forbidden" | "workflow_agent_mutation_forbidden" => "use only the assigned child operations; report other requested effects to the parent",
        "would_interrupt_caller" => "do not interrupt, reset or remove the currently executing session; arrange the change after its turn",
        "interrupt_requires_target_from_queue_options" => "read queue.options for the target session and supply its current target to the interrupt delivery",
        "tools_widening_denied" => "an agent may narrow, not widen, its allowed Tools; the owner must decide any broader policy",
        "not_found" => "discover current visible IDs or operations; an inaccessible target is also reported as not found",
        "unknown_widget" | "closed" | "exists" | "widget_limit" => "read the current widgets and their revisions; update an open widget or choose a new ID for a new widget",
        "invalid_experiment_spec" | "invalid_configuration" => "inspect the current schema and edit only supported fields",
        "self_promotion_denied" => "the experiment transition needs an independent authorized actor; do not retry it from this session",
        "experiment_not_draft" | "experiment_not_running" => "read the experiment's current state before choosing a permitted transition",
        "unknown_workspace" | "placement_not_allowed" | "machine_disconnected" | "runtime_draining" | "provider_not_installed" | "executor_incompatible" | "preset_unavailable" => "inspect current allowed project placements and Provider presets before retrying",
        "invalid_state" => "read the current domain state; perform the operation only in its supported state",
        "automation_run_required" | "malformed_outcome_payload" => "use automations.report_outcome only in its assigned run and follow the documented outcome schema",
        "workspace_not_enrolled" | "invalid_automation_bundle" => "check the automation bundle and its enrolled workspace using the documented automations contract",
        "gateway_unavailable" => "check matrix_status and use matrix_receipt for a submitted write before retrying it",
        "invalid_mutation" => "check the document change contract and the current revision before retrying",
        "storage_error" | "store_unavailable" | "storage_unavailable" => "the durable store is unavailable or failed; inspect matrix_receipt for the original operation and report persistent errors",
        "invalid_model" => "use a currently advertised model option or omit the model override",
        "model_retired" => "GPT 6.2 is retired for new Codex work: name an astra-6-3-* preset (astra-6-3-medium by default, astra-6-3-high only for the critical class); existing 6.2 children can still be continued",
        "astra_max_approval_required" => "Astra efforts above high (xhigh, max, ultra, persistent) need the owner's explicit request or approval in this turn; use astra-6-3-medium (or astra-6-3-high for the critical class), or ask the owner in chat first",
        "reserved_type_name" | "unknown_subagent_type" => "use an available built-in or custom subagent type from subagents.list; use a new name when defining a custom type",
        "invalid_args" | "schema_validation_failed" | "invalid_policy" => "validate the structured arguments, result and policy against the declared workflow schema",
        "workspace_prepare_failed" | "runtime_prepare_failed" | "invalid_preparation" | "worker_registration_failed" | "child_registration_failed" => "the child could not be prepared; inspect the permitted execution placement and original receipt",
        "workflow_start_uncertain" => "workflow launch is unconfirmed; inspect matrix_receipt for the original operation without starting a replacement blindly",
        "workflow_start_refused" => "inspect workflow and Machine readiness before retrying; reconcile the original operation first",
        "environment_error" | "spawn_failed" => "check the command's allowed working directory and environment on the Target Machine; inspect its original receipt before retrying",
        "read_timeout" => "read a smaller command output window or wait for the command to finish",

        "call_limit" | "concurrency_limit" | "account_busy" => "the managed-call budget or an account slot is exhausted; inspect calls.capabilities and existing calls; observe their results before arranging any new call",
        "request_conflict" => "this operation already names a different request; examine its original receipt and never replay changed input with the same ID",
        "conversation_unavailable" => "inspect the original call/child; use a fresh call only for a genuinely new request",
        "review_rounds_exhausted" => "this review's round budget is exhausted; finish the task or await new owner direction",
        "risk_reason_required" => "a high-risk review needs a concrete reason for its declared risk",
        "invalid_instruction" => "supply a task instruction or review focus, not a native command invocation",
        "invalid_contract" | "invalid_input" => "check the declared action schema and required arguments",
        "calls_declined" => "the owner declined this call; do not retry it without new owner direction",
        "orchestrated_child_calls_forbidden" => "ask the coordinator to arrange managed calls; this child cannot launch them",
        "folder_unavailable" => "the current folder placement is unavailable; read the session and allowed placements before retrying",
        "purged" => "the target was permanently deleted; discover current items rather than retrying the old ID",
        "capability_disabled: Cowboy code checks are disabled for this session."
        | "capability_disabled: Matrix code checks are disabled for this session." => "Matrix code checks are disabled for this session; use the native check tool or ask the owner about available capabilities",
        _ => shared_hint(code).unwrap_or("inspect the current state and the operation contract before retrying; reconcile any uncertain effect with matrix_receipt"),
    };
    format!("{advice}; see matrix_read({{help:\"{topic}\"}})")
}

pub(super) fn action_error(action: &str, error: ActionError) -> Value {
    let hint = action_hint(action, error.code);
    let message = match error.detail {
        Some(detail) => format!("{detail}; {hint}"),
        None => hint,
    };
    json!({"schema":1,"state":"error","error":{"code":error.code,"message":message}})
}

/// Keep domain-provided refusal metadata (admission, current revision etc.),
/// including existing actionable messages, and supply a safe fallback for
/// older code-only domain envelopes. Ensure these are definite schema-1
/// replies, not transport uncertainty.
pub(super) fn complete_action_reply(action: &str, reply: &mut Value) {
    if reply["state"] == "error" {
        reply["schema"] = json!(1);
        complete_error_message(action, reply);
    } else if reply["state"] == "ok" {
        // Accepted calls and widget receipts can contain an in-band error.
        // Keep their receipt/lifecycle state and never turn them into a
        // not-submitted refusal.
        if reply["value"]["state"] == "error" {
            complete_error_message(action, &mut reply["value"]);
        } else if reply["value"]["status"] == "finished"
            && reply["value"]["result"]["state"] == "error"
        {
            complete_error_message(action, &mut reply["value"]["result"]);
        }
    }
}

fn complete_error_message(action: &str, holder: &mut Value) {
    if let Some(code) = holder["error"]["code"].as_str()
        && holder["error"]["message"]
            .as_str()
            .is_none_or(str::is_empty)
    {
        holder["error"]["message"] = json!(action_hint(action, code));
    }
}

/// Control results use receipt status and a domain error, not a top-level
/// state:error. Decorate that projection without changing the stored receipt
/// or treating an unknown effect as a refusal.
pub(super) fn complete_control_receipt(receipt: &mut Value) {
    if !matches!(receipt["status"].as_str(), Some("rejected" | "unknown")) {
        return;
    }
    if let Some(result) = receipt.get_mut("result") {
        complete_error_message("control.apply", result);
    }
    if receipt["message"]
        .as_str()
        .is_some_and(|message| !message.is_empty())
        || receipt["reason"]
            .as_str()
            .is_some_and(|reason| !reason.is_empty())
    {
        return;
    }
    let code = receipt["error"]
        .as_str()
        .map(|error| error.split_once(": ").map_or(error, |(code, _)| code))
        .or_else(|| {
            receipt
                .pointer("/result/error/code")
                .and_then(Value::as_str)
        });
    if let Some(code) = code {
        receipt["message"] = json!(action_hint("control.apply", code));
    } else if receipt["status"] == "rejected" {
        receipt["message"] = json!(
            "the operation was rejected; inspect its receipt and matrix.control.describe(name) before retrying"
        );
    }
}

/// A dispatched control operation may already have crossed an effect boundary.
/// Keep the existing receipt shape and its code/string, not a new top-level
/// refusal, and derive guidance independently of any domain error text.
pub(super) fn dispatch_refusal(name: &str, error: String) -> Value {
    let (code, _) = error.split_once(": ").unwrap_or((&error, ""));
    json!({"status":"unknown","error":error,"message":format!(
        "{}; resolve the original control operation with matrix_receipt before any new effect",
        action_hint(name, code)
    )})
}

/// A managed-call error without a call_id is an operation failure. Preserve
/// its model-facing diagnosis; accepted lifecycle records remain data.
pub(super) fn managed_call_failure(value: &Value) -> Option<String> {
    if value["state"] != "error" || value.get("call_id").is_some() {
        return None;
    }
    let code = value
        .pointer("/error/code")
        .and_then(Value::as_str)
        .unwrap_or("unavailable");
    Some(
        match value.pointer("/error/message").and_then(Value::as_str) {
            Some(message) if !message.is_empty() => format!("{code}: {message}"),
            _ => code.to_owned(),
        },
    )
}

/// Non-terminal calls.result is an in-band refusal, not a broker exception.
/// It reserves no result bytes or notice consumption. Preserve its call
/// identity and state while teaching the reader how to obtain a result.
pub(super) fn pending_call_result(mut value: Value) -> Value {
    if value["state"] == "error"
        && value["error"]["code"] == "not_ready"
        && value["error"]["message"].as_str().is_none_or(str::is_empty)
    {
        value["error"]["message"] = json!(shared_hint("not_ready").expect("known diagnostic"));
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_check_refusal_keeps_legacy_code_and_uses_matrix_prose() {
        let code = "capability_disabled: Cowboy code checks are disabled for this session.";
        let error = action_error("code.check", code.into());
        assert_eq!(error["error"]["code"], code);
        assert!(
            error["error"]["message"]
                .as_str()
                .unwrap()
                .starts_with("Matrix code checks are disabled")
        );
    }

    #[test]
    fn actionable_action_errors_keep_the_schema_and_never_echo_values() {
        for (code, hint) in [
            ("invalid_operation", "operation ID"),
            ("operation_conflict", "matrix_receipt"),
            ("outcome_unknown", "original"),
            ("invalid_preset", "provider/preset"),
            ("invalid_task_id", "1 to 64"),
            ("invalid_base", "SHA"),
            ("operation_must_be_call_id", "arguments.call_id"),
            ("read_only", "matrix.control.read"),
            ("owner_only_preference", "only the person"),
            ("tools_widening_denied", "narrow, not widen"),
        ] {
            let error = action_error("control.apply", code.into());
            assert_eq!(error["schema"], 1);
            assert_eq!(error["state"], "error");
            assert_eq!(error["error"]["code"], code);
            assert!(
                error["error"]["message"].as_str().unwrap().contains(hint),
                "{error}"
            );
        }
        let mut envelope = json!({"state":"error","error":{"code":"revision_conflict","admission":"not_submitted"},"current":7});
        complete_action_reply("preferences.update", &mut envelope);
        assert_eq!(envelope["schema"], 1);
        assert_eq!(envelope["error"]["code"], "revision_conflict");
        assert_eq!(envelope["error"]["admission"], "not_submitted");
        assert_eq!(envelope["current"], 7);
        assert!(
            envelope["error"]["message"]
                .as_str()
                .unwrap()
                .contains("re-read")
        );
    }

    #[test]
    fn managed_call_refusals_keep_their_detail_and_accepted_calls_stay_data() {
        let value = json!({"state":"error","error":{"code":"capacity","message":"retry after current calls finish"}});
        assert_eq!(
            managed_call_failure(&value),
            Some("capacity: retry after current calls finish".into())
        );
        let mut accepted = value;
        accepted["call_id"] = json!("call");
        assert_eq!(managed_call_failure(&accepted), None);
        let pending = pending_call_result(
            json!({"state":"error","call_id":"call","error":{"code":"not_ready","admission":"accepted"}}),
        );
        assert_eq!(pending["error"]["code"], "not_ready");
        assert_eq!(pending["error"]["admission"], "accepted");
        assert!(
            pending["error"]["message"]
                .as_str()
                .unwrap()
                .contains("calls.wait")
        );
    }

    #[test]
    fn bare_cursor_errors_explain_how_to_restart_and_keep_the_echo() {
        let error = call_error("sessions.events", r#"{"after":5}"#, "invalid_cursor".into());
        assert_eq!(error["code"], "invalid_cursor");
        let message = error["message"].as_str().unwrap();
        assert!(message.contains("received {\"after\":5}"));
        assert!(message.contains("restart without after/before/offset"));
        assert!(message.contains(r#"matrix_read({help:"sessions"})"#));
    }

    #[test]
    fn calls_not_found_and_control_read_errors_give_targeted_guidance() {
        for op in [
            "calls.inspect",
            "calls.wait",
            "calls.result",
            "calls.observe",
        ] {
            let error = call_error(op, r#"{"call_id":"call-parent"}"#, "not_found".into());
            assert_eq!(error["code"], "not_found");
            let message = error["message"].as_str().unwrap();
            assert!(
                message.contains("scoped to the session that started them")
                    && message.contains("matrix.calls.list()")
                    && message.contains(
                        "delegated/child sessions cannot read calls started by their parent"
                    ),
                "{op}: {message}"
            );
        }
        let control = call_error(
            "control.read",
            r#"{"name":"projects.workspaces","input":{"machine_id":"hawk"}}"#,
            "invalid_argument: machine_id is not accepted".into(),
        );
        assert_eq!(control["code"], "invalid_argument");
        let message = control["message"].as_str().unwrap();
        assert!(
            message.contains(r#"matrix.control.describe("projects.workspaces")"#)
                && message.contains(r#"matrix_read({help:"control"})"#),
            "{message}"
        );
        // Unsafe operation names fall back to the generic describe placeholder.
        let unsafe_control = call_error(
            "control.read",
            r#"{"name":"bad name;secret","input":{}}"#,
            "invalid_argument".into(),
        );
        let unsafe_msg = unsafe_control["message"].as_str().unwrap();
        assert!(
            unsafe_msg.contains("matrix.control.describe(name)")
                && !unsafe_msg.contains(r#"describe("bad"#),
            "{unsafe_msg}"
        );
    }
}
