//! Explicit effects. Generated read programs cannot reach this dispatcher.
//! Each domain retains its own durable identity and recovery contract.
use super::*;
use crate::managed_calls::Request;
use crate::store::{
    draft_documents::{DraftArchiveOptions, DraftChange, DraftMutation, DraftResult},
    library::{folders::Refused, side::LibraryUnavailable},
};
use serde::Deserialize;

// Serialize this small, infrequent configuration surface across its two
// domain writers so one operation cannot race into About and Zed together.
static PREFERENCE_WRITES: LazyLock<tokio::sync::Mutex<()>> =
    LazyLock::new(|| tokio::sync::Mutex::new(()));

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CallInput {
    #[serde(default = "auto")]
    provider: String,
    #[serde(default)]
    instruction: Option<String>,
    #[serde(default)]
    focus: Option<String>,
    #[serde(default)]
    design: bool,
    #[serde(default)]
    purpose: Option<String>,
    #[serde(default)]
    capability: Option<String>,
    #[serde(default)]
    child_session_id: Option<String>,
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    root: Option<String>,
    /// A context ask: `[{session_id, after?, before?}]` whose recorded
    /// history the child reads instead of a worktree.
    #[serde(default)]
    sessions: Vec<Value>,
    #[serde(default)]
    preset: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    task: Option<String>,
    #[serde(default)]
    base: Option<String>,
    #[serde(default)]
    fresh: bool,
    #[serde(default)]
    notify: bool,
    /// Declared risk class (or legacy high) on review.start, or on a calls.start review or
    /// design_review (a continued round declares its own tier).
    #[serde(default)]
    risk: Option<String>,
    role: Option<String>,
    category: Option<String>,
    paths: Option<Vec<String>>,
    traits: Option<Vec<String>>,
    escalated_from: Option<String>,
    escalation_trigger: Option<String>,
    /// Explicitly request one-time owner approval in Cowboy UI when a
    /// restricted preset (such as Codex `astra-max`) was not already requested
    /// by the user.
    #[serde(default)]
    ask: bool,
}

impl CallInput {
    fn routing(&self) -> crate::managed_calls::review::RoutingMetadata {
        crate::managed_calls::review::RoutingMetadata {
            role: self.role.clone(),
            category: self.category.clone(),
            paths: self.paths.clone(),
            traits: self.traits.clone(),
            escalated_from: self.escalated_from.clone(),
            escalation_trigger: self.escalation_trigger.clone(),
        }
    }
}

const SESSIONS_ALONE: &str = "sessions makes a fresh analysis call over recorded history only; omit purpose (or pass analysis), capability, child_session_id, files and root";

fn auto() -> String {
    "auto".into()
}

/// A refused call names the violated rule. Messages are fixed text or
/// field-name-only diagnostics: they never echo instructions, paths, or values.
#[derive(Debug)]
pub(super) struct CallRefusal {
    pub code: &'static str,
    pub message: std::borrow::Cow<'static, str>,
}

const fn refuse(message: &'static str) -> CallRefusal {
    CallRefusal {
        code: "invalid_argument",
        message: std::borrow::Cow::Borrowed(message),
    }
}

fn refuse_owned(message: String) -> CallRefusal {
    CallRefusal {
        code: "invalid_argument",
        message: std::borrow::Cow::Owned(message),
    }
}

const CALL_INPUT_KEYS: &[&str] = &[
    "provider",
    "instruction",
    "focus",
    "design",
    "purpose",
    "capability",
    "child_session_id",
    "files",
    "root",
    "sessions",
    "preset",
    "title",
    "reason",
    "task",
    "base",
    "fresh",
    "notify",
    "risk",
    "role",
    "category",
    "paths",
    "traits",
    "escalated_from",
    "escalation_trigger",
    "ask",
];

impl CallRefusal {
    fn value(&self) -> Value {
        json!({"schema":1,"state":"error","error":{"code":self.code,"message":self.message}})
    }
}

fn input_refusal(error: &crate::managed_calls::InputError) -> CallRefusal {
    use crate::managed_calls::InputError;
    refuse(match error {
        InputError::RequestTooLarge => "request exceeds the size limit",
        InputError::InvalidInstruction => "instruction must be non-empty text up to 128 KiB",
        InputError::InvalidContext => {
            "image calls take up to 4 files, and image.edit needs files or child_session_id; a base-bound review needs root; sessions takes up to 8 distinct {session_id, after?, before?} with after < before"
        }
        InputError::InvalidConversation => "child_session_id is not a valid session id",
        InputError::InvalidLabels => "title and reason must be short single-line text",
        InputError::InvalidOutput => "the requested output format is not supported",
        InputError::InvalidJson
        | InputError::InvalidContract
        | InputError::UnsupportedSchema
        | InputError::InvalidRequestId => "operation must be a valid id; check argument types",
    })
}

/// Title and selection reason are display text that never affects reuse or
/// admission; fold them to the label bound instead of refusing the call.
fn display_label(text: &str) -> String {
    const MAX: usize = 256;
    let line = text
        .split(char::is_control)
        .filter(|part| !part.trim().is_empty())
        .map(str::trim)
        .collect::<Vec<_>>()
        .join(" ");
    if line.len() <= MAX {
        return line;
    }
    let end = line.floor_char_boundary(MAX - '…'.len_utf8());
    format!("{}…", line[..end].trim_end())
}

const TASK_NEEDS_BASE: &str = "task binds reuse to a commit and needs base (full SHA from `git rev-parse <ref>`); omit both for an unbound review such as a design document";

/// The request contract reports these context faults as one; name each.
fn context_fault(files: &[String], root: Option<&str>) -> Option<&'static str> {
    if files.len() > 32 {
        return Some(
            "files takes at most 32 paths; attach the most relevant files or a captured summary",
        );
    }
    if files
        .iter()
        .collect::<std::collections::BTreeSet<_>>()
        .len()
        != files.len()
    {
        return Some("files lists the same path twice");
    }
    if root.is_some_and(|root| root == "/" || !crate::managed_calls::absolute_root(root)) {
        return Some(
            "root must be an absolute normalized directory other than /, without a trailing /, '.', '..' or '//'",
        );
    }
    None
}

/// The request purpose. A context ask (`sessions`) is only ever a fresh
/// analysis over recorded history.
/// Risk classes on review.start or a calls.start review or design
/// review (a continued round declares its own tier).
fn check_risk(input: &CallInput, review: bool) -> Result<(), CallRefusal> {
    input
        .routing()
        .validate(input.risk.as_deref(), input.reason.as_deref())
        .map_err(refuse)?;
    let Some(_risk) = input.risk.as_deref() else {
        return Ok(());
    };
    if !review && !matches!(input.purpose.as_deref(), Some("review" | "design_review")) {
        return Err(refuse(
            "risk belongs to review.start or a calls.start review or design_review",
        ));
    }
    Ok(())
}

fn call_purpose(input: &CallInput, review: bool) -> Result<String, CallRefusal> {
    if !input.sessions.is_empty()
        && (review
            || input.capability.is_some()
            || input
                .purpose
                .as_deref()
                .is_some_and(|purpose| purpose != "analysis")
            || input.child_session_id.is_some()
            || !input.files.is_empty()
            || input.root.is_some())
    {
        return Err(refuse(SESSIONS_ALONE));
    }
    Ok(if review {
        if input.design {
            "design_review"
        } else {
            "review"
        }
        .to_owned()
    } else if let Some(capability) = &input.capability {
        match capability.as_str() {
            "image.generate" => "image_generate",
            "image.edit" => "image_edit",
            _ => {
                return Err(CallRefusal {
                    code: "unsupported_capability",
                    message: std::borrow::Cow::Borrowed(
                        "capability must be image.generate or image.edit",
                    ),
                });
            }
        }
        .to_owned()
    } else {
        input.purpose.clone().unwrap_or_else(|| "analysis".into())
    })
}

fn call_output_value(
    provider: &str,
    purpose: &str,
    review: bool,
    bound_review: bool,
    policy: &CallBuildPolicy,
) -> Result<Value, CallRefusal> {
    if bound_review {
        return Ok(
            json!({"format":"json_schema","schema":crate::managed_calls::review::output_schema()}),
        );
    }
    if review
        && provider == "auto"
        && let Some(replayed) = &policy.replayed_output
    {
        return serde_json::to_value(replayed)
            .map_err(|_| refuse("arguments could not be encoded"));
    }
    if matches!(purpose, "review" | "design_review")
        && (provider == "antigravity"
            || policy.continued_antigravity
            || (review && policy.allow_antigravity_auto && provider == "auto"))
    {
        return Ok(
            json!({"format":"json_schema","schema":crate::managed_calls::review::output_schema()}),
        );
    }
    Ok(json!({"format":"text"}))
}

#[derive(Default)]
struct CallBuildPolicy {
    allow_antigravity_auto: bool,
    continued_antigravity: bool,
    replayed_output: Option<crate::managed_calls::OutputFormat>,
    replayed_instruction: Option<String>,
    replayed_without_class: bool,
}

#[cfg(test)]
fn call_action(action: &str, args: Value, operation: &str) -> Result<Action, CallRefusal> {
    call_action_with_policy(action, args, operation, &CallBuildPolicy::default())
}

fn parse_call_input(args: Value) -> Result<CallInput, CallRefusal> {
    if let Some(map) = args.as_object() {
        for key in map.keys() {
            if !CALL_INPUT_KEYS.contains(&key.as_str()) {
                let hint = if key == "agent" {
                    " (use 'provider' instead of 'agent')"
                } else {
                    ""
                };
                return Err(refuse_owned(format!(
                    "unknown argument key{hint}; accepted keys: {}. See matrix_read({{help:\"actions\"}})",
                    CALL_INPUT_KEYS.join(", ")
                )));
            }
        }
    }
    serde_json::from_value(args)
        .map_err(|_| refuse("unknown or mistyped argument; see matrix_read({help:\"actions\"})"))
}

