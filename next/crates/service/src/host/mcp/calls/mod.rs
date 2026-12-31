//! Calls of other agents: the old names calls.* and the receipts of calls.
//! The owner's limits for them are part of this family.
mod arguments;

use super::{
    Action, Ask, Door, Family, Reply,
    answer::{NO, no, ok, refused, uncertain},
    help::Topic,
};
use crate::{
    generated::CallPurpose,
    http::Caller,
    join::calls::{self, Limits},
};
pub(in crate::host) use arguments::check;
use arguments::problem;
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(in crate::host) enum Mode {
    List,
    Tasks,
    Reviews,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::host) struct Policy {
    pub(in crate::host) mode: Mode,
    #[serde(default)]
    pub(in crate::host) limits: Limits,
}

pub(super) const FAMILY: Family = Family {
    operations: &[
        "calls.start",
        "calls.continue",
        "calls.get",
        "calls.result",
        "calls.list",
        "calls.cancel",
    ],
    receipts: Some("calls"),
    open: |_| true,
    answer: |door, ask| Box::pin(answer(door, ask)),
};

pub(super) const TOPIC: Topic = Topic {
    name: "calls",
    open: |_| true,
    value: |door| json!({"types":text(door)}),
    actions: |door| format!("// {}\n", text(door)),
    cards: &[],
};

pub(super) const HELP: &str = "Use matrix_execute with action, arguments and a stable operation ID for each invocation. calls.list {after?}, calls.get {call}, calls.result {call,offset?,chars?}, calls.start {provider,account?,project?,purpose,title,text,preset?,commit?,base?}, calls.continue {call,text}, calls.cancel {call}. purpose is exactly task or review, never free text; put the work itself in title and text. provider is codex or antigravity. commit and base belong to reviews only. Use preset for the exact owner-selected model and effort. Omit it only for the owner default. Never substitute another preset for a refused choice. After an unclear answer use matrix_receipt with domain calls and the original operation. Never repeat with a new ID. calls.result gives the final answer. chars may be 1 to 12000, a page may hold less, and next other than 0 is the offset of the rest. With a state other than finished it may be partial. earlier counts messages before the answer that it leaves out.";
pub(super) const LIST_HELP: &str =
    "Only matrix_status, help and matrix_execute with action calls.list {after?} are available.";
pub(super) const ROUTING: &str = " For purpose review provide two full commit IDs. Routing supports provider auto and risk routine or high (give a reason for high). The owner selects the review tier.";

/// What the calls accept now, with the choices of the owner.
pub(super) fn text(door: &Door) -> String {
    if door.policy.mode == Mode::List {
        return LIST_HELP.into();
    }
    let root = &door.root;
    let session = &door.binding.launch.session_id;
    let mut text = String::from(HELP);
    if root.settings_agents {
        if let Ok(Some(provider)) = root.preferred_target(session) {
            text.push_str(&format!(" Preferred provider is {provider}."));
        }
        if root.session_tiers
            && let Ok(pins) = root.task_presets(session)
        {
            text.push_str(&format!(" Owner-selected task presets are {pins}."));
        }
    }
    text.push_str(match door.policy.mode {
        Mode::Reviews if root.review_routing => ROUTING,
        Mode::Reviews => " For purpose review provide two full commit IDs without a preset.",
        _ => " Reviews are disabled.",
    });
    text
}

async fn answer(door: Door, ask: Ask) -> Value {
    if (ask.action == "receipts.get") != ask.operation.is_none() {
        return no("invalid_operation");
    }
    run(door, ask, None).await
}

/// The direct call actions of workers that know no operation names.
pub(super) fn direct(door: Door, action: Action) -> Reply {
    let mut wait = 0;
    let (action, arguments, operation) = match action {
        Action::Inspect { call_id } => ("calls.get", json!({"call":call_id}), None),
        Action::Wait {
            call_id,
            timeout_ms,
        } => {
            if timeout_ms > 60000 {
                return Box::pin(async { no("invalid_argument") });
            }
            wait = timeout_ms.min(59000);
            ("calls.get", json!({"call":call_id}), None)
        }
        Action::Observe { request_id } => (
            "receipts.get",
            json!({"domain":"calls","operation":request_id}),
            None,
        ),
        Action::Cancel { call_id } => (
            "calls.cancel",
            json!({"call":call_id}),
            Some(format!("cancel.{call_id}")),
        ),
        Action::Result { call_id } => ("calls.result", json!({"call":call_id}), None),
        _ => return Box::pin(async { no("unsupported_action") }),
    };
    let ask = Ask {
        action: action.into(),
        arguments,
        operation,
    };
    Box::pin(run(door, ask, Some(wait)))
}

/// With `direct` the answer has the older form, after at most that many ms.
async fn run(door: Door, ask: Ask, direct: Option<u64>) -> Value {
    let Door {
        root,
        policy,
        binding,
        ..
    } = door;
    let root = &root;
    let Ask {
        action: name,
        arguments: args,
        operation: op,
    } = ask;
    let caller = Caller::AgentSession {
        session: binding.launch.session_id,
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
    let deadline = tokio::time::Instant::now() + Duration::from_millis(direct.unwrap_or(0));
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
        if direct.is_none() {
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
