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
        let peers = std::sync::Arc::downgrade(machines);
        let enabled = cfg.selection_review.contains(id);
        machines
            .link(id)
            .enable_calls(cfg.service_id.clone(), move |binding, action| {
                let root = root.clone();
                let peers = peers.clone();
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
                            let mut reply = handle(&root, policy, binding, action).await;
                            if let Some(text) = reply["value"].as_str() {
                                reply["value"] = json!(format!("{text} {SELECTION_HELP}"));
                            }
                            return reply;
                        }
                        if action["kind"] == "agent_invoke" && action["action"] == "review.start" {
                            return selection(&root, policy, peers, binding, action).await;
                        }
                    }
                    handle(&root, policy, binding, action).await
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
fn no(code: &str) -> Value {
    if code == "invalid_review_range" {
        return json!({"schema":1,"state":"error","error":{"code":code,"admission":"not_submitted",
            "message":"Provide base and commit as two distinct, nonzero full commit IDs, both 40 or both 64 hexadecimal characters long."}});
    }
    json!({"schema":1,"state":"error","error":{"code":code,"admission":"not_submitted","message":r#"Check matrix_read({help:"actions"}) for the available operations and arguments."#}})
}
fn ok(value: Value) -> Value {
    json!({"schema":1,"state":"ok","value":value})
}

const HELP: &str = "Use matrix_execute with action, arguments and a stable operation ID for each invocation. calls.list {after?}, calls.get {call}, calls.result {call,offset?,chars?}, calls.start {provider,account?,project?,purpose,title,text,preset?,commit?,base?}, calls.continue {call,text}, calls.cancel {call}. For purpose task use codex or antigravity. Omit preset for automatic settings or name an owner-selected preset for that target. After an unclear answer use matrix_receipt with domain calls and the original operation. Never repeat with a new ID. calls.result gives the final answer. chars may be 1 to 12000, a page may hold less, and next other than 0 is the offset of the rest. With a state other than finished it may be partial. earlier counts messages before the answer that it leaves out.";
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
            if !matches!(q.provider.as_str(), "codex" | "antigravity")
                && !(q.provider == "auto" && q.purpose == CallPurpose::Review)
            {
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
            !q.text.trim().is_empty() && !q.title.trim().is_empty()
        }
        "calls.continue" => valid::<CallContinue>(args),
        "calls.get" => valid::<CallGet>(args),
        "calls.result" => CallResult::deserialize(args)
            .is_ok_and(|q| q.chars.is_none_or(|n| (1..=calls::MOST_CHARS).contains(&n))),
        "calls.list" => valid::<CallList>(args),
        "calls.cancel" => valid::<CallCancel>(args),
        "receipts.get" => valid::<CallReceipt>(args),
        _ => return Err("unsupported_action"),
    };
    good.then_some(()).ok_or("invalid_argument")
}

async fn handle(
    root: &Joined,
    policy: Policy,
    binding: machine_link::Session,
    raw: Value,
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
                text.push_str(" General read programs and docs.present are unavailable. Use skills/list for enabled skills.");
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
    if let Err(code) = check(policy.mode, &name, &args, op.as_deref()) {
        return no(code);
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
        if matches!(&result, Err(error) if error.is::<calls::ToolLimit>()) {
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
