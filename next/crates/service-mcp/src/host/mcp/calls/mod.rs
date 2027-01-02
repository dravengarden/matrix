//! Calls of other agents: the old names calls.* and the receipts of calls.
//! The owner's limits for them are part of this family.
mod api;
pub(super) use service_core::host::mcp::calls::{
    HELP, LIST_HELP, Mode, ROUTING, check, input, problem, window,
};
mod images;

use super::{
    Action, Ask, Door, Family, Reply,
    answer::{NO, no, ok, refused, uncertain},
    help::Topic,
};
use crate::{
    generated::CallPurpose,
    http::Caller,
    join::{agent_use, calls, control::create::No},
};

use serde_json::{Value, json};
use std::time::Duration;

pub(super) const FAMILY: Family = Family {
    operations: &[
        "calls.inspect",
        "calls.wait",
        "calls.observe",
        "calls.capabilities",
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
    cards: &[
        ("calls.start", |door| String::from(START) + &gateway(door)),
        ("calls.result", |_| RESULT.into()),
    ],
};

const START: &str = "// matrix_execute({action:'calls.start',operation,arguments:{provider?, preset?, purpose?:'analysis'|'review'|'design_review', instruction?, focus?, task?, base?, root?, fresh?, files?:string[], sessions?:[{session_id,after?,before?}], child_session_id?, agent?, overrides?:{effort?}, ask?:bool, risk?, reason?, role?, category?, paths?, traits?, escalated_from?, escalation_trigger?, notify?:bool, title?}})\n\
             // Ask: reviews use focus, other asks use instruction. child_session_id continues a codex child (reviews too, with their purpose) on your worktree as it is now, or an antigravity analysis. An antigravity review cannot be continued: start a fresh review with the earlier findings in focus.\n\
             // risk:'high' needs reason. notify:true for long asks. See help(\"calls\") for owner choices and the older form with text.\n";
const RESULT: &str = "// matrix_execute({action:'calls.result',arguments:{call_id,offset?,chars?,compact?}})\n\
             // chars default 1000, max 12000, auto-fitted to 16 KiB. compact defaults true.\n\
             // Use chars:12000 for long results; continue from result.range.next when non-null.\n";

// The read signatures describe the arguments. Until the program runner is
// available, pass the named arguments to matrix_execute.
const CALLS_SDK: &str = r#"// Use matrix_execute with the action and named arguments below.
type CallSummary = {call_id:string;state:string;purpose:string};
type CallView = CallSummary & {result?:{text:string;range:{offset:number;next:number|null;total:number}}};
type CallCapabilities = {enabled:boolean;max_per_turn:number;max_concurrent:number;purposes:string[]};
export interface Cowboy {
  calls: {
    list(q?:{before?:string;limit?:number}):Promise<{calls:CallSummary[];next_before:string|null}>; // newest first; default20/max100
    capabilities():Promise<CallCapabilities>;
    inspect(call_id: string):Promise<CallView>;
    wait(call_id: string, timeout_ms?: number):Promise<CallView>; // as a direct action about 7 s, then the running view; the full wait only in a read program
    result(call_id: string, q?: TextWindow & {compact?:boolean}):Promise<CallView>; // chars<=12000 (fit 16KiB), compact defaults true
    observe(request_id: string):Promise<CallView>;
  };
}
"#;

/// What the calls accept now, with the choices of the owner.
pub(super) fn text(door: &Door) -> String {
    if door.policy.mode == Mode::List {
        return LIST_HELP.into();
    }
    super::help::declared(door, "calls", &[super::help::TEXT_TYPES, CALLS_SDK]) + &gateway(door)
}

fn gateway(door: &Door) -> String {
    let root = &door.root;
    let session = &door.binding.launch.session_id;
    let mut text = String::from(HELP);
    if images::available(door) {
        text.push_str(images::HELP);
    }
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
        Mode::Reviews => {
            " For a gateway review with text provide two full commit IDs without a preset."
        }
        _ => " Reviews are disabled.",
    });
    text
}

pub(super) async fn answer(door: Door, ask: Ask) -> Value {
    if api::handles(&ask) {
        return api::answer(door, ask).await;
    }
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
    let started = clock::Instant::now();
    let deadline = started + Duration::from_millis(direct.unwrap_or(0));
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
        if let Err(error) = &result
            && let Some(No(code, Some(reason))) = error.downcast_ref()
        {
            return refused(code, reason);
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
        if let Err(error) = &result
            && let Some(calls::Failed(cause)) = error.downcast_ref()
        {
            return json!({"schema":1,"state":"error","call_id":args["call"],"error":{"code":cause.code,"admission":"accepted",
                "message":format!("The call failed: {} and its prompt was not sent.", cause.text)}});
        }
        let value = match result {
            Ok(value) => value,
            Err(error) => {
                let writes = matches!(
                    name.as_str(),
                    "calls.start" | "calls.continue" | "calls.cancel"
                );
                return match writes {
                    false => no("call_unavailable"),
                    true if error.is::<calls::Moved>() => account_changed(),
                    // A failed read-back can follow a committed operation.
                    true => uncertain(),
                };
            }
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
            Some("open") if value["reason"].is_string() => "queued",
            Some("open") => "running",
            Some("finished") => "completed",
            Some("stopped") => "cancelled",
            Some("failed") => "failed",
            _ => "waiting_input",
        };
        if !matches!(state, "running" | "queued")
            || !poll_again(
                started,
                deadline,
                door.peers.upgrade().is_some_and(|p| p.stopping()),
            )
            .await
        {
            return json!({"schema":1,"state":state,"call_id":value["call"],"value":value});
        }
    }
}

fn account_changed() -> Value {
    refused(
        "account_changed",
        "The account or the session changed while this was checked. This operation started or stopped nothing. Repeat it with the same operation ID.",
    )
}

async fn poll_again(started: clock::Instant, deadline: clock::Instant, stopping: bool) -> bool {
    let now = clock::Instant::now();
    if now >= deadline {
        return false;
    }
    if stopping {
        // The fence can close before the socket does. A new wait must not
        // drive its caller into a tight loop. Existing polls have usually
        // spent this budget already. Never extend a short or zero wait.
        let until = deadline.min(started + Duration::from_millis(250));
        if now < until {
            machine_link::pause_wait_reply(until).await;
        }
        return false;
    }
    clock::sleep_until(deadline.min(now + Duration::from_millis(500))).await;
    true
}

#[cfg(test)]
#[tasks::test]
async fn stop_poll_does_not_spin_on_a_running_call() {
    let start = clock::Instant::now();
    for _ in 0..3 {
        let end = clock::Instant::now() + Duration::from_secs(7);
        assert!(!poll_again(clock::Instant::now(), end, true).await);
    }
    assert!(
        start.elapsed() >= Duration::from_millis(600),
        "three running replies in {:?}",
        start.elapsed()
    );
}

#[cfg(test)]
#[tasks::test]
async fn stop_poll_respects_short_and_already_spent_budgets() {
    use clock::{Instant, timeout};
    let now = Instant::now();
    for (start, end) in [
        (now, now),
        (now - Duration::from_secs(1), now + Duration::from_secs(5)),
    ] {
        assert!(
            !timeout(Duration::ZERO, poll_again(start, end, true))
                .await
                .unwrap()
        );
    }
    let start = Instant::now();
    let end = start + Duration::from_millis(20);
    assert!(
        !timeout(Duration::from_millis(175), poll_again(start, end, true))
            .await
            .unwrap()
    );
    assert!(Instant::now() >= end);
}