#[cfg(test)]
fn call_action_with_policy(
    action: &str,
    args: Value,
    operation: &str,
    policy: &CallBuildPolicy,
) -> Result<Action, CallRefusal> {
    let input = parse_call_input(args)?;
    call_action_from_input(action, input, operation, policy)
}

/// calls.start with purpose review or design_review and any review scope
/// (focus, task, base or fresh) builds exactly the request review.start does.
fn scoped_review(action: &str, input: &CallInput) -> bool {
    action == "calls.start"
        && matches!(input.purpose.as_deref(), Some("review" | "design_review"))
        && (input.focus.is_some() || input.task.is_some() || input.base.is_some() || input.fresh)
}

/// Rewrite a scoped calls.start review into review.start's input form.
fn adopt_review_scope(action: &str, input: &mut CallInput) -> Result<bool, CallRefusal> {
    if !scoped_review(action, input) {
        return Ok(false);
    }
    if input.design {
        return Err(refuse(
            "design belongs to review.start; calls.start reviews a design with purpose:\"design_review\"",
        ));
    }
    if input.instruction.is_some() {
        return Err(refuse(
            "pass focus (review scope) for a fresh review or instruction for a continuation (with child_session_id) or analysis, not both",
        ));
    }
    if input.capability.is_some() {
        return Err(refuse("pass capability or purpose, not both"));
    }
    if input.child_session_id.is_some() {
        return Err(refuse(
            "focus, task, base and fresh start a fresh review; continue a review child with {purpose:\"review\"|\"design_review\", child_session_id, instruction, risk, notify} instead",
        ));
    }
    input.design = input.purpose.as_deref() == Some("design_review");
    input.purpose = None;
    Ok(true)
}

const REVIEW_CALIBRATION: &str = "\n\nReview finding calibration: Return verdict \"approve\" with zero findings when no concrete defect exists. Reserve critical/high for demonstrable runtime failure, data loss/corruption, broken build/deploy/startup, actual access/auth bypass, or an explicit requirement violated on a concrete trigger path. Do not report speculative what-ifs, theoretical hardening or style nits as blockers. Drop low-confidence concerns and collapse findings with the same root cause into one finding.";
const REVIEW_FOLLOWUP_FENCE: &str = "\n\nFollow-up review scope: Verify ONLY whether prior blocking findings were resolved and whether the fixes introduced concrete regressions. Do not re-audit untouched areas or invent new speculative/minor issues. Approve with zero findings if no concrete defect remains in that scope.";

fn review_calibration(review: bool, purpose: &str, continuing: bool) -> &'static str {
    if continuing && matches!(purpose, "review" | "design_review") {
        REVIEW_FOLLOWUP_FENCE
    } else if review {
        REVIEW_CALIBRATION
    } else {
        ""
    }
}

fn build_instruction(
    input: &mut CallInput,
    review: bool,
    purpose: &str,
    policy: &CallBuildPolicy,
) -> Result<String, CallRefusal> {
    let mut instruction = if review {
        crate::managed_calls::review_instruction(
            input.design,
            input.focus.as_deref().unwrap_or(""),
            input.base.as_deref(),
        )
    } else {
        input
            .instruction
            .take()
            .ok_or(refuse("calls.start needs instruction"))?
    };
    let calibration = review_calibration(review, purpose, input.child_session_id.is_some());
    // A same-operation retry of a pre-calibration call must retain its exact
    // accepted input. Only omit the new suffix if the raw instruction equals
    // the recorded one; altered focus/instruction still conflicts on replay.
    if !instruction.trim().is_empty()
        && policy.replayed_instruction.as_deref() != Some(instruction.as_str())
    {
        instruction.push_str(calibration);
    }
    Ok(instruction)
}

fn call_action_from_input(
    action: &str,
    mut input: CallInput,
    operation: &str,
    policy: &CallBuildPolicy,
) -> Result<Action, CallRefusal> {
    let review = adopt_review_scope(action, &mut input)? || action == "review.start";
    if review && input.child_session_id.is_some() {
        return Err(refuse(
            "review.start always starts a fresh review; routine reviews are 1 round per turn, and to continue a high-risk review child (up to 3 rounds while critical/high findings remain) or an explicit user follow-up, use calls.start({purpose:\"review\"|\"design_review\",child_session_id,instruction,risk}) without preset, or omit child_session_id on review.start with the same task, base and root to reuse captured input",
        ));
    }
    if review
        && (input.instruction.is_some() || input.purpose.is_some() || input.capability.is_some())
    {
        return Err(refuse(
            "review.start takes focus, not instruction, purpose or capability",
        ));
    }
    if !review
        && (input.focus.is_some()
            || input.design
            || input.task.is_some()
            || input.base.is_some()
            || input.fresh)
    {
        return Err(refuse(
            "focus, task, base and fresh need purpose review or design_review (or review.start); design belongs to review.start",
        ));
    }
    check_risk(&input, review)?;
    if input.task.is_some() != input.base.is_some() {
        return Err(refuse(TASK_NEEDS_BASE));
    }
    if input.capability.is_some() && input.purpose.is_some() {
        return Err(refuse("pass capability or purpose, not both"));
    }
    if input.preset.is_some() && input.child_session_id.is_some() {
        return Err(refuse(
            "a child_session_id continuation keeps the child's preset; omit preset, or start a fresh call to change it",
        ));
    }
    if input
        .base
        .as_deref()
        .is_some_and(|base| !crate::managed_calls::review::valid_base(base))
    {
        return Err(refuse(
            "base must be a full 40- or 64-hex commit id, not a short or symbolic ref; resolve it with `git rev-parse <ref>` and never pad a short id",
        ));
    }
    // The request contract reports root and file faults together; split the
    // common mistake of attaching absolute paths instead of root-relative ones.
    if input
        .files
        .iter()
        .any(|file| !crate::managed_calls::relative_file(file))
    {
        return Err(refuse(
            "files must be paths relative to root, without a leading /, '.' or '..' segments; capture files outside root into the worktree first",
        ));
    }
    if let Some(message) = context_fault(&input.files, input.root.as_deref()) {
        return Err(refuse(message));
    }
    if review && input.task.is_some() && input.root.is_none() {
        return Err(refuse(
            "a base-bound review (with task/base) needs root (the target worktree path on the execution machine); omit task and base for an unbound review",
        ));
    }
    // A description passed as task fails later as an opaque context error.
    if input
        .task
        .as_deref()
        .is_some_and(|task| !crate::managed_calls::valid_id(task))
    {
        return Err(refuse(
            "task must be a short id (letters, digits, '-', '_' or '.', up to 128); put the description in focus",
        ));
    }
    let purpose = call_purpose(&input, review)?;
    let instruction = build_instruction(&mut input, review, &purpose, policy)?;
    let mut labels = input.routing().labels(input.risk.as_deref());
    if input.risk.is_none() && matches!(purpose.as_str(), "review" | "design_review") {
        labels.insert(crate::managed_calls::review::CLASS, "routine".into());
    }
    if policy.replayed_without_class
        && matches!(input.risk.as_deref(), None | Some("routine" | "high"))
    {
        labels.remove(crate::managed_calls::review::CLASS);
    }
    if let Some(title) = input.title {
        labels.insert("title", display_label(&title));
    }
    if let Some(reason) = input.reason {
        labels.insert("selection_reason", display_label(&reason));
    }
    if input.notify {
        labels.insert(crate::managed_calls::review::NOTIFY, "parent".to_owned());
    }
    let bound_review = input.task.is_some() && input.base.is_some();
    if let (Some(task), Some(base)) = (input.task, input.base) {
        labels.insert(crate::managed_calls::review::TASK, task);
        labels.insert(crate::managed_calls::review::BASE, base);
        labels.insert(
            crate::managed_calls::review::REUSE,
            (!input.fresh).to_string(),
        );
    }
    let output = call_output_value(&input.provider, &purpose, review, bound_review, policy)?;
    let conversation = match input.child_session_id {
        Some(child) => json!({"mode":"continue","child_session_id":child}),
        None => json!({"mode":"fresh"}),
    };
    let mut document = json!({
        "schema":1,"request_id":operation,"purpose":purpose,"instruction":instruction,
        "context":{"scope":"current-worktree","files":input.files,"root":input.root,"sessions":input.sessions},
        "access":"read-only","conversation":conversation,"labels":labels,"output":output
    });
    if let Some(paths) = input.paths {
        document["routing"] = json!({"paths":paths});
    }
    let request = Request::parse(
        &serde_json::to_vec(&document).map_err(|_| refuse("arguments could not be encoded"))?,
    )
    .map_err(|error| input_refusal(&error))?;
    let action = Action::Start {
        provider: input.provider,
        request: Box::new(request),
        wait_ms: 0,
        preset: input.preset,
    };
    action
        .validate()
        .map_err(|_| refuse("provider or preset is not a valid id"))?;
    Ok(action)
}

pub(super) fn document_operation(parent: &str, operation: &str) -> String {
    format!(
        "agent-{}",
        crate::admin::hex_sha256(
            &serde_json::to_vec(&(parent, operation)).expect("strings serialize")
        )
    )
}

fn review_operation(owner: &str, parent: &str, operation: &str) -> String {
    document_operation(&format!("{owner}:{parent}"), operation)
}

fn success(value: Value) -> Value {
    json!({"schema":1,"state":"ok","value":value})
}

