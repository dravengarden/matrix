//! Migrated from agent_api/actions and managed_calls at 444e09200a.
//! Keep parsing separate from account selection and admission.
use crate::host::mcp::sessions::recorded::{self, Scope};
use crate::join::calls::{managed::Start, rounds::Context};
use serde::Deserialize;
use serde_json::{Value, json};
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
    sessions: Vec<Scope>,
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
    fn routing(&self) -> RoutingMetadata {
        RoutingMetadata {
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
pub struct CallRefusal {
    code: &'static str,
    message: std::borrow::Cow<'static, str>,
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

pub(in crate::host::mcp) const CALL_INPUT_KEYS: &[&str] = &[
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
    pub fn value(&self) -> Value {
        json!({"schema":1,"state":"error","error":{"code":self.code,"message":self.message}})
    }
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

const CONTEXT_FAULT: &str = "image calls take up to 4 files, and image.edit needs files or child_session_id; a base-bound review needs root; sessions takes up to 8 distinct {session_id, after?, before?} with after < before";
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
    if root.is_some_and(|root| root == "/" || !absolute_root(root)) {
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
) -> Result<String, CallRefusal> {
    let mut instruction = if review {
        review_instruction(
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
    if !instruction.trim().is_empty() {
        instruction.push_str(calibration);
    }
    Ok(instruction)
}
pub(in crate::host::mcp) fn review_instruction(
    design: bool,
    focus: &str,
    base: Option<&str>,
) -> String {
    let task = if base.is_some() && design {
        "Review the changed design documents in the captured worktree for gaps, contradictions and risks."
    } else if base.is_some() {
        "Review the change in the captured worktree. Read surrounding code as needed."
    } else if design {
        "Review the design documents changed in this worktree for gaps, contradictions and risks."
    } else {
        "Review this worktree's change (uncommitted work and commits not yet on the default branch). Read surrounding code as needed."
    };
    let focus = focus.trim();
    let focus = if focus.is_empty() {
        String::new()
    } else {
        format!("\nFocus: {focus}")
    };
    let result = format!(
        "{task}{focus}\nReport actionable correctness, durability, access-setting, compatibility or contract defects, most severe first. Each finding needs path:line, condition, effect and a concrete fix. Be concise; omit praise, restated diff and style nits. Do not omit distinct serious findings to meet a count or length target. If blocked or incomplete, say so and identify the missing evidence."
    );
    match base {
        Some(base) => format!("{result}\n{}", input_contract(base)),
        None => format!(
            "{result} Only after completing the requested review with no findings, reply exactly: No findings."
        ),
    }
}

pub(in crate::host::mcp) fn absolute_root(value: &str) -> bool {
    value.starts_with('/')
        && value.len() <= 4096
        && !value.chars().any(char::is_control)
        && (value == "/"
            || value[1..]
                .split('/')
                .all(|part| !matches!(part, "" | "." | "..")))
}
pub fn relative_file(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 4096
        && !value.starts_with('/')
        && !value.contains(['\\', '\0', ':'])
        && !value.chars().any(char::is_control)
        && value
            .split('/')
            .all(|part| !matches!(part, "" | "." | ".."))
}
// Bounded opaque identifiers shared by independent wire contracts.
pub fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}
pub(in crate::host::mcp) struct RoutingMetadata {
    pub role: Option<String>,
    pub category: Option<String>,
    pub paths: Option<Vec<String>>,
    pub traits: Option<Vec<String>>,
    pub escalated_from: Option<String>,
    pub escalation_trigger: Option<String>,
}

pub(in crate::host::mcp) fn valid_paths(paths: &[String]) -> bool {
    paths.len() <= 64 && paths.iter().all(|path| relative_file(path))
}

fn role_valid(role: &str) -> bool {
    matches!(
        role,
        "reviewer"
            | "design-reviewer"
            | "analyst"
            | "context-asker"
            | "implementer"
            | "explorer"
            | "ui-designer"
    )
}

fn category_valid(category: &str) -> bool {
    matches!(
        category,
        "security_compromise" | "irreversible_destruction" | "blast_radius"
    )
}

fn trigger_valid(trigger: &str) -> bool {
    matches!(
        trigger,
        "verify_failed_repeat" | "blocked" | "review_conflict" | "low_confidence"
    )
}

fn traits_valid(traits: &[String]) -> bool {
    traits.len() <= 8
        && traits.join(",").len() <= 256
        && traits.iter().all(|value| {
            !value.is_empty()
                && value
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
        })
}

impl RoutingMetadata {
    pub fn validate(&self, risk: Option<&str>, reason: Option<&str>) -> Result<(), &'static str> {
        if self.role.as_deref().is_some_and(|v| !role_valid(v)) {
            return Err("invalid role");
        }
        if self.category.as_deref().is_some_and(|v| !category_valid(v)) {
            return Err("invalid category");
        }
        if self.paths.as_ref().is_some_and(|v| !valid_paths(v)) {
            return Err("invalid paths");
        }
        if self.traits.as_ref().is_some_and(|v| !traits_valid(v)) {
            return Err("invalid traits");
        }
        if self.escalated_from.as_deref().is_some_and(|v| !valid_id(v)) {
            return Err("invalid escalated_from");
        }
        if self
            .escalation_trigger
            .as_deref()
            .is_some_and(|v| !trigger_valid(v))
        {
            return Err("invalid escalation_trigger");
        }
        if risk.is_some_and(|v| !matches!(v, "routine" | "elevated" | "critical" | "high")) {
            return Err("invalid risk");
        }
        if risk == Some("critical")
            && (self.category.is_none() || reason.is_none_or(|v| v.trim().is_empty()))
        {
            return Err("critical risk requires category and non-empty reason");
        }
        Ok(())
    }
}
pub(in crate::host::mcp) const RISK: &str = "review_risk";

pub(in crate::host::mcp) const CLASS: &str = "review_class";
impl RoutingMetadata {
    fn labels(&self, risk: Option<&str>) -> std::collections::BTreeMap<&'static str, String> {
        let mut labels = std::collections::BTreeMap::new();
        for (key, value) in [
            ("route_role", &self.role),
            ("review_category", &self.category),
            ("escalated_from", &self.escalated_from),
            ("escalation_trigger", &self.escalation_trigger),
        ] {
            if let Some(value) = value {
                labels.insert(key, value.clone());
            }
        }
        if let Some(traits) = &self.traits {
            labels.insert("route_traits", traits.join(","));
        }
        if let Some(risk) = risk {
            let class = match risk {
                "high" if self.category.is_some() => "critical",
                "high" => "elevated",
                other => other,
            };
            labels.insert(CLASS, class.into());
            labels.insert(
                RISK,
                if matches!(risk, "high" | "critical") {
                    "high"
                } else {
                    "routine"
                }
                .into(),
            );
        }
        labels
    }
}
pub(crate) fn output_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "review_complete": {"type":"boolean"},
            "verdict": {"type":"string","enum":["approve","needs-attention","incomplete"]},
            "summary": {"type":"string"},
            "findings": {"type":"array","items":{
                "type":"object",
                "properties":{
                    "severity":{"type":"string","enum":["critical","high","medium","low"]},
                    "title":{"type":"string"},
                    "body":{"type":"string"},
                    "file":{"type":"string"},
                    "line_start":{"type":"integer"},
                    "line_end":{"type":"integer"}
                },
                "required":["severity","title","body","file","line_start","line_end"],
                "additionalProperties":false
            }}
        },
        "required":["review_complete","verdict","summary","findings"],
        "additionalProperties":false
    })
}
pub(in crate::host::mcp) fn valid_base(base: &str) -> bool {
    matches!(base.len(), 40 | 64) && base.bytes().all(|byte| byte.is_ascii_hexdigit())
}
pub(in crate::host::mcp) fn input_contract(base: &str) -> String {
    format!(
        "Review input contract: compare the current immutable snapshot against base commit {base}. First confirm that commit exists in the snapshot repository; if it does not, stop without reviewing and report review_complete=false and verdict=incomplete naming the missing base. Read files from the current snapshot, not the source checkout. All requirements and evidence must come from this request or the captured files; do not consult mutable external paths or branch refs. Return JSON matching the supplied output schema. Report review_complete=false and verdict=incomplete only when the base commit is missing, the snapshot has no change against it and no files were supplied, or you could not read the changed code. Anything else that is absent never makes the review incomplete — earlier review rounds or findings, call ids, documents or tools the request mentions but did not supply, or checks you cannot run: review what is present, set review_complete=true, name each gap in the summary and return every finding. A completed review may still have findings and verdict=needs-attention."
    )
}
/// A short, human label: the request's labels when it has any, else the
/// first line of its instruction.
fn about(labels: &std::collections::BTreeMap<&str, String>, instruction: &str) -> String {
    let text = if labels.is_empty() {
        let mut lines = instruction.lines().map(str::trim);
        lines
            .find(|line| !line.is_empty())
            .unwrap_or_default()
            .to_owned()
    } else {
        let pairs: Vec<_> = labels.iter().map(|(k, v)| format!("{k}={v}")).collect();
        pairs.join(" ")
    };
    let mut short: String = text.chars().take(120).collect();
    if short.len() < text.len() {
        short.push('…');
    }
    short
}
pub fn parse(action: &str, args: Value, operation: &str) -> Result<Start, CallRefusal> {
    let mut input = parse_call_input(args)?;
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
    if input.base.as_deref().is_some_and(|base| !valid_base(base)) {
        return Err(refuse(
            "base must be a full 40- or 64-hex commit id, not a short or symbolic ref; resolve it with `git rev-parse <ref>` and never pad a short id",
        ));
    }
    // The request contract reports root and file faults together; split the
    // common mistake of attaching absolute paths instead of root-relative ones.
    if input.files.iter().any(|file| !relative_file(file)) {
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
    if input.task.as_deref().is_some_and(|task| !valid_id(task)) {
        return Err(refuse(
            "task must be a short id (letters, digits, '-', '_' or '.', up to 128); put the description in focus",
        ));
    }
    let purpose = call_purpose(&input, review)?;
    let instruction = build_instruction(&mut input, review, &purpose)?;
    if input.capability.is_some() {
        return Err(CallRefusal {
            code: "unsupported_capability",
            message: "capability must be image.generate or image.edit".into(),
        });
    }
    // Bound the encoded Request (including escaped text and the review
    // suffix), not a character count or just the instruction.
    let mut labels = input.routing().labels(input.risk.as_deref());
    if input.risk.is_none() && matches!(purpose.as_str(), "review" | "design_review") {
        labels.insert(CLASS, "routine".into());
    }
    if let Some(v) = &input.title {
        labels.insert("title", display_label(v));
    }
    if let Some(v) = &input.reason {
        labels.insert("selection_reason", display_label(v));
    }
    if input.notify {
        labels.insert("notify", "parent".into());
    }
    let conversation = match &input.child_session_id {
        Some(child) => json!({"mode":"continue","child_session_id":child}),
        None => json!({"mode":"fresh"}),
    };
    let output = if input.provider == "antigravity" && purpose != "analysis" {
        json!({"format":"json_schema","schema":output_schema()})
    } else {
        json!({"format":"text"})
    };
    let mut document = json!({"schema":1,"request_id":operation,"purpose":purpose,"instruction":instruction,
      "context":{"scope":"current-worktree","files":input.files,"root":input.root,"sessions":input.sessions},
      "access":"read-only","conversation":conversation,"labels":labels,"output":output});
    if let Some(paths) = &input.paths {
        document["routing"] = json!({"paths":paths});
    }
    if serde_json::to_vec(&document).map_or(true, |v| v.len() > 256 * 1024) {
        return Err(refuse("request exceeds the size limit"));
    }
    if !valid_id(operation) || !matches!(purpose.as_str(), "analysis" | "review" | "design_review")
    {
        return Err(refuse("operation must be a valid id; check argument types"));
    }
    if instruction.trim().is_empty() || instruction.len() > 128 * 1024 || instruction.contains('\0')
    {
        return Err(refuse("instruction must be non-empty text up to 128 KiB"));
    }
    if input
        .child_session_id
        .as_deref()
        .is_some_and(|child| !valid_id(child))
    {
        return Err(refuse("child_session_id is not a valid session id"));
    }
    if !matches!(
        input.provider.as_str(),
        "auto" | "codex" | "antigravity" | "claude-code"
    ) || input
        .preset
        .as_deref()
        .is_some_and(|p| input.provider == "auto" || !valid_id(p))
    {
        return Err(refuse("provider or preset is not a valid id"));
    }
    if !recorded::valid(&input.sessions) {
        return Err(refuse(CONTEXT_FAULT));
    }
    let instruction = if input.sessions.is_empty() {
        instruction
    } else {
        recorded::prompt(&input.sessions, &instruction)
    };
    let risk = match input.risk.as_deref() {
        Some("high" | "critical") => Some("high".into()),
        Some(_) => Some("routine".into()),
        None => None,
    };
    let title = input
        .title
        .as_deref()
        .map(display_label)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| purpose.clone());
    let reason = input.reason.as_deref().map(display_label);
    let about = about(&labels, &instruction);
    Ok(Start {
        image: None,
        account: None,
        chosen: None,
        ask: input.ask,
        about,
        provider: input.provider,
        purpose,
        instruction,
        child: input.child_session_id,
        context: Context {
            files: input.files,
            root: input.root,
            task: input.task,
            base: input.base,
            fresh: input.fresh,
            sessions: input.sessions,
        },
        notify: input.notify,
        title,
        risk,
        reason,
        preset: input.preset,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn same_requests_as_main() {
        // Golden replies from 444e09200a's call_action_from_input, including
        // Request::parse + Action::Start::validate. Never derive these from next.
        let vectors: Vec<(String, Value, Value)> =
            serde_json::from_str(include_str!("contract.json")).unwrap();
        assert_eq!(vectors.len(), 22);
        for (action, args, expected) in vectors {
            let actual = match parse(&action, args.clone(), "op") {
                Ok(q) => json!([q.purpose, q.instruction]),
                Err(e) => e.value(),
            };
            assert_eq!(actual, expected, "{action} {args}");
        }
    }
    #[test]
    fn byte_limits() {
        let send = |s: String| parse("calls.start", json!({"instruction":s}), "op");
        assert!(send("é".repeat(65536)).is_ok());
        assert_eq!(
            send("é".repeat(65537)).unwrap_err().message,
            "instruction must be non-empty text up to 128 KiB"
        );
        assert_eq!(
            send("\n".repeat(131071) + "x").unwrap_err().message,
            "request exceeds the size limit"
        );
    }
}
