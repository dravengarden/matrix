//! The private gateway is the only source of caller identity.
//! Action spellings from the protocol at 68e580ad7ad79c634f211474a3e522253b27a265.
use super::{Config, machine::Machines};
use crate::{
    generated::*,
    http::Caller,
    join::{
        Joined,
        calls::{self, Limits},
    },
};
use anyhow::Result;
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Mode {
    List,
    Tasks,
    Reviews,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Policy {
    pub(super) mode: Mode,
    #[serde(default)]
    pub(super) limits: Limits,
}

pub(super) fn install(
    cfg: &Config,
    policy: Policy,
    machines: &std::sync::Arc<Machines>,
    root: &Joined,
) -> Result<()> {
    let max = Limits::default();
    let l = policy.limits;
    anyhow::ensure!(
        l.open <= max.open
            && l.children <= max.children
            && l.hourly <= max.hourly
            && l.total_hourly <= max.total_hourly,
        "call limits exceed policy"
    );
    for id in cfg.machines.keys() {
        let root = root.clone();
        let live = cfg.everyday.clone();
        let peers = std::sync::Arc::downgrade(machines);
        let docs = cfg.message_pins && cfg.file_view.contains(id) && policy.mode != Mode::List;
        let enabled = cfg.selection_review.contains(id);
        machines
            .link(id)
            .enable_calls(cfg.service_id.clone(), move |binding, action| {
                let root = root.clone();
                let peers = peers.clone();
                let policy = live.calls(policy);
                async move {
                    if enabled
                        && policy.mode == Mode::Reviews
                        && binding.launch.provider == "codex"
                        && !root.person_only_account("codex")
                    {
                        if action["kind"] == "agent_read"
                            && action["language"] == "js"
                            && action["code"] == r#"return await cowboy.api.help("review.start");"#
                        {
                            return ok(json!(SELECTION_HELP));
                        }
                        // The same line for an agent that asks more broadly.
                        if action["kind"] == "agent_read"
                            && action["code"].as_str().is_some_and(names_review)
                        {
                            let mut reply =
                                handle(&root, policy, binding, action, docs, peers).await;
                            if let Some(text) = reply["value"].as_str() {
                                reply["value"] = json!(format!("{text} {SELECTION_HELP}"));
                            }
                            return reply;
                        }
                        if action["kind"] == "agent_invoke" && action["action"] == "review.start" {
                            return selection(&root, policy, peers, binding, action).await;
                        }
                    }
                    handle(&root, policy, binding, action, docs, peers).await
                }
            })
            .map_err(|_| anyhow::anyhow!("call gateway unavailable"))?;
    }
    Ok(())
}

const SELECTION_HELP: &str = "On the active Review fork use matrix_execute with action review.start {files,focus?,task?,base?,root?,notify?,title?,provider?,risk?} and a stable operation, files:[selected path], focus and notify:true. Omit provider and risk. Copy task, base and root exactly when supplied. The service captures that file at the original checkout. After an uncertain reply check the receipt of the same operation.";

async fn selection(
    root: &Joined,
    policy: Policy,
    peers: std::sync::Weak<Machines>,
    binding: machine_link::Session,
    action: Value,
) -> Value {
    let Ok(Action::AgentInvoke {
        arguments,
        operation: Some(op),
        ..
    }) = serde_json::from_value(action)
    else {
        return no("invalid_argument");
    };
    let Some(worker) = binding.worker else {
        return no("worker_unavailable");
    };
    let capture = |machine, session, view| async move {
        peers
            .upgrade()
            .ok_or_else(|| anyhow::anyhow!("unavailable"))?
            .view(machine, session, view)
            .await
            .map_err(|_| anyhow::anyhow!("snapshot unavailable"))
    };
    match calls::selection::start(
        root,
        &binding.launch.session_id,
        worker,
        arguments,
        op,
        policy.limits,
        capture,
    )
    .await
    {
        Ok(v) => ok(v),
        Err(e) if e.is::<calls::ToolLimit>() => no("tool_limit"),
        Err(e) if e.is::<calls::PresetDenied>() => refused(
            "preset_refused",
            "The review model is outside the session or owner settings.",
        ),
        Err(e) if e.is::<calls::selection::BeforeSubmission>() => refused(
            "selection_not_submitted",
            "No review was submitted. Use review.start in the active Review fork turn with its original task, checkout and one selected file. Use routine risk and no preset. Check that the snapshot is available.",
        ),
        Err(_) => uncertain(),
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    AgentStatus {},
    AgentRead {
        code: String,
        language: Option<String>,
        timeout_ms: Option<u64>,
    },
    AgentInvoke {
        action: String,
        arguments: Value,
        operation: Option<String>,
    },
    Inspect {
        call_id: String,
    },
    Wait {
        call_id: String,
        timeout_ms: u64,
    },
    Cancel {
        call_id: String,
    },
    Result {
        call_id: String,
    },
    Observe {
        request_id: String,
    },
}
fn uncertain() -> Value {
    json!({"schema":1,"state":"error","error":{"code":"check_original_receipt","admission":"unknown","message":r#"Check matrix_receipt with the original operation and domain calls before retrying. See matrix_read({help:"actions"})."#}})
}
const NO: &str =
    r#"Check matrix_read({help:"actions"}) for the available operations and arguments."#;
fn no(code: &str) -> Value {
    if code == "invalid_review_range" {
        return refused(
            code,
            "Provide base and commit as two distinct, nonzero full commit IDs, both 40 or both 64 hexadecimal characters long.",
        );
    }
    refused(code, NO)
}
fn refused(code: &str, message: &str) -> Value {
    json!({"schema":1,"state":"error","error":{"code":code,"admission":"not_submitted","message":message}})
}
fn ok(value: Value) -> Value {
    json!({"schema":1,"state":"ok","value":value})
}

const HELP: &str = "Use matrix_execute with action, arguments and a stable operation ID for each invocation. calls.list {after?}, calls.get {call}, calls.result {call,offset?,chars?}, calls.start {provider,account?,project?,purpose,title,text,preset?,commit?,base?}, calls.continue {call,text}, calls.cancel {call}. purpose is exactly task or review, never free text; put the work itself in title and text. provider is codex or antigravity. commit and base belong to reviews only. Use preset for the exact owner-selected model and effort. Omit it only for the owner default. Never substitute another preset for a refused choice. After an unclear answer use matrix_receipt with domain calls and the original operation. Never repeat with a new ID. calls.result gives the final answer. chars may be 1 to 12000, a page may hold less, and next other than 0 is the offset of the rest. With a state other than finished it may be partial. earlier counts messages before the answer that it leaves out.";
const LIST_HELP: &str =
    "Only matrix_status, help and matrix_execute with action calls.list {after?} are available.";
const ROUTING: &str = " For purpose review provide two full commit IDs. Routing supports provider auto and risk routine or high (give a reason for high). The owner selects the review tier.";

// Only the literal help request emitted by the worker shim. A batch describes
// the same small surface once, without evaluating the submitted program.
fn topics(code: &str) -> Option<String> {
    let encoded = code
        .strip_prefix("return await cowboy.api.help(")?
        .strip_suffix(");")?;
    serde_json::from_str(encoded).ok()
}

fn names_review(code: &str) -> bool {
    help(code)
        && topics(code).is_some_and(|t| {
            t.split(',')
                .any(|t| matches!(t.trim(), "review" | "review.start"))
        })
}

fn help(code: &str) -> bool {
    let Some(topics) = topics(code) else {
        return false;
    };
    let mut seen = Vec::new();
    topics.len() <= 96
        && topics.split(',').map(str::trim).all(|topic| {
            if seen.len() == 4 || seen.contains(&topic) {
                return false;
            }
            seen.push(topic);
            matches!(
                topic,
                "index"
                    | "actions"
                    | "skills"
                    | "read"
                    | "docs"
                    | "review"
                    | "review.start"
                    | "calls"
                    | "calls.start"
                    | "calls.list"
                    | "calls.get"
                    | "calls.result"
                    | "calls.continue"
                    | "calls.cancel"
                    | "receipts.get"
            )
        })
}

/// The arguments of one action: name, whether it is required, what is allowed.
/// The refusal text and the check below share this table.
type Argument = (&'static str, bool, &'static str);
const CALL: Argument = ("call", true, "the call ID returned by calls.start");
fn arguments(name: &str) -> &'static [Argument] {
    match name {
        "calls.start" => &[
            (
                "provider",
                true,
                "codex or antigravity, for purpose review also auto",
            ),
            ("purpose", true, "task or review"),
            ("title", true, "text of 1 to 512 characters"),
            ("text", true, "text of 1 to 8192 characters"),
            ("account", false, "an account ID, never with provider auto"),
            ("project", false, "a project ID"),
            ("preset", false, "a preset ID named by the help"),
            (
                "commit",
                false,
                "a full commit ID, required and only allowed for purpose review",
            ),
            (
                "base",
                false,
                "a full commit ID, required and only allowed for purpose review",
            ),
            (
                "risk",
                false,
                "routine or high, only for purpose review; high needs a reason",
            ),
            (
                "reason",
                false,
                "text of up to 512 characters, only for purpose review",
            ),
        ],
        "calls.continue" => &[CALL, ("text", true, "text of 1 to 8192 characters")],
        "calls.get" | "calls.cancel" => &[CALL],
        "calls.result" => &[
            CALL,
            ("offset", false, "the next value of the last page"),
            ("chars", false, "a number from 1 to 12000"),
        ],
        "calls.list" => &[("after", false, "the next value of the last page")],
        "receipts.get" => &[
            ("domain", true, "calls"),
            ("operation", true, "the original operation ID"),
        ],
        _ => &[],
    }
}

/// Names the first refused argument and its rule. It never repeats the value,
/// and an unknown name only if it cannot be anything but a name.
fn problem(name: &str, args: &Value) -> Option<String> {
    let known = arguments(name);
    let names = || {
        known
            .iter()
            .map(|(name, required, _)| format!("{name}{}", if *required { "" } else { "?" }))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let Some(given) = args.as_object() else {
        return Some(format!("arguments must be an object with {}.", names()));
    };
    if let Some(extra) = given
        .keys()
        .find(|k| known.iter().all(|(name, ..)| name != k))
    {
        let plain = extra.len() <= 40
            && extra
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_');
        let extra = if plain { extra } else { "an argument" };
        return Some(format!(
            "{extra} is not accepted by {name}; it takes {}.",
            names()
        ));
    }
    if let Some((name, _, rule)) = known.iter().find(|(k, r, _)| *r && !given.contains_key(*k)) {
        return Some(format!("{name} is required: {rule}."));
    }
    // Put each given value alone into valid arguments, so that the generated
    // decoder of the contract decides and not a second copy of its rules.
    let sample = match name {
        "calls.start" => {
            json!({"provider":"codex","purpose":"task","title":"t","text":"t"})
        }
        "calls.continue" => json!({"call":"c","text":"t"}),
        "calls.get" | "calls.result" | "calls.cancel" => json!({"call":"c"}),
        "receipts.get" => json!({"domain":"calls","operation":"o"}),
        _ => json!({}),
    };
    let decodes = |v: &Value| match name {
        "calls.start" => valid::<CallStart>(v),
        "calls.continue" => valid::<CallContinue>(v),
        "calls.get" => valid::<CallGet>(v),
        "calls.result" => result(v),
        "calls.list" => valid::<CallList>(v),
        "calls.cancel" => valid::<CallCancel>(v),
        "receipts.get" => valid::<CallReceipt>(v),
        _ => true,
    };
    let review = given.get("purpose") == Some(&json!("review"));
    known.iter().find_map(|(key, required, rule)| {
        let value = given.get(*key)?;
        let mut one = sample.clone();
        one[*key] = value.clone();
        let blank = *required && value.as_str().is_some_and(|v| v.trim().is_empty());
        let outside = name == "calls.start"
            && match *key {
                "provider" => !provider(value.as_str().unwrap_or_default(), review),
                "account" => given.get("provider") == Some(&json!("auto")),
                "reason" => !review,
                "risk" => {
                    !review
                        || match value.as_str() {
                            Some("routine") => false,
                            Some("high") => given
                                .get("reason")
                                .and_then(Value::as_str)
                                .is_none_or(|v| v.trim().is_empty()),
                            _ => true,
                        }
                }
                _ => false,
            };
        (blank || outside || !decodes(&one)).then(|| format!("{key} is refused: {rule}."))
    })
}
fn provider(id: &str, review: bool) -> bool {
    matches!(id, "codex" | "antigravity") || (id == "auto" && review)
}

fn result(v: &Value) -> bool {
    CallResult::deserialize(v)
        .is_ok_and(|q| q.chars.is_none_or(|n| (1..=calls::MOST_CHARS).contains(&n)))
}
fn valid<T: serde::de::DeserializeOwned>(v: &Value) -> bool {
    T::deserialize(v).is_ok()
}
pub(super) fn check(
    mode: Mode,
    name: &str,
    args: &Value,
    op: Option<&str>,
) -> std::result::Result<(), &'static str> {
    if mode == Mode::List && name != "calls.list" {
        return Err("calls_list_only");
    }
    if op.is_some_and(|s| crate::id("operation", s).is_err()) {
        return Err("invalid_operation");
    }
    let write = matches!(name, "calls.start" | "calls.continue" | "calls.cancel");
    if write && op.is_none() || name == "receipts.get" && op.is_some() {
        return Err("invalid_operation");
    }
    let good = match name {
        "calls.start" => {
            let q = CallStart::deserialize(args).map_err(|_| "invalid_argument")?;
            if !provider(&q.provider, q.purpose == CallPurpose::Review) {
                return Err("provider_refused");
            }
            match q.purpose {
                CallPurpose::Review if mode != Mode::Reviews => return Err("reviews_disabled"),
                CallPurpose::Review => {
                    let (Some(base), Some(commit)) = (q.base.as_deref(), q.commit.as_deref())
                    else {
                        return Err("commit_and_base_required");
                    };
                    if !calls::full_range(base, commit) {
                        return Err("invalid_review_range");
                    }
                }
                CallPurpose::Task if q.commit.is_some() || q.base.is_some() => {
                    return Err("unexpected_range");
                }
                _ => {}
            }
            // Risk, reason and account rules can never be admitted later either.
            problem(name, args).is_none()
        }
        "calls.continue" => valid::<CallContinue>(args),
        "calls.get" => valid::<CallGet>(args),
        "calls.result" => result(args),
        "calls.list" => valid::<CallList>(args),
        "calls.cancel" => valid::<CallCancel>(args),
        "receipts.get" => valid::<CallReceipt>(args),
        _ => return Err("unsupported_action"),
    };
    good.then_some(()).ok_or("invalid_argument")
}

async fn present(
    root: Joined,
    peers: std::sync::Weak<Machines>,
    binding: machine_link::Session,
    op: String,
    args: Option<Value>,
) -> Result<Value> {
    use crate::join::present::Prepared;
    use anyhow::ensure;
    let session = binding.launch.session_id.clone();
    let reader = root.clone();
    let capture =
        match tokio::task::spawn_blocking(move || reader.prepare_document(binding, op, args))
            .await??
        {
            Prepared::Found(done) => return Ok(done),
            Prepared::Read(c) => c,
        };
    let peers = peers.upgrade().ok_or_else(|| anyhow::anyhow!("offline"))?;
    let mut text = String::new();
    let mut revision = None;
    for _ in 0..32 {
        let view = machine_wire::CheckoutView::File {
            path: capture.path.clone(),
            root: capture.place.root.clone(),
            offset: text.len() as u64,
            revision: revision.clone(),
        };
        let raw = peers
            .clone()
            .view(capture.place.machine.clone(), session.clone(), view)
            .await
            .map_err(|_| anyhow::anyhow!("file unavailable"))?;
        let part: FilePart = serde_json::from_value(raw)?;
        ensure!(
            part.binary != Some(true)
                && part.limited != Some(true)
                && part.media.is_none()
                && !part.text.is_empty()
                && !part.text.contains('\0')
                && part.size <= 1048576
                && revision.as_ref().is_none_or(|r| r == &part.revision),
            "incomplete file"
        );
        revision = Some(part.revision);
        text.push_str(&part.text);
        let offset = text.len() as u64;
        if part.next.is_none() {
            ensure!(offset == part.size, "file changed");
            // After entering the transaction, a lost answer is not proof
            // that nothing was stored. Only this number can settle it.
            return Ok(
                match tokio::task::spawn_blocking(move || root.save_document(*capture, text)).await
                {
                    Ok(Ok(answer)) => answer,
                    Ok(Err(error)) if error.is::<crate::join::present::NoRoom>() => {
                        return Err(error);
                    }
                    _ => json!({"schema":1,"state":"error","error":{
                        "code":"check_original_receipt","admission":"unknown",
                        "message":"Check matrix_receipt with domain docs and the original operation."
                    }}),
                },
            );
        }
        ensure!(
            part.next == Some(offset) && offset < part.size,
            "wrong offset"
        );
    }
    anyhow::bail!("too many parts")
}

async fn handle(
    root: &Joined,
    policy: Policy,
    binding: machine_link::Session,
    raw: Value,
    docs: bool,
    peers: std::sync::Weak<Machines>,
) -> Value {
    if !matches!(binding.launch.provider.as_str(), "codex" | "antigravity")
        || root.person_only_account(&binding.launch.provider)
    {
        return no("provider_refused");
    }
    if raw["kind"] == "start" {
        return no("use_calls.start_with_commit_and_base");
    }
    let Ok(action) = serde_json::from_value::<Action>(raw) else {
        return no("unsupported_action");
    };
    if docs
        && let Action::AgentInvoke {
            action,
            arguments,
            operation,
        } = &action
        && (action == "docs.present" || (action == "receipts.get" && arguments["domain"] == "docs"))
    {
        let (op, args) = if action == "docs.present" {
            (operation.clone(), Some(arguments.clone()))
        } else if operation.is_none() && arguments.as_object().is_some_and(|a| a.len() == 2) {
            (arguments["operation"].as_str().map(str::to_owned), None)
        } else {
            return no("invalid_argument");
        };
        let Some(op) = op else {
            return no("invalid_operation");
        };
        return present(root.clone(), peers, binding, op, args).await.unwrap_or_else(|error| {
            if error.is::<crate::join::present::NoRoom>() {
                return refused("storage_full", "Storage is almost full. Keep the file and try the same operation when there is room.");
            }
            refused("document_unavailable",
                "Check the operation and relative path of a readable text file. Check the docs receipt before trying again.")
        });
    }
    let caller = Caller::AgentSession {
        session: binding.launch.session_id,
    };
    let mut legacy = true;
    let mut wait = 0;
    let (name, args, op) = match action {
        Action::AgentStatus {} => {
            return json!({"schema":1,"state":"ok","actions":true,"calls":true,"list_only":policy.mode==Mode::List,"reviews":policy.mode==Mode::Reviews});
        }
        Action::AgentRead {
            code,
            language,
            timeout_ms,
        } => {
            if root.settings_integration
                && language.as_deref() == Some("js")
                && timeout_ms.is_none_or(|n| (1..=60000).contains(&n))
                && let Caller::AgentSession { session } = &caller
                && let Some(id) = crate::join::skills::requested(&code)
            {
                return match root.load_skill(session, id) {
                    Ok(data) => ok(data),
                    Err(_) => no("skill_unavailable"),
                };
            }
            return if help(&code)
                && language.as_deref() == Some("js")
                && timeout_ms.is_none_or(|n| (1..=60000).contains(&n))
            {
                if policy.mode == Mode::List {
                    return ok(json!(LIST_HELP));
                }
                let mut text = String::from(HELP);
                if root.settings_agents
                    && let Caller::AgentSession { session } = &caller
                {
                    if let Ok(Some(provider)) = root.preferred_target(session) {
                        text.push_str(&format!(" Preferred provider is {provider}."));
                    }
                    if root.session_tiers
                        && let Ok(pins) = root.task_presets(session)
                    {
                        text.push_str(&format!(" Owner-selected task presets are {pins}."));
                    }
                }
                let reviews = match policy.mode {
                    Mode::Reviews if root.review_routing => ROUTING,
                    Mode::Reviews => {
                        " For purpose review provide two full commit IDs without a preset."
                    }
                    _ => " Reviews are disabled.",
                };
                text.push_str(reviews);
                text.push_str(
                    " General read programs are unavailable. Use skills/list for enabled skills.",
                );
                if docs {
                    text.push_str(" docs.present takes {source:{kind:workspace_file,path,revision_label?},title?,summary?,request_feedback?}. Use a relative path in this session's readable checkout. Presents an immutable snapshot with Open Review and Bilingual. Check matrix_receipt with domain docs and the same operation.");
                } else {
                    text.push_str(" docs.present is unavailable.");
                }
                if code == r#"return await cowboy.api.help("review.start");"# {
                    text.push_str(" Selection review.start is unavailable here.");
                }
                ok(json!(text))
            } else {
                no("only_calls_help")
            };
        }
        Action::AgentInvoke {
            action,
            arguments,
            operation,
        } => {
            if (action == "receipts.get") != operation.is_none() {
                return no("invalid_operation");
            }
            legacy = false;
            (action, arguments, operation)
        }
        Action::Inspect { call_id } => ("calls.get".into(), json!({"call":call_id}), None),
        Action::Wait {
            call_id,
            timeout_ms,
        } => {
            if timeout_ms > 60000 {
                return no("invalid_argument");
            }
            wait = timeout_ms.min(59000);
            ("calls.get".into(), json!({"call":call_id}), None)
        }
        Action::Observe { request_id } => (
            "receipts.get".into(),
            json!({"domain":"calls","operation":request_id}),
            None,
        ),
        Action::Cancel { call_id } => (
            "calls.cancel".into(),
            json!({"call":call_id}),
            Some(format!("cancel.{call_id}")),
        ),
        Action::Result { call_id } => ("calls.result".into(), json!({"call":call_id}), None),
    };
    let choices = || {
        let Caller::AgentSession { session } = &caller else {
            return String::new();
        };
        let pins = if root.settings_agents && root.session_tiers {
            root.task_presets(session)
                .unwrap_or_else(|_| "unavailable".into())
        } else {
            "none".into()
        };
        format!(
            " Allowed task presets are {pins}. Use the exact preset ID. The owner can choose it under Run Configuration > Tools."
        )
    };
    if let Err(code) = check(policy.mode, &name, &args, op.as_deref()) {
        if name == "calls.start"
            && policy.mode != Mode::List
            && args["purpose"] == "task"
            && matches!(code, "invalid_argument" | "provider_refused")
            && let Some(reason) = problem(&name, &args)
        {
            return refused(code, &format!("{reason}{}", choices()));
        }
        let message = match code {
            "invalid_argument" | "provider_refused" => problem(&name, &args),
            "commit_and_base_required" => {
                Some("commit and base are required for purpose review: two full commit IDs.".into())
            }
            "unexpected_range" => Some(
                "commit and base are refused for purpose task: only purpose review takes them."
                    .into(),
            ),
            _ => None,
        };
        return match message {
            Some(message) => refused(code, &format!("{message} {NO}")),
            None => no(code),
        };
    }
    if name == "calls.continue" && policy.mode != Mode::Reviews {
        let Some(id) = args["call"].as_str() else {
            return no("invalid_argument");
        };
        match calls::purpose(root, &caller, id) {
            Ok(CallPurpose::Task) => {}
            Ok(CallPurpose::Review) => return no("reviews_disabled"),
            Err(_) => return no("call_unavailable"),
        }
    }
    if name == "calls.start"
        && root.person_only_account(args["provider"].as_str().unwrap_or_default())
    {
        return no("provider_refused");
    }
    let deadline = tokio::time::Instant::now() + Duration::from_millis(wait);
    loop {
        let result = calls::invoke(
            root,
            caller.clone(),
            &name,
            args.clone(),
            op.clone(),
            policy.limits,
        )
        .await;
        if let Err(error) = &result
            && let Some(denied) =
                error.downcast_ref::<crate::join::route_review::ReviewPresetDenied>()
        {
            return refused(
                "preset_refused",
                &format!(
                    "Review model or effort is not allowed. The selected review tier allows {}.",
                    denied.0
                ),
            );
        }
        if matches!(&result, Err(error) if error.is::<calls::PresetDenied>()) {
            return refused(
                "preset_refused",
                &format!("Task model or effort is not allowed.{}", choices()),
            );
        }
        if matches!(&result, Err(error) if error.is::<calls::ToolLimit>()) {
            if name == "calls.start" && args["purpose"] == "task" && args.get("preset").is_some() {
                return refused(
                    "tool_limit",
                    &format!("Call refused by target or usage limits.{}", choices()),
                );
            }
            return no("tool_limit");
        }
        let Ok(value) = result else {
            // No automatic retry. A failed read-back can follow a committed operation.
            return if matches!(
                name.as_str(),
                "calls.start" | "calls.continue" | "calls.cancel"
            ) {
                uncertain()
            } else {
                no("call_unavailable")
            };
        };
        if !legacy {
            return ok(value);
        }
        if name == "calls.result" {
            return json!({"schema":1,"state":"completed","call_id":args["call"],"result":value});
        }
        if value.is_null() {
            return no("not_known");
        }
        let state = match value["state"].as_str() {
            Some("open") if value["approval_waiting"] == true => "waiting_input",
            Some("open") => "running",
            Some("finished") => "completed",
            Some("stopped") => "cancelled",
            Some("failed") => "failed",
            _ => "waiting_input",
        };
        if state != "running" || tokio::time::Instant::now() >= deadline {
            return json!({"schema":1,"state":state,"call_id":value["call"],"value":value});
        }
        tokio::time::sleep_until(
            deadline.min(tokio::time::Instant::now() + Duration::from_millis(500)),
        )
        .await;
    }
}

#[cfg(test)]
mod argument_tests {
    use super::*;

    fn start(change: Value) -> Value {
        let mut q = json!({"provider":"codex","purpose":"task","title":"t","text":"t"});
        for (k, v) in change.as_object().unwrap() {
            q[k] = v.clone();
        }
        q
    }

    #[test]
    fn a_refused_argument_names_its_field_and_what_is_allowed() {
        for (change, wanted) in [
            (
                json!({"purpose":"analysis"}),
                "purpose is refused: task or review.",
            ),
            (json!({"title":" "}), "title is refused: text of 1 to 512"),
            (
                json!({"text":"x".repeat(8193)}),
                "text is refused: text of 1 to 8192",
            ),
            (json!({"text":7}), "text is refused"),
            (json!({"preset":"no spaces"}), "preset is refused"),
            (
                json!({"provider":"claude-code"}),
                "provider is refused: codex or antigravity",
            ),
            (json!({"provider":"auto"}), "provider is refused"),
            (
                json!({"risk":"high"}),
                "risk is refused: routine or high, only for purpose review",
            ),
            (json!({"reason":"r"}), "reason is refused"),
            (
                json!({"model":"x"}),
                "model is not accepted by calls.start; it takes provider, purpose",
            ),
        ] {
            let args = start(change);
            let message = problem("calls.start", &args).unwrap();
            assert!(message.starts_with(wanted), "{message}");
            assert!(check(Mode::Tasks, "calls.start", &args, Some("op")).is_err());
        }
        assert_eq!(
            problem("calls.result", &json!({"call":"c","chars":12000})),
            None
        );
        assert_eq!(
            problem("calls.result", &json!({"call":"c","chars":12001})).unwrap(),
            format!(
                "chars is refused: a number from 1 to {}.",
                calls::MOST_CHARS
            )
        );
        assert!(
            problem("calls.result", &json!({"call":"c","size":1}))
                .unwrap()
                .contains("size is not accepted by calls.result; it takes call, offset?, chars?")
        );
        assert_eq!(
            problem("calls.get", &json!({})).unwrap(),
            "call is required: the call ID returned by calls.start."
        );
        // A name or a value that could be anything is not repeated.
        for bad in [json!({"sk secret":1}), json!({"preset":"sk secret"})] {
            assert!(
                !problem("calls.start", &start(bad))
                    .unwrap()
                    .contains("secret")
            );
        }
    }

    #[test]
    fn the_table_matches_the_contract() {
        for name in [
            "calls.start",
            "calls.continue",
            "calls.get",
            "calls.result",
            "calls.list",
            "calls.cancel",
            "receipts.get",
        ] {
            let mut full = json!({});
            for (key, ..) in arguments(name) {
                full[*key] = match *key {
                    "base" => json!("a".repeat(40)),
                    "commit" => json!("b".repeat(40)),
                    "purpose" => json!("review"),
                    "domain" => json!("calls"),
                    "offset" | "after" | "chars" => json!(1),
                    "risk" => json!("high"),
                    _ => json!("codex"),
                };
            }
            assert_eq!(problem(name, &full), None, "{name}");
            assert_eq!(
                check(
                    Mode::Reviews,
                    name,
                    &full,
                    (name != "receipts.get").then_some("op")
                ),
                Ok(()),
                "{name}"
            );
        }
        assert_eq!(problem("calls.start", &start(json!({}))), None);
        for (_, _, rule) in arguments("calls.start") {
            assert!(!rule.is_empty());
        }
        assert!(HELP.contains("purpose is exactly task or review"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    /// Every `action {arguments}` of a help text. An optional one ends in `?`.
    fn named(help: &str) -> BTreeMap<&str, BTreeSet<String>> {
        let mut found = BTreeMap::new();
        for (at, _) in help.match_indices(" {") {
            let name = help[..at].rsplit(' ').next().unwrap();
            if !name.contains('.') {
                continue;
            }
            let fields = help[at + 2..].split('}').next().unwrap();
            let fields = fields.split(',').map(str::to_owned).collect();
            assert!(found.insert(name, fields).is_none(), "{name} twice");
        }
        found
    }

    fn accepted(model: &str) -> BTreeSet<String> {
        let all: Value = serde_json::from_str(include_str!("../../descriptor.json")).unwrap();
        let fields = all["types"][model]["fields"].as_array().unwrap();
        fields
            .iter()
            .map(|f| {
                let mark = if f["optional"] == true { "?" } else { "" };
                format!("{}{mark}", f["name"].as_str().unwrap())
            })
            .collect()
    }

    #[test]
    fn help_names_exactly_what_the_actions_accept() {
        let actions = [
            ("calls.list", "CallList"),
            ("calls.get", "CallGet"),
            ("calls.result", "CallResult"),
            ("calls.start", "CallStart"),
            ("calls.continue", "CallContinue"),
            ("calls.cancel", "CallCancel"),
        ];
        let told = named(HELP);
        assert_eq!(
            told.keys().copied().collect::<BTreeSet<_>>(),
            actions.iter().map(|a| a.0).collect()
        );
        for (action, model) in actions.into_iter().chain([("receipts.get", "CallReceipt")]) {
            // The refusal of an argument knows exactly the same ones.
            let table: BTreeSet<_> = arguments(action)
                .iter()
                .map(|(name, required, _)| format!("{name}{}", if *required { "" } else { "?" }))
                .collect();
            assert_eq!(table, accepted(model), "{action}");
        }
        for (action, model) in actions {
            let missing: Vec<_> = accepted(model)
                .symmetric_difference(&told[action])
                .cloned()
                .collect();
            if action == "calls.start" {
                // Only told where the owner lets agents route a review.
                assert_eq!(missing, ["reason?", "risk?"]);
                assert!(ROUTING.contains("risk") && ROUTING.contains("reason"));
            } else {
                assert!(missing.is_empty(), "{action} {missing:?}");
            }
            assert_ne!(
                check(Mode::Reviews, action, &json!({}), None),
                Err("unsupported_action")
            );
        }
        let told = named(SELECTION_HELP);
        assert_eq!(told.len(), 1);
        assert_eq!(told["review.start"], accepted("SelectionRequest"));
        let list = named(LIST_HELP);
        assert_eq!(list["calls.list"], accepted("CallList"));
    }

    // The Matrix MCP server of the workers tells every agent these very words.
    #[test]
    fn result_accepts_what_the_worker_instructions_say() {
        let ask = |chars| {
            check(
                Mode::Tasks,
                "calls.result",
                &json!({"call":"c-one","chars":chars}),
                Some("read"),
            )
        };
        for chars in [1, 1000, 12000] {
            assert_eq!(ask(chars), Ok(()));
        }
        for chars in [0, 12001] {
            assert_eq!(ask(chars), Err("invalid_argument"));
        }
        assert!(HELP.contains(&format!("chars may be 1 to {}", calls::MOST_CHARS)));
    }

    #[test]
    fn short_review_ids_are_explained_before_submission() {
        let ask = |base: String, commit: String| {
            check(
                Mode::Reviews,
                "calls.start",
                &json!({"provider":"codex","purpose":"review","title":"Review",
                    "text":"Check ordering","base":base,"commit":commit}),
                Some("review-one"),
            )
        };
        for (base, commit) in [
            ("abc1234".into(), "def5678".into()),
            ("a".repeat(40), "B".repeat(64)),
            ("a".repeat(40), "A".repeat(40)),
            ("0".repeat(64), "b".repeat(64)),
            ("a".repeat(40), "g".repeat(40)),
        ] {
            let reply = no(ask(base, commit).unwrap_err());
            assert_eq!(reply["error"]["admission"], "not_submitted");
            let message = reply["error"]["message"].as_str().unwrap();
            for word in [
                "base", "commit", "distinct", "nonzero", "full", "hex", "both 40", "both 64",
            ] {
                assert!(message.contains(word), "{message}");
            }
        }
        for length in [40, 64] {
            assert_eq!(ask("a".repeat(length), "B".repeat(length)), Ok(()));
        }
    }

    #[test]
    fn a_review_fork_hears_of_its_action_in_any_help() {
        let code = |t: &str| format!("return await cowboy.api.help({});", json!(t));
        for t in [
            "review",
            "calls,review",
            "review.start",
            "calls, review.start",
        ] {
            assert!(names_review(&code(t)), "{t}");
        }
        for t in ["calls", "index", "review,unknown"] {
            assert!(!names_review(&code(t)), "{t}");
        }
    }
}