fn call_result(mut value: Value) -> Value {
    if let Some(map) = value.as_object_mut() {
        map.remove("schema");
        map.remove("next");
    }
    if value["state"] == "error" && value.get("call_id").is_none() {
        // The gateway treats a reply without its schema as an uncertain outcome,
        // which would report a definite refusal as `outcome_unknown`.
        value["schema"] = json!(1);
        value
    } else {
        success(value)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DocumentInput {
    document_id: String,
    expected_revision: i64,
    change: DraftChange,
}

fn document_input(args: Value) -> Result<DocumentInput, ActionError> {
    // The legacy product writer defaults omitted attachments to an empty list.
    // Agent replacement must be explicit; ordinary edits use write_text.
    if args["change"]["type"] == "write" && args["change"].get("attachments").is_none() {
        return Err(ActionError::argument(
            "change.attachments is required for change.type:write; use write_text for text-only edits",
        ));
    }
    serde_json::from_value(args).map_err(ActionError::from)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReceiptInput {
    domain: String,
    operation: String,
}

/// Derive the current product permission; a session owner id alone is not a
/// grant to write and a disabled/deleted user must never retain access.
pub(super) async fn document_owner(
    hub: &crate::core::Hub,
    store: Option<&crate::store::Store>,
    meta: &SessionMeta,
) -> Result<String, &'static str> {
    let owner = meta.owner_user_id.as_deref().ok_or("permission_denied")?;
    let store = store.ok_or("unavailable")?;
    let user = store
        .user_by_id(owner)
        .await
        .map_err(|_| "unavailable")?
        .ok_or("permission_denied")?;
    let principal = super::super::product_principal(hub, &user);
    if meta.system
        || user.disabled_at_ms.is_some()
        || !principal.can_reorder()
        || hub
            .session_info(&meta.id)
            .is_none_or(|info| info.meta.closing || info.meta.owner_user_id != meta.owner_user_id)
    {
        return Err("permission_denied");
    }
    Ok(owner.to_owned())
}

pub(super) async fn preference_owner(
    state: &AppState,
    meta: &SessionMeta,
) -> Result<String, &'static str> {
    active_preference_owner(&state.hub, state.store.as_ref(), meta).await
}

pub(in crate::server) use super::super::agent_api_bridge::read_parent;

pub(super) async fn account_owner(
    state: &AppState,
    meta: &SessionMeta,
) -> Result<String, &'static str> {
    document_owner(&state.hub, state.store.as_ref(), meta).await
}

use super::super::agent_api_bridge::active_preference_owner;

fn retired_action(action: &str) -> Option<Value> {
    (action.starts_with("workflows.") || action.starts_with("subagents."))
        .then(|| action_error(action, "orchestration_removed".into()))
}

#[test]
fn retired_orchestration_adapter_gets_a_terminal_reply() {
    for action in ["workflows.start", "subagents.start", "subagents.read"] {
        let reply = retired_action(action).unwrap();
        assert_eq!(reply["error"]["code"], "orchestration_removed");
        assert!(
            reply["error"]["message"]
                .as_str()
                .unwrap()
                .contains("Do not retry")
        );
        assert!(!super::manifest::is_declared_action(action));
    }
    assert!(retired_action("swarm.add").is_none());
}

pub(in crate::server) async fn invoke(
    state: &Arc<AppState>,
    meta: &SessionMeta,
    ledger: &Ledger,
    action: &str,
    args: Value,
    operation: Option<&str>,
    invocation: super::super::agent_api_bridge::Invocation,
) -> Value {
    let started = tokio::time::Instant::now();
    if let Some(error) = retired_action(action) {
        return error;
    }
    if let Err(reason) = super::authorize_tool(state, meta, action).await {
        return action_error(action, reason.into());
    }
    if action != "receipts.get"
        && let Some(reason) = state.hub.left_out_reason(&meta.id)
    {
        let error = super::errors::ActionError::with_detail("session_unavailable", reason);
        return action_error(action, error);
    }
    // Active safety fence check (C3): fail closed on safety-fenced Cowboy MCP experiments
    // while still permitting `receipts.get` for reconciling in-flight uncertain writes.
    let mut active_assignment: Option<
        crate::store::experiments::SessionExperimentAssignmentRecord,
    > = None;
    if let Some(store) = state.store.as_ref() {
        if action != "receipts.get"
            && let Ok(fences) = store
                .active_safety_fences_for_session(
                    &meta.id,
                    crate::store::experiments::ExperimentLayer::CowboyMcp,
                )
                .await
            && !fences.is_empty()
        {
            return action_error(action, "capability_fenced_safety".into());
        }
        if let Ok(assignments) = store.list_session_experiment_assignments(&meta.id).await {
            active_assignment = assignments.into_iter().find(|a| {
                a.layer == crate::store::experiments::ExperimentLayer::CowboyMcp
                    && a.arm_id.is_some()
            });
        }
    }
    // Delegation is a control operation; bucket it apart from other writes.
    let inner_op = if action == "control.apply" && args["name"] == "sessions.delegate" {
        "sessions.delegate"
    } else {
        action
    };
    let mut out = match execute(state, meta, ledger, action, args, operation, &invocation).await {
        Ok(value) => value,
        Err(error) => action_error(inner_op, error),
    };
    errors::complete_action_reply(inner_op, &mut out);
    let is_ok = out.get("state").and_then(Value::as_str) == Some("ok");
    let err_code = (!is_ok)
        .then(|| {
            out.pointer("/error/code")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .flatten();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let session_created_at_ms =
        super::experiments_runtime::session_creation(meta, active_assignment.as_ref());
    let event_id = crate::store::experiments::sha256_hex(&format!(
        "agent-invoke:{}:{}:{}:{}",
        meta.id,
        action,
        operation.unwrap_or("none"),
        now_ms
    ))[..32]
        .to_owned();
    let bytes = serde_json::to_vec(&out).map_or(0, |b| b.len());
    let fact = crate::store::experiments::ExperimentMcpCallFact {
        agent_no: i32::try_from(meta.active_agent_no).unwrap_or(1),
        session_id: meta.id.clone(),
        session_created_at_ms,
        producer_kind: crate::store::experiments::McpProducerKind::ControllerAgentApi,
        event_id,
        subagent_id: meta.subagent_parent_id.as_ref().map(|_| meta.id.clone()),
        occurred_at_ms: now_ms,
        ingested_at_ms: now_ms,
        provider: meta.provider.clone(),
        model_bucket: super::experiments_runtime::session_model_bucket(&state.hub, &meta.id),
        server: crate::store::experiments::McpServerKind::Cowboy,
        tool_name: if action == "receipts.get" {
            "cowboy_receipt".to_owned()
        } else {
            "cowboy_execute".to_owned()
        },
        mode: if action == "receipts.get" {
            crate::store::experiments::McpCallMode::Receipt
        } else {
            crate::store::experiments::McpCallMode::Execute
        },
        inner_op: inner_op.to_owned(),
        inner_call_bucket: "1".to_owned(),
        help_topic: None,
        is_repeat_help: false,
        is_paginated: false,
        discovery_source: None,
        status: if is_ok {
            crate::store::experiments::McpCallStatus::Ok
        } else {
            crate::store::experiments::McpCallStatus::Error
        },
        error_code: err_code,
        truncated: false,
        response_bytes: i64::try_from(bytes).unwrap_or(i64::MAX),
        duration_ms: i64::try_from(started.elapsed().as_millis()).unwrap_or(0),
        safety_flag: None,
    };
    super::experiments_runtime::capture_mcp(state, meta, &fact);
    super::experiments_runtime::submit(state, fact, active_assignment.as_ref(), is_ok).await;
    out
}

/// Review directory defaults reuse folder/mobile-review sync; see `review_defaults`.
async fn review_directory_update(
    state: &Arc<AppState>,
    meta: &SessionMeta,
    args: Value,
    operation: &str,
) -> Result<Value, ActionError> {
    let input: crate::review_directory::Change =
        serde_json::from_value(args).map_err(ActionError::from)?;
    let owner = document_owner(&state.hub, state.store.as_ref(), meta).await?;
    let review_operation = review_operation(&owner, &meta.id, operation);
    let operation = document_operation(&meta.id, operation);
    // Prevent reusing an About operation for this distinct domain.
    if state
        .store
        .as_ref()
        .ok_or("unavailable")?
        .preference_receipt(&owner, &operation)
        .await
        .map_err(|_| "unavailable")?
        .is_some()
    {
        return Err("operation_conflict".into());
    }
    state.hub.review_directory_update(
        &review_defaults::actor(&owner),
        &meta.id,
        &review_operation,
        &input,
    )?;
    Ok(success(
        json!({"status":"accepted","scope":input.scope,"durable_receipt":false}),
    ))
}

fn is_unbound_auto_review(action: &str, input: &CallInput) -> bool {
    (action == "review.start" || scoped_review(action, input))
        && input.task.is_none()
        && input.base.is_none()
        && input.provider == super::super::agent_tools::AUTO
}

async fn call_build_policy(
    state: &Arc<AppState>,
    meta: &SessionMeta,
    ledger: &Ledger,
    action: &str,
    input: &CallInput,
    operation: &str,
) -> Result<CallBuildPolicy, &'static str> {
    let policy = super::super::agent_tools::admitted_calls(state, meta).await;
    let allow_antigravity_auto = policy.default == "antigravity"
        || (policy.default == super::super::agent_tools::AUTO
            && policy
                .targets
                .iter()
                .any(|target| target.agent == "antigravity"));
    let continued_antigravity = if action == "calls.start"
        && let Some(child_id) = input.child_session_id.as_deref()
    {
        ledger
            .child(child_id)
            .await
            .map_err(|_| "capacity")?
            .is_some_and(|record| record.provider == "antigravity")
    } else {
        false
    };
    let (replayed_output, replayed_instruction, replayed_without_class) =
        replayed_review_input(state, meta, ledger, action, input, operation).await?;
    Ok(CallBuildPolicy {
        allow_antigravity_auto,
        continued_antigravity,
        replayed_output,
        replayed_instruction,
        replayed_without_class,
    })
}

async fn replayed_review_input(
    state: &AppState,
    meta: &SessionMeta,
    ledger: &Ledger,
    action: &str,
    input: &CallInput,
    operation: &str,
) -> Result<
    (
        Option<crate::managed_calls::OutputFormat>,
        Option<String>,
        bool,
    ),
    &'static str,
> {
    if action != "review.start"
        && !matches!(input.purpose.as_deref(), Some("review" | "design_review"))
    {
        return Ok((None, None, false));
    }
    let Some(original) = ledger.observe(operation).await.map_err(|_| "capacity")? else {
        return Ok((None, None, false));
    };
    let Some(store) = state.store.as_ref() else {
        return Ok((None, None, false));
    };
    let Some(stored) = store
        .managed_call_input(&meta.id, &original.call_id)
        .await
        .map_err(|_| "capacity")?
    else {
        return Ok((None, None, false));
    };
    let output = if is_unbound_auto_review(action, input)
        && original.selection.as_deref() == Some(super::super::agent_tools::AUTO)
    {
        match &stored.output {
            crate::managed_calls::OutputFormat::Text {} => Some(stored.output),
            crate::managed_calls::OutputFormat::JsonSchema { schema }
                if *schema == crate::managed_calls::review::output_schema() =>
            {
                Some(stored.output)
            }
            _ => None,
        }
    } else {
        None
    };
    Ok((
        output,
        Some(stored.instruction),
        !stored
            .labels
            .contains_key(crate::managed_calls::review::CLASS),
    ))
}

/// Start a call from MCP arguments: build the request, pin a context ask's
/// history bounds, then admit it like any other call.
mod agent_target;
use agent_target::select_agent;

async fn start_call(
    state: &Arc<AppState>,
    meta: &SessionMeta,
    ledger: &Ledger,
    action: &str,
    args: Value,
    operation: &str,
) -> Value {
    let origin = super::super::background_tasks::CallOrigin::Mcp {
        action: action.to_owned(),
        operation: operation.to_owned(),
    };
    if action == "review.start" && args["purpose"] == "view_release" {
        let Some(reply) = super::super::managed_calls::release::dispatch(
            state, meta, ledger, &args, operation, &origin,
        )
        .await
        else {
            return refuse("view release requires only a full commit").value();
        };
        return call_result(reply);
    }
    let mut args = args;
    let selected = match select_agent(state, meta, action, &mut args).await {
        Ok(v) => v,
        Err(code) => {
            return call_result(
                json!({"state":"error","error":{"code":code,"admission":"not_submitted"}}),
            );
        }
    };
    let input = match parse_call_input(args) {
        Ok(input) => input,
        Err(refusal) => return refusal.value(),
    };
    let ask = input.ask;
    let build_policy = match call_build_policy(state, meta, ledger, action, &input, operation).await
    {
        Ok(policy) => policy,
        Err(code) => {
            return call_result(
                json!({"state":"error","error":{"code":code,"admission":"not_submitted"}}),
            );
        }
    };
    let mut action = match call_action_from_input(action, input, operation, &build_policy) {
        Ok(action) => action,
        Err(refusal) => return refusal.value(),
    };
    if let Action::Start { request, .. } = &mut action {
        super::super::managed_calls::pin_bounds(state, &meta.id, ledger, request).await;
    }
    use crate::server::agents::calls;
    if let Some((binding, _)) = &selected
        && let Action::Start { request, .. } = &mut action
    {
        if let Some(route) = &binding.route {
            request
                .labels
                .insert(calls::ROUTE_LABEL.into(), calls::route_label(route));
        }
        request.labels.insert(
            calls::LABEL.into(),
            format!("{}/{}", binding.id, binding.revision),
        );
    }
    let dispatch = super::super::managed_calls::dispatch_calls_with_options(
        state, meta, ledger, action, &origin, ask,
    );
    if let Some((binding, legacy)) = selected {
        let alias = binding
            .alias
            .as_ref()
            .map(|id| json!({"alias":id,"canonical_id":binding.id}));
        let route = binding.route.clone();
        let mut outcome = call_result(calls::TARGET.scope(binding, dispatch).await);
        if let Some(receipt) = route {
            outcome["matrix_route"] = receipt;
        }
        if let Some(warning) = alias {
            outcome["alias_warning"] = warning;
        }
        if legacy {
            outcome["deprecation"] =
                json!("Pass agent instead of provider, provider_account_id or preset");
        }
        outcome
    } else {
        call_result(dispatch.await)
    }
}

fn check_orchestrated_child_action(
    meta: &SessionMeta,
    action: &str,
    args: &Value,
) -> Result<(), &'static str> {
    if !meta.is_orchestrated_child() {
        return Ok(());
    }
    if meta.workflow_agent_id.is_some() {
        return Err("workflow_agent_mutation_forbidden");
    }
    if meta.swarm_member_id.is_some() {
        let Some(policy) = meta.swarm_policy.as_ref() else {
            return Err("swarm_worker_policy_missing");
        };
        let allowed = match action {
            "receipts.get" => args["domain"].as_str() == Some("swarm"),
            "code.post_edit" => policy.enable_write_tools,
            "swarm.read" | "swarm.post" | "swarm.claim" | "swarm.complete_task" => true,
            _ => false,
        };
        return if allowed {
            Ok(())
        } else {
            Err("swarm_worker_mutation_forbidden")
        };
    }
    if action == "code.post_edit"
        && meta
            .subagent_policy
            .as_ref()
            .is_some_and(|p| p.enable_write_tools)
    {
        return Ok(());
    }
    Err("subagent_mutation_forbidden")
}

async fn preference_update(
    state: &Arc<AppState>,
    meta: &SessionMeta,
    args: Value,
    operation: &str,
) -> Result<Value, ActionError> {
    let _guard = PREFERENCE_WRITES.lock().await;
    if crate::review_directory::scope_arg(&args["scope"]).is_some() {
        return review_directory_update(state, meta, args, operation).await;
    }
    let input: crate::store::preferences::PreferenceChange =
        serde_json::from_value(args).map_err(ActionError::from)?;
    if crate::store::preferences::person_only_scope(&input.scope) {
        return Err("owner_only_preference".into());
    }
    let owner = if input.scope == crate::superagent::SCOPE {
        document_owner(&state.hub, state.store.as_ref(), meta).await?
    } else {
        preference_owner(state, meta).await?
    };
    if state
        .hub
        .review_default_receipt(&review_operation(&owner, &meta.id, operation))
    {
        return Err("operation_conflict".into());
    }
    let value = super::super::preferences::update_value(
        state,
        &owner,
        &document_operation(&meta.id, operation),
        &input,
        Some(meta),
    )
    .await?;
    let value = crate::superagent::settings_discovery(value);
    if value.get("error").is_some() {
        Ok(json!({"state":"error","error":value["error"],"current":value["current"]}))
    } else {
        Ok(success(value))
    }
}

async fn execute(
    state: &Arc<AppState>,
    meta: &SessionMeta,
    ledger: &Ledger,
    action: &str,
    args: Value,
    operation: Option<&str>,
    invocation: &super::super::agent_api_bridge::Invocation,
) -> Result<Value, ActionError> {
    read_parent(&state.hub, state.store.as_ref(), meta)
        .await
        .map_err(|_| "permission_denied")?;
    super::automation_actions::enforce_action_scope(meta, action, &args)?;
    if super::super::superagent::restricted(state, meta).await?
        && !matches!(action, "superagent.follow_up" | "superagent.propose")
        && !(action == "receipts.get" && args["domain"] == "superagent")
    {
        return Err("superagent_scope_denied".into());
    }
    check_orchestrated_child_action(meta, action, &args)?;
    if action == "receipts.get" {
        return receipt(state, meta, ledger, args, operation).await;
    }
    if let Some(result) = without_operation(state, meta, action, &args).await {
        return result;
    }
    let operation = operation
        .filter(|id| super::manifest::validate_operation_id(id))
        .ok_or("invalid_operation")?;
    if operation.starts_with("sa-") {
        return Err("reserved_operation_prefix".into());
    }
    if !super::manifest::is_declared_action(action) {
        return Err("unknown_operation".into());
    }
    match action {
        "commands.start" => {
            super::command_actions::execute_start(state, meta, args, operation, invocation).await
        }
        "commands.stop" => super::command_actions::execute_stop(state, meta, args).await,
        "automations.check"
        | "automations.stage"
        | "automations.pause"
        | "automations.run_now"
        | "automations.mark_seen"
        | "automations.report_outcome" => {
            super::automation_actions::execute(state, meta, action, args, operation).await
        }
        action if action.starts_with("swarm.") => {
            super::swarm_actions::execute(state, meta, action, args, operation).await
        }
        "superagent.follow_up" | "superagent.propose" => Ok(success(
            super::super::superagent::execute(state, meta, action, args, operation).await?,
        )),
        "control.apply" => {
            let peer_wait = (invocation.peer_wait_ms, invocation.peer_wait_supported);
            Ok(success(
                super::control::apply(state, meta, args, operation, peer_wait).await?,
            ))
        }
        "accounts.transition_plan"
        | "accounts.transition_reconcile"
        | "accounts.reconcile"
        | "accounts.login_cancel_request"
        | "accounts.login_cancel"
        | "accounts.revoke"
        | "accounts.login_start"
        | "accounts.promote_native_login"
        | "accounts.update" => {
            super::account_actions::execute(state, meta, action, args, operation).await
        }
        "code.check" => Ok(success(
            super::code_reads::check(state, meta, &args, operation).await?,
        )),
        "preferences.update" => preference_update(state, meta, args, operation).await,
        "calls.start" | "review.start" => {
            Ok(start_call(state, meta, ledger, action, args, operation).await)
        }
        "calls.cancel" => cancel_call(state, meta, ledger, &args, operation).await,
        "widgets.publish" | "widgets.update" => {
            super::widgets::invoke(state, meta, action, args, operation, invocation)
                .await
                .map_err(Into::into)
        }
        "documents.mutate" => documents_mutate(state, meta, args, operation).await,
        "docs.present" => {
            super::docs::present(state, meta, args, operation, invocation.clear_epoch).await
        }
        _ => Err("unknown_operation".into()),
    }
}

// Actions whose own writer/reader does not use an operation ID.
async fn without_operation(
    state: &Arc<AppState>,
    meta: &SessionMeta,
    action: &str,
    args: &Value,
) -> Option<Result<Value, ActionError>> {
    Some(match action {
        "code.post_edit" => super::code_reads::post_edit(state, meta, args)
            .await
            .map(success),
        "commands.read" => super::command_actions::execute_read(state, meta, args.clone()).await,
        _ => return None,
    })
}

async fn cancel_call(
    state: &Arc<AppState>,
    meta: &SessionMeta,
    ledger: &Ledger,
    args: &Value,
    operation: &str,
) -> Result<Value, ActionError> {
    only_keys(args, &["call_id"]).map_err(ActionError::validation)?;
    let id = arg_str(args, "call_id").map_err(ActionError::validation)?;
    // Cancellation's idempotent identity is the immutable call itself.
    if operation != id {
        return Err("operation_must_be_call_id".into());
    }
    Ok(call_result(
        super::super::managed_calls::dispatch_calls(
            state,
            meta,
            ledger,
            Action::Cancel { call_id: id.into() },
        )
        .await,
    ))
}

/// If the library takes no change, nothing has happened. `other` says what any
/// other error means.
fn library_error(error: &anyhow::Error, other: &'static str) -> ActionError {
    if error.is::<LibraryUnavailable>() || error.is::<Refused>() {
        ActionError::with_detail("unavailable", error.to_string())
    } else {
        other.into()
    }
}

async fn documents_mutate(
    state: &Arc<AppState>,
    meta: &SessionMeta,
    args: Value,
    operation: &str,
) -> Result<Value, ActionError> {
    let input = document_input(args)?;
    let owner = document_owner(&state.hub, state.store.as_ref(), meta).await?;
    let mutation = DraftMutation {
        operation_id: document_operation(&meta.id, operation),
        document_id: input.document_id,
        expected_revision: input.expected_revision,
        change: input.change,
    };
    if let DraftChange::Create {
        parent_id: Some(pid),
        ..
    }
    | DraftChange::Move {
        parent_id: Some(pid),
    } = &mutation.change
        && state.hub.folder_is_trashing_only(pid)
    {
        return Ok(
            json!({"state":"error","error":{"code":"revision_conflict","message":"Destination folder is moving to Trash; try again"}}),
        );
    }
    let folders = state.hub.sync_value("folders")["folders"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| serde_json::from_value::<crate::session_folders::SessionFolder>(v).ok())
        .filter(|f| f.owner_user_id.as_deref().is_none_or(|id| id == owner))
        .collect::<Vec<_>>();
    let outcome = state
        .store
        .as_ref()
        .ok_or("unavailable")?
        .mutate_draft_document_with_options(
            &owner,
            &mutation,
            &folders,
            &DraftArchiveOptions::default(),
        )
        .await
        .map_err(|error| library_error(&error, "outcome_unknown"))?;
    match outcome.result {
        DraftResult::Applied(document) => {
            if let Some(folder) = outcome.imported_folder {
                state.hub.adopt_imported_draft_folder(folder);
            }
            let view = document_view(&document, false);
            // Use the existing product notification projection, including tombstones.
            let mut notification = view.clone();
            notification["deleted"] = json!(document.deleted);
            state.hub.announce_draft(&owner, notification);
            Ok(success(
                json!({"status":"committed","document":view,"deleted":document.deleted}),
            ))
        }
        DraftResult::Conflict(current) => Ok(
            json!({"state":"error","error":{"code":"revision_conflict"},"current":current.as_ref().map(|d|document_view(d,false))}),
        ),
        DraftResult::Invalid(message) => {
            Ok(json!({"state":"error","error":{"code":"invalid_mutation","message":message}}))
        }
        DraftResult::Purged { id, revision } => Ok(
            json!({"state":"error","error":{"code":"purged","message":"This draft was permanently deleted"},"id":id,"revision":revision}),
        ),
    }
}

fn receipt_input(args: Value, operation: Option<&str>) -> Result<ReceiptInput, ActionError> {
    if operation.is_some() {
        return Err(ActionError::argument(
            "cowboy_receipt takes domain and operation inside arguments, not a separate operation ID",
        ));
    }
    let input: ReceiptInput = serde_json::from_value(args).map_err(ActionError::from)?;
    if !super::manifest::validate_operation_id(&input.operation) {
        return Err(ActionError::argument(
            "operation must be the original ID (1–128 letters, digits, dots, underscores or hyphens)",
        ));
    }
    if !super::manifest::validate_receipt_domain(&input.domain) {
        return Err(ActionError::argument(
            "domain must be a lowercase receipt domain (1–64 bytes, starting with a letter); discover domains in help:actions",
        ));
    }
    Ok(input)
}

async fn receipt(
    state: &Arc<AppState>,
    meta: &SessionMeta,
    ledger: &Ledger,
    args: Value,
    operation: Option<&str>,
) -> Result<Value, ActionError> {
    let input = receipt_input(args, operation)?;
    match input.domain.as_str() {
        "superagent" => {
            let owner = meta.owner_user_id.as_deref().ok_or("permission_denied")?;
            let id = format!(
                "sa-request-{}",
                crate::superagent::patterns::digest(input.operation.as_bytes())
            );
            let receipt = state
                .store
                .as_ref()
                .ok_or("unavailable")?
                .agent_operation_receipt(owner, &meta.id, &id)
                .await
                .map_err(|_| "unavailable")?;
            Ok(success(
                receipt.flatten().unwrap_or(json!({"status":"unknown"})),
            ))
        }
        "control" => Ok(success(
            super::control::receipt(state, meta, &input.operation).await?,
        )),
        "swarm" => {
            let receipt = super::super::swarms::receipt(state, &meta.id, &input.operation)
                .await
                .map_err(|_| "unavailable")?;
            Ok(success(receipt.unwrap_or(json!({"status":"unknown"}))))
        }
        "logins" | "promotions" => {
            super::account_actions::login_receipt(state, meta, &input.domain, &input.operation)
                .await
                .map_err(Into::into)
        }
        "accounts" => {
            let owner = account_owner(state, meta).await?;
            let receipt = state
                .store
                .as_ref()
                .ok_or("unavailable")?
                .provider_account_receipt(&owner, &document_operation(&meta.id, &input.operation))
                .await
                .map_err(|_| "unavailable")?;
            Ok(success(match receipt {
                Some(receipt) => super::super::provider_accounts::receipt_value(&receipt),
                None => json!({"status":"unknown"}),
            }))
        }
        "preferences" => {
            let owner = preference_owner(state, meta).await?;
            let receipt = state
                .store
                .as_ref()
                .ok_or("unavailable")?
                .preference_receipt(&owner, &document_operation(&meta.id, &input.operation))
                .await
                .map_err(|_| "unavailable")?;
            Ok(success(crate::superagent::settings_discovery(
                match receipt {
                    Some(prefs) => json!({"status":"committed","preferences":prefs}),
                    None if state.hub.review_default_receipt(&review_operation(
                        &owner,
                        &meta.id,
                        &input.operation,
                    )) =>
                    {
                        json!({"status":"accepted","scope":crate::review_directory::SCOPE,"durable_receipt":false})
                    }
                    None => json!({"status":"unknown"}),
                },
            )))
        }
        "calls" => {
            let record = ledger
                .observe(&input.operation)
                .await
                .map_err(|_| "unavailable")?;
            let record = match record {
                Some(record) => Some(record),
                None => ledger
                    .inspect(&input.operation)
                    .await
                    .map_err(|_| "unavailable")?,
            };
            match record {
                Some(record) => Ok(call_result(
                    super::super::managed_calls::dispatch_calls(
                        state,
                        meta,
                        ledger,
                        Action::Inspect {
                            call_id: record.call_id,
                        },
                    )
                    .await,
                )),
                None => Ok(success(json!({"status":"unknown"}))),
            }
        }
        "commands" => super::command_actions::receipt(state, meta, &input.operation)
            .await
            .map_err(Into::into),
        "automations" => super::automation_actions::receipt(state, meta, &input.operation)
            .await
            .map_err(Into::into),
        "docs" => super::docs::receipt(state, meta, &input.operation).await,
        "widgets" => super::widgets::receipt(state, meta, &input.operation)
            .await
            .map_err(Into::into),
        "documents" => {
            let owner = document_owner(&state.hub, state.store.as_ref(), meta).await?;
            let id = state
                .store
                .as_ref()
                .ok_or("unavailable")?
                .draft_operation_document(&owner, &document_operation(&meta.id, &input.operation))
                .await
                .map_err(|error| library_error(&error, "unavailable"))?;
            Ok(success(match id {
                Some(id) => json!({"status":"committed","document_id":id}),
                None => json!({"status":"unknown"}),
            }))
        }
        _ => Err(ActionError::argument(
            "unknown receipt domain; discover receipt domains in help:actions",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retired_orchestration_child_cannot_mutate_even_with_a_permissive_saved_policy() {
        use crate::server::capability_exposure::test_support::register;
        let hub = crate::core::Hub::new();
        let meta = register(&hub, "legacy", "antigravity", true);
        let identity = json!({"workflow_id":"w","parent_session_id":"p","agent_id":"a"});
        let mut policy = identity.clone();
        policy["type_name"] = json!("self");
        policy["enable_write_tools"] = json!(true);
        policy["enable_mcp_tools"] = json!(true);
        hub.set_setting("session_workflow_agent_identity:legacy".into(), identity);
        hub.set_setting("session_workflow_agent_policy:legacy".into(), policy);
        hub.restore_workflow_agent_identities();
        let child = hub.session_info(&meta.id).unwrap().meta;
        for action in [
            "sessions.create",
            "commands.start",
            "swarm.post",
            "code.post_edit",
            "receipts.get",
            "workflows.agent_finish",
        ] {
            assert_eq!(
                check_orchestrated_child_action(&child, action, &json!({"domain":"swarm"})),
                Err("workflow_agent_mutation_forbidden")
            );
        }
    }

    #[tokio::test]
    async fn sol_delegation_preference_scope_refuses_agents_in_both_writers() {
        use crate::server::capability_exposure::test_support::{Fixture, OWNER_ID};
        let fixture = Fixture::new(Arc::new(super::super::Bridge)).await;
        let state = &fixture.state;
        let meta = fixture.add("parent", "claude-code", false).await;
        let input = json!({
            "scope":"delegation","expected_revision":0,
            "changes":{"prefer_sol_for_new_sessions":true},
        });
        assert_eq!(
            preference_update(state, &meta, input.clone(), "agent-default")
                .await
                .map_err(|error| error.code),
            Err("owner_only_preference")
        );
        let change = serde_json::from_value(input).unwrap();
        assert_eq!(
            crate::server::preferences::update_value(
                state,
                OWNER_ID,
                "agent-default",
                &change,
                Some(&meta)
            )
            .await,
            Err("owner_only_preference")
        );
        let result = crate::server::preferences::read_value(state, OWNER_ID, "delegation")
            .await
            .unwrap();
        assert_eq!(
            result["preferences"]["values"],
            json!({"prefer_sol_for_new_sessions":false,"retired":true})
        );
        assert_eq!(result["preferences"]["revision"], 0);
        assert!(
            state
                .store
                .as_ref()
                .unwrap()
                .preference_receipt(OWNER_ID, "agent-default")
                .await
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn review_instructions_calibrate_fresh_and_fence_followups() {
        let instruction = |action, args| {
            let Action::Start { request, .. } = call_action(action, args, "op").unwrap() else {
                panic!()
            };
            request.instruction
        };
        let fresh = instruction("review.start", json!({"focus":"concrete scope"}));
        assert!(fresh.ends_with(REVIEW_CALIBRATION));
        assert!(fresh.contains("concrete scope"));
        assert!(fresh.contains("zero findings") && fresh.contains("same root cause"));
        let scoped = instruction(
            "calls.start",
            json!({"purpose":"design_review","focus":"design scope"}),
        );
        assert!(scoped.ends_with(REVIEW_CALIBRATION));
        for purpose in ["review", "design_review"] {
            let followup = instruction(
                "calls.start",
                json!({"purpose":purpose,"child_session_id":"child","instruction":"verify fixes"}),
            );
            assert_eq!(followup, format!("verify fixes{REVIEW_FOLLOWUP_FENCE}"));
            assert!(!followup.contains("Review finding calibration"));
        }
        assert_eq!(
            instruction(
                "calls.start",
                json!({"purpose":"analysis","child_session_id":"child","instruction":"follow up"})
            ),
            "follow up"
        );
        assert!(
            call_action(
                "calls.start",
                json!({"purpose":"review","child_session_id":"child","instruction":" "}),
                "op"
            )
            .is_err()
        );
    }

    #[test]
    fn calibration_does_not_change_existing_review_replay_or_hide_changed_input() {
        let original = crate::managed_calls::review_instruction(false, "check", None);
        let policy = CallBuildPolicy {
            replayed_instruction: Some(original.clone()),
            ..Default::default()
        };
        let action = |focus| {
            call_action_with_policy("review.start", json!({"focus":focus}), "op", &policy).unwrap()
        };
        let Action::Start { request, .. } = action("check") else {
            panic!()
        };
        assert_eq!(request.instruction, original);
        let Action::Start { request, .. } = action("changed") else {
            panic!()
        };
        assert!(request.instruction.ends_with(REVIEW_CALIBRATION));
        assert!(request.instruction.contains("changed"));
    }

    #[tokio::test]
    async fn skills_scope_refuses_agents_at_both_write_layers() {
        use crate::server::capability_exposure::test_support::{Fixture, OWNER_ID};
        let fixture = Fixture::new(Arc::new(super::super::Bridge)).await;
        let state = &fixture.state;
        let meta = fixture.add("parent", "claude-code", false).await;
        let input = json!({"scope":"skills","expected_revision":0,"changes":{"review":null}});
        assert_eq!(
            preference_update(state, &meta, input.clone(), "agent-skills")
                .await
                .map_err(|error| error.code),
            Err("owner_only_preference")
        );
        assert_eq!(
            crate::server::preferences::update_value(
                state,
                OWNER_ID,
                "agent-skills",
                &serde_json::from_value(input).unwrap(),
                Some(&meta)
            )
            .await,
            Err("owner_only_preference")
        );
        assert_eq!(
            crate::server::cowboy_skills::read_owner(state, OWNER_ID)
                .await
                .unwrap()
                .revision,
            0
        );
    }

    #[test]
    fn a_refused_call_keeps_the_schema_the_gateway_requires() {
        let refused = call_result(
            json!({"schema":1,"state":"error","error":{"code":"capability_disabled","admission":"not_submitted"}}),
        );
        assert_eq!(refused["schema"], 1);
        assert_eq!(refused["error"]["code"], "capability_disabled");
        assert_eq!(refused["error"]["admission"], "not_submitted");
        let started = call_result(json!({"schema":1,"state":"queued","call_id":"c"}));
        assert_eq!(started["schema"], 1);
        assert_eq!(started["value"]["call_id"], "c");
    }

    #[test]
    fn attachment_replacement_requires_an_explicit_list() {
        let mut input = json!({"document_id":"doc","expected_revision":1,
            "change":{"type":"write","body":"edited"}});
        assert!(document_input(input.clone()).is_err());
        input["change"]["attachments"] = json!([]);
        assert!(document_input(input).is_ok());
        assert!(
            document_input(json!({"document_id":"doc","expected_revision":1,
            "change":{"type":"write_text","body":"edited"}}))
            .is_ok()
        );
    }

    #[tokio::test]
    async fn document_permission_uses_current_account_role_and_parent_ownership() {
        use crate::admin::{AdminRole, PERMISSIONS_SETTING, PermissionPolicy};
        use crate::core::{Hub, SessionOrigin, SessionRegistration};
        let root = tempfile::tempdir().unwrap();
        let store = crate::store::Store::connect("sqlite::memory:", root.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let user = crate::store::ProductUser {
            id: "0123456789abcdef0123456789abcdef".into(),
            username: "writer".into(),
            password_algo: "fixture".into(),
            password_hash: "unused".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
            disabled_at_ms: None,
        };
        store.insert_user(&user).await.unwrap();
        let hub = Hub::new();
        hub.create_session(SessionRegistration {
            id: "parent".into(),
            provider: "codex".into(),
            provider_version: String::new(),
            provider_generation_digest: String::new(),
            provider_account_id: crate::provider_account::ProviderAccountId::default(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: "machine".into(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: None,
            cwd: "/tasks/project".into(),
            title: String::new(),
            origin: SessionOrigin::Web,
            system: false,
            owner_user_id: Some(user.id.clone()),
            owner_username: Some(user.username.clone()),
        });
        let mut meta = hub.session_info("parent").unwrap().meta;
        assert_eq!(read_parent(&hub, Some(&store), &meta).await, Ok(()));
        // Every active product account may arrange its own display, even a viewer.
        assert_eq!(
            active_preference_owner(&hub, Some(&store), &meta)
                .await
                .unwrap(),
            user.id
        );
        assert_eq!(
            document_owner(&hub, Some(&store), &meta).await,
            Err("permission_denied")
        );
        let mut policy = PermissionPolicy::default();
        policy.upsert_grant(&user.username, AdminRole::Operator);
        hub.set_setting(
            PERMISSIONS_SETTING.into(),
            serde_json::to_value(&policy).unwrap(),
        );
        assert_eq!(
            document_owner(&hub, Some(&store), &meta).await.unwrap(),
            user.id
        );
        store.set_user_disabled_at(&user.id, Some(2)).await.unwrap();
        assert_eq!(
            read_parent(&hub, Some(&store), &meta).await,
            Err("permission_denied")
        );
        assert_eq!(
            active_preference_owner(&hub, Some(&store), &meta).await,
            Err("permission_denied")
        );
        assert_eq!(
            document_owner(&hub, Some(&store), &meta).await,
            Err("permission_denied")
        );
        store.set_user_disabled_at(&user.id, None).await.unwrap();
        hub.set_closing("parent", true);
        assert_eq!(
            read_parent(&hub, Some(&store), &meta).await,
            Err("permission_denied")
        );
        hub.set_closing("parent", false);
        assert_eq!(read_parent(&hub, Some(&store), &meta).await, Ok(()));
        meta.id = "other-parent".into();
        assert_eq!(
            active_preference_owner(&hub, Some(&store), &meta).await,
            Err("permission_denied")
        );
        assert_eq!(
            document_owner(&hub, Some(&store), &meta).await,
            Err("permission_denied")
        );
        meta.id = "parent".into();
        meta.owner_user_id = Some("other-owner".into());
        assert_eq!(
            active_preference_owner(&hub, Some(&store), &meta).await,
            Err("permission_denied")
        );
        assert_eq!(
            document_owner(&hub, Some(&store), &meta).await,
            Err("permission_denied")
        );
        meta.owner_user_id = None;
        assert_eq!(
            read_parent(&hub, Some(&store), &meta).await,
            Err("permission_denied")
        );
        assert_eq!(
            document_owner(&hub, Some(&store), &meta).await,
            Err("permission_denied")
        );
    }
    #[test]
    fn call_inputs_never_supply_authority_or_change_read_only_profile() {
        for args in [
            json!({"instruction":"inspect","parent":"victim"}),
            json!({"instruction":"inspect","access":"write"}),
            json!({"focus":"inspect","purpose":"analysis"}),
        ] {
            assert!(call_action("review.start", args, "op").is_err());
        }
        let Action::Start {
            request, wait_ms, ..
        } = call_action(
            "review.start",
            json!({"focus":"check ownership","root":"/tasks/example","title":"Ownership review","reason":"Ample model quota"}),
            "op",
        )
        .unwrap()
        else {
            panic!()
        };
        assert_eq!(wait_ms, 0);
        assert_eq!(request.request_id, "op");
        assert!(request.instruction.contains("check ownership"));
        assert_eq!(request.labels["title"], "Ownership review");
        assert_eq!(request.labels["selection_reason"], "Ample model quota");
        assert!(!request.labels.contains_key("notify"));
        assert!(request.output.is_text());
        // An Antigravity review carries the checked review schema unscoped too,
        // including when Antigravity is opted into Auto/default in Tools.
        for (args, allow_auto) in [
            (
                json!({"focus":"check","provider":"antigravity","root":"/tasks/example"}),
                false,
            ),
            (json!({"focus":"check","root":"/tasks/example"}), true),
        ] {
            let Action::Start { request, .. } = call_action_with_policy(
                "review.start",
                args,
                "op",
                &CallBuildPolicy {
                    allow_antigravity_auto: allow_auto,
                    ..Default::default()
                },
            )
            .unwrap() else {
                panic!()
            };
            assert!(matches!(
                &request.output,
                crate::managed_calls::OutputFormat::JsonSchema { schema }
                    if *schema == crate::managed_calls::review::output_schema()
            ));
        }
        // Continuing an Antigravity review or design_review via calls.start
        // attaches the checked review schema; analysis continuation stays text.
        for purpose in ["review", "design_review"] {
            let Action::Start { request, .. } = call_action_with_policy(
                "calls.start",
                json!({"purpose":purpose,"child_session_id":"child-agy","instruction":"verify fixes","risk":"routine"}),
                "op-cont",
                &CallBuildPolicy {
                    continued_antigravity: true,
                    ..Default::default()
                },
            )
            .unwrap() else {
                panic!()
            };
            assert!(matches!(
                &request.output,
                crate::managed_calls::OutputFormat::JsonSchema { schema }
                    if *schema == crate::managed_calls::review::output_schema()
            ));
        }
        let Action::Start {
            request: cont_analysis,
            ..
        } = call_action_with_policy(
            "calls.start",
            json!({"purpose":"analysis","child_session_id":"child-agy","instruction":"follow up"}),
            "op-cont-a",
            &CallBuildPolicy {
                continued_antigravity: true,
                ..Default::default()
            },
        )
        .unwrap()
        else {
            panic!()
        };
        assert!(cont_analysis.output.is_text());
        // Replay of an unbound Auto review.start preserves the accepted output
        // format across Tools toggles while keeping digest checks on all other inputs.
        let Action::Start {
            request: first_off, ..
        } = call_action_with_policy(
            "review.start",
            json!({"focus":"check","root":"/tasks/example"}),
            "op-replay",
            &CallBuildPolicy {
                allow_antigravity_auto: false,
                ..Default::default()
            },
        )
        .unwrap()
        else {
            panic!()
        };
        let Action::Start {
            request: replay_after_toggle,
            ..
        } = call_action_with_policy(
            "review.start",
            json!({"focus":"check","root":"/tasks/example"}),
            "op-replay",
            &CallBuildPolicy {
                allow_antigravity_auto: true,
                replayed_output: Some(first_off.output.clone()),
                ..Default::default()
            },
        )
        .unwrap()
        else {
            panic!()
        };
        assert_eq!(first_off.digest(), replay_after_toggle.digest());
        let Action::Start {
            request: mutated_replay,
            ..
        } = call_action_with_policy(
            "review.start",
            json!({"focus":"changed focus","root":"/tasks/example"}),
            "op-replay",
            &CallBuildPolicy {
                allow_antigravity_auto: true,
                replayed_output: Some(first_off.output.clone()),
                ..Default::default()
            },
        )
        .unwrap()
        else {
            panic!()
        };
        assert_ne!(first_off.digest(), mutated_replay.digest());
        // Explicit `task: null, base: null` is an unbound Auto review and stays
        // eligible for output pinning on replay across Tools toggles.
        let nullable_args =
            json!({"focus":"check","root":"/tasks/example","task":null,"base":null});
        let nullable_input = parse_call_input(nullable_args.clone()).unwrap();
        assert!(is_unbound_auto_review("review.start", &nullable_input));
        let Action::Start {
            request: nullable_first,
            ..
        } = call_action_with_policy(
            "review.start",
            nullable_args.clone(),
            "op-replay-null",
            &CallBuildPolicy {
                allow_antigravity_auto: false,
                ..Default::default()
            },
        )
        .unwrap()
        else {
            panic!()
        };
        let Action::Start {
            request: nullable_replay,
            ..
        } = call_action_with_policy(
            "review.start",
            nullable_args,
            "op-replay-null",
            &CallBuildPolicy {
                allow_antigravity_auto: true,
                replayed_output: Some(nullable_first.output.clone()),
                ..Default::default()
            },
        )
        .unwrap()
        else {
            panic!()
        };
        assert_eq!(nullable_first.digest(), nullable_replay.digest());
        // Explicit non-Antigravity provider stays text even when Antigravity is opted into Auto.
        let Action::Start { request, .. } = call_action_with_policy(
            "review.start",
            json!({"focus":"check","provider":"codex","root":"/tasks/example"}),
            "op",
            &CallBuildPolicy {
                allow_antigravity_auto: true,
                ..Default::default()
            },
        )
        .unwrap() else {
            panic!()
        };
        assert!(request.output.is_text());
        let Action::Start { request, .. } = call_action(
            "calls.start",
            json!({"instruction":"inspect","notify":true}),
            "op",
        )
        .unwrap() else {
            panic!()
        };
        assert_eq!(request.labels["notify"], "parent");
        assert!(matches!(
            request.access,
            crate::managed_calls::Access::ReadOnly
        ));
    }
    #[test]
    fn a_context_ask_is_a_sessions_only_analysis_call() {
        let Action::Start { request, .. } = call_action(
            "calls.start",
            json!({"instruction":"what did we decide?","sessions":[{"session_id":"sess-1","before":90}],"provider":"codex","preset":"luna-6-max"}),
            "op",
        )
        .unwrap() else {
            panic!("not a start");
        };
        assert_eq!(request.purpose, crate::managed_calls::Purpose::Analysis);
        assert_eq!(request.context.sessions[0].before, Some(90));
        assert!(request.prompt().contains("history/sess-1.txt"));
        let sessions = json!([{"session_id":"sess-1"}]);
        for args in [
            json!({"instruction":"x","sessions":sessions,"files":["a.md"]}),
            json!({"instruction":"x","sessions":sessions,"root":"/srv/x"}),
            json!({"instruction":"x","sessions":sessions,"purpose":"review"}),
            json!({"instruction":"x","sessions":sessions,"child_session_id":"c-1"}),
            json!({"focus":"x","sessions":sessions}),
        ] {
            let action = if args.get("focus").is_some() {
                "review.start"
            } else {
                "calls.start"
            };
            let refusal = call_action(action, args, "op").unwrap_err();
            assert!(
                refusal.message.contains("recorded history only"),
                "{}",
                refusal.message
            );
        }
        let bounds = call_action(
            "calls.start",
            json!({"instruction":"x","sessions":[{"session_id":"s","after":5,"before":5}]}),
            "op",
        )
        .unwrap_err();
        assert!(
            bounds.message.contains("after < before"),
            "{}",
            bounds.message
        );
    }

    #[test]
    fn call_refusals_name_the_rule_without_echoing_input() {
        let message =
            |action: &str, args: Value| call_action(action, args, "op").unwrap_err().message;
        let root = "/srv/private/source";
        let short = message(
            "review.start",
            json!({"root":root,"base":"1ef0ea6f","task":"t"}),
        );
        assert!(
            short.contains("full 40- or 64-hex") && short.contains("git rev-parse"),
            "{short}"
        );
        let continued = message(
            "calls.start",
            json!({"instruction":"x","child_session_id":"child-1","preset":"astra-max"}),
        );
        assert!(
            continued.contains("keeps the child's preset"),
            "{continued}"
        );
        let task = message(
            "review.start",
            json!({"root":root,"base":"a".repeat(40),"task":"Review commits a..HEAD in apps/x"}),
        );
        assert!(task.contains("task must be a short id"), "{task}");
        assert!(message("review.start", json!({"root":root,"task":"t"})).contains("needs base"));
        let many: Vec<String> = (0..33).map(|n| format!("f{n}.md")).collect();
        assert!(message("review.start", json!({"root":root,"files":many})).contains("at most 32"));
        assert!(
            message("review.start", json!({"root":root,"files":["a.md","a.md"]}))
                .contains("same path twice")
        );
        assert!(message("review.start", json!({"root":"/srv/x/"})).contains("trailing /"));
        let absolute = message(
            "review.start",
            json!({"root":root,"files":["/srv/private/source/design.md"]}),
        );
        assert!(absolute.contains("relative to root"), "{absolute}");
        assert!(message("calls.start", json!({"title":"x"})).contains("needs instruction"));
        assert!(
            message("calls.start", json!({"instruction":"x","base":"a"})).contains("review.start")
        );
        let unknown = message("calls.start", json!({"instruction":"secret","nope":1}));
        assert!(
            unknown.contains("help") && !unknown.contains("nope"),
            "{unknown}"
        );
        let refusal = call_action(
            "calls.start",
            json!({"instruction":"x","capability":"video"}),
            "op",
        )
        .unwrap_err();
        assert_eq!(refusal.code, "unsupported_capability");
        let context = call_action(
            "calls.start",
            json!({"instruction":"x","root":"/","files":[]}),
            "op",
        )
        .unwrap_err();
        assert_eq!(context.code, "invalid_argument");
        assert!(context.message.contains("absolute normalized directory"));
        for value in [short, task, absolute, unknown, context.message] {
            assert!(!value.contains(root) && !value.contains("secret"));
        }
    }

    #[test]
    fn display_labels_fold_to_one_bounded_line() {
        assert_eq!(
            display_label("Review\n  the fix\t now"),
            "Review the fix now"
        );
        let long = display_label(&"é".repeat(300));
        assert!(long.len() <= 256 && long.ends_with('…'), "{}", long.len());
        let Action::Start { request, .. } = call_action(
            "review.start",
            json!({"title":"x".repeat(400),"reason":"a\nb"}),
            "op",
        )
        .unwrap() else {
            panic!("expected start");
        };
        assert!(request.labels["title"].len() <= 256);
        assert_eq!(request.labels["selection_reason"], "a b");
    }

    #[test]
    fn document_operation_identity_is_parent_scoped_and_stable() {
        assert_eq!(
            document_operation("a", "one"),
            document_operation("a", "one")
        );
        assert_ne!(
            document_operation("a", "one"),
            document_operation("b", "one")
        );
        assert_ne!(
            document_operation("a", "one"),
            document_operation("a", "two")
        );
    }

    #[test]
    fn legacy_review_replay_does_not_add_class_label() {
        let policy = CallBuildPolicy {
            replayed_without_class: true,
            ..Default::default()
        };
        let Action::Start { request, .. } = call_action_with_policy(
            "review.start",
            json!({"risk":"high","reason":"concrete"}),
            "op",
            &policy,
        )
        .unwrap() else {
            panic!()
        };
        assert_eq!(request.labels["review_risk"], "high");
        assert!(!request.labels.contains_key("review_class"));
    }

    #[test]
    fn routing_metadata_is_validated_and_preserves_legacy_risk() {
        for args in [
            json!({"risk":"critical","reason":"concrete"}),
            json!({"risk":"critical","category":"blast_radius","reason":" "}),
            json!({"role":"unknown"}),
            json!({"paths":["/absolute"]}),
            json!({"paths":["dir/../file"]}),
        ] {
            assert!(call_action("review.start", args, "op").is_err());
        }
        for (risk, category, legacy, class) in [
            ("elevated", None, "routine", "elevated"),
            ("high", None, "high", "elevated"),
            ("high", Some("blast_radius"), "high", "critical"),
            ("critical", Some("blast_radius"), "high", "critical"),
        ] {
            let Action::Start { request, .. } = call_action("review.start",
                json!({"risk":risk,"category":category,"reason":"concrete","role":"reviewer","paths":["src/lib.rs"],"traits":["rust","durability"],"escalated_from":"call-1","escalation_trigger":"blocked"}),
                "op").unwrap() else { panic!() };
            assert_eq!(request.labels["review_risk"], legacy);
            assert_eq!(request.labels["review_class"], class);
            assert_eq!(request.labels["route_role"], "reviewer");
            assert_eq!(request.labels["route_traits"], "rust,durability");
            assert_eq!(request.routing.unwrap().paths, ["src/lib.rs"]);
        }
    }

    #[test]
    fn review_risk_is_a_closed_review_only_label() {
        let Action::Start { request, .. } =
            call_action("review.start", json!({"risk":"high"}), "op").unwrap()
        else {
            panic!("expected start");
        };
        assert_eq!(request.labels[crate::managed_calls::review::RISK], "high");
        assert!(call_action("review.start", json!({"risk":"urgent"}), "op").is_err());
        assert!(
            call_action(
                "calls.start",
                json!({"instruction":"x","risk":"high"}),
                "op"
            )
            .is_err()
        );
        // A continued review round declares its own tier.
        let Action::Start { request, .. } = call_action(
            "calls.start",
            json!({"instruction":"Confirm the fixes","purpose":"review","child_session_id":"sess-1","risk":"routine"}),
            "op",
        )
        .unwrap() else {
            panic!("expected start");
        };
        assert_eq!(
            request.labels[crate::managed_calls::review::RISK],
            "routine"
        );
    }

    #[test]
    fn review_reuse_needs_an_explicit_task_root_and_immutable_base() {
        for args in [
            json!({"task":"task"}),
            json!({"base":"a".repeat(40)}),
            json!({"task":"task","base":"main","root":"/tasks/project"}),
            json!({"task":"task","base":"a".repeat(40)}),
        ] {
            assert!(call_action("review.start", args, "op").is_err());
        }
        // An unbound review never reuses a conversation, so fresh is already true.
        let Action::Start { request, .. } =
            call_action("review.start", json!({"fresh":true,"design":true}), "op").unwrap()
        else {
            panic!("expected start");
        };
        assert!(
            !request
                .labels
                .contains_key(crate::managed_calls::review::REUSE)
        );
        let args = json!({"task":"task","base":"a".repeat(40),"root":"/tasks/project"});
        assert!(call_action("calls.start", args.clone(), "op").is_err());
        let Action::Start { request, .. } = call_action("review.start", args, "op").unwrap() else {
            panic!("expected start");
        };
        assert_eq!(request.labels[crate::managed_calls::review::REUSE], "true");
        assert!(!request.output.is_text());
        assert!(request.prompt().contains(&"a".repeat(40)));
    }

    #[test]
    fn review_start_rejects_child_session_id_with_continuation_and_reuse_guidance() {
        let err =
            call_action("review.start", json!({"child_session_id": "sess-1"}), "op").unwrap_err();
        assert_eq!(err.code, "invalid_argument");
        assert!(err.message.contains("calls.start"), "{}", err.message);
        assert!(err.message.contains("design_review"), "{}", err.message);
        assert!(
            err.message.contains("task, base and root"),
            "{}",
            err.message
        );
    }

    #[test]
    fn calls_start_with_review_scope_builds_the_review_start_request() {
        let same = |review: Value, call: Value| {
            let review = call_action("review.start", review, "op").unwrap();
            let call = call_action("calls.start", call, "op").unwrap();
            assert_eq!(
                serde_json::to_value(&review).unwrap(),
                serde_json::to_value(&call).unwrap()
            );
        };
        for (purpose, design) in [("review", false), ("design_review", true)] {
            let shared = json!({"focus":"check the parser","task":"t1","base":"b".repeat(40),
                "root":"/tasks/project","files":["src/lib.rs"],"risk":"high",
                "reason":"parser safety","notify":true,"title":"Parser","fresh":true});
            let mut review = shared.clone();
            review["design"] = json!(design);
            let mut call = shared;
            call["purpose"] = json!(purpose);
            same(review, call);
        }
        same(
            json!({"focus":"look"}),
            json!({"purpose":"review","focus":"look"}),
        );
        for (args, needle) in [
            (
                json!({"purpose":"review","focus":"x","instruction":"y"}),
                "not both",
            ),
            (
                json!({"purpose":"review","focus":"x","design":true}),
                "design belongs to review.start",
            ),
            (
                json!({"purpose":"review","focus":"x","child_session_id":"sess-1"}),
                "fresh review",
            ),
            (
                json!({"purpose":"analysis","focus":"x"}),
                "need purpose review",
            ),
        ] {
            let err = call_action("calls.start", args, "op").unwrap_err();
            assert!(err.message.contains(needle), "{}", err.message);
        }
        // A plain review continuation keeps its instruction form.
        assert!(
            call_action(
                "calls.start",
                json!({"purpose":"review","instruction":"again","child_session_id":"sess-1"}),
                "op"
            )
            .is_ok()
        );
    }

    #[test]
    fn call_input_accepts_optional_ask_flag_and_defaults_false() {
        let default_input = parse_call_input(json!({"focus": "check"})).unwrap();
        assert!(!default_input.ask);
        let asked_review = parse_call_input(json!({
            "focus": "check",
            "risk": "high",
            "provider": "codex",
            "preset": "astra-max",
            "ask": true,
            "notify": true,
        }))
        .unwrap();
        assert!(asked_review.ask);
        assert!(
            call_action(
                "review.start",
                json!({"focus":"check","risk":"high","provider":"codex","preset":"astra-max","ask":true,"notify":true}),
                "op-ask-review"
            )
            .is_ok()
        );
        assert!(
            call_action(
                "calls.start",
                json!({"instruction":"analyze","provider":"codex","preset":"astra-max","ask":true,"notify":true}),
                "op-ask-call"
            )
            .is_ok()
        );
        assert!(parse_call_input(json!({"focus": "check", "ask": "yes"})).is_err());
    }
}
