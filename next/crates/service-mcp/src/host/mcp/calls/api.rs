//! Only the bound parent is supplied to the native receipt store.
use super::*;
use window::{arg_str, arg_u64, only_keys, page_limit};

const CAPABILITIES: &str = "calls.capabilities";

pub(super) fn handles(ask: &Ask) -> bool {
    let a = &ask.arguments;
    match ask.action.as_str() {
        "calls.start" => a.get("text").is_none(),
        "calls.cancel" | "calls.result" => a.get("call_id").is_some(),
        "calls.list" => {
            ask.operation.is_none() || a.get("before").is_some() || a.get("limit").is_some()
        }
        "review.start" | "calls.inspect" | "calls.wait" | "calls.observe"
        | "calls.capabilities" => true,
        _ => false,
    }
}
fn invalid(message: &str) -> Value {
    let code = message.split(':').next().unwrap_or("invalid_argument");
    json!({"schema":1,"state":"error","error":{"code":code,"message":message}})
}

fn read(args: &Value, action: &str) -> Result<(&'static str, Value, u64), String> {
    Ok(match action {
        "calls.list" => {
            only_keys(args, &["before", "limit"])?;
            let before = args
                .get("before")
                .map(|_| arg_str(args, "before"))
                .transpose()?;
            (
                "managed.list",
                json!({"before":before,"limit":page_limit(args,20,100)?}),
                0,
            )
        }
        "calls.capabilities" => {
            only_keys(args, &["capability", "if_revision"])?;
            if let Some(c) = args.get("capability") {
                return Err(if c.is_string() {
                    "unsupported_capability"
                } else {
                    "invalid_argument"
                }
                .into());
            }
            if args.get("if_revision").is_some() {
                return Err("invalid_argument".into());
            }
            (CAPABILITIES, json!({}), 0)
        }
        "calls.observe" => {
            only_keys(args, &["request_id"])?;
            (
                "receipts.get",
                json!({"domain":"calls","operation":arg_str(args,"request_id")?}),
                0,
            )
        }
        "calls.result" => {
            only_keys(args, &["call_id", "offset", "chars", "compact"])?;
            window::fit(&mut json!({}), args, 0)?;
            (
                "managed.result",
                json!({"call_id":arg_str(args,"call_id")?,"offset":arg_u64(args,"offset",0,u32::MAX.into())?}),
                0,
            )
        }
        "calls.inspect" | "calls.wait" | "calls.cancel" => {
            let wait = if action == "calls.wait" {
                only_keys(args, &["call_id", "timeout_ms"])?;
                arg_u64(args, "timeout_ms", 30000, 60000)?
            } else {
                only_keys(args, &["call_id"])?;
                0
            };
            (
                if action == "calls.cancel" {
                    "calls.cancel"
                } else {
                    "calls.get"
                },
                json!({"call":arg_str(args,"call_id")?}),
                wait,
            )
        }
        _ => return Err("unsupported_action".into()),
    })
}

pub(super) async fn answer(door: Door, ask: Ask) -> Value {
    let Ask {
        action,
        arguments: args,
        operation,
    } = ask;
    let mode = door.policy.mode;
    if mode == Mode::List && action != "calls.list" {
        return no("calls_list_only");
    }
    if action == "calls.capabilities" && images::requested(&args) {
        return images::capability(&door, &args);
    }
    let parent = &door.binding.launch.session_id;
    let root = &door.root;
    let limits = door.policy.limits;
    if matches!(action.as_str(), "review.start" | "calls.start") {
        let Some(op) = operation else {
            return no("invalid_operation");
        };

        if action == "calls.start" && images::requested(&args) {
            return images::start(&door, args, op).await;
        }
        let input = match input::parse(&action, args.clone(), &op) {
            Ok(q) => q,
            Err(err) => return err.value(),
        };
        if input.purpose != "analysis" && mode != Mode::Reviews {
            return no("reviews_disabled");
        }
        if !matches!(
            input.provider.as_str(),
            "auto" | "codex" | "antigravity" | "claude-code"
        ) || root.person_only_account(&input.provider)
        {
            return no("provider_refused");
        }
        return finish(
            &door,
            calls::managed::start(root, parent, input, &action, args, op, limits).await,
        );
    }
    let (name, query, wait) = match read(&args, &action) {
        Ok(q) => q,
        Err(message) => return invalid(&message),
    };
    if name == CAPABILITIES {
        let ask = Ask {
            action,
            arguments: query,
            operation,
        };
        let (own, door) = (images::entry(&door), door);
        let read = move || super::super::reads::calls::capabilities(door, ask);
        let Ok(mut all) = tasks::blocking(read).await else {
            return no("call_unavailable");
        };
        if let Some(list) = all["value"]["capabilities"].as_array_mut() {
            list.push(own);
        }
        return all;
    }
    if name == "calls.cancel" && operation.as_deref() != query["call"].as_str() {
        return no("operation_must_be_call_id");
    }
    let started = clock::Instant::now();
    let deadline = started + Duration::from_millis(wait);
    loop {
        let response = calls::invoke(
            root,
            Caller::AgentSession {
                session: parent.clone(),
            },
            name,
            query.clone(),
            operation.clone(),
            limits,
        )
        .await;
        if name == "calls.cancel" {
            return finish(&door, response);
        }
        let Ok(mut value) = response else {
            return no("call_unavailable");
        };
        match name {
            "managed.list" => return ok(value),
            "managed.result" => {
                if value["state"] == "delivery_pending" {
                    return images::deliver(&door, value, operation.as_deref()).await;
                }
                if matches!(
                    value["state"].as_str(),
                    Some("queued" | "running" | "waiting_input")
                ) {
                    return json!({"schema":1,"state":"error","call_id":value["call_id"],"error":{"code":"not_ready","admission":"accepted","message":"the call is still running or queued; use calls.inspect or calls.wait, then calls.result when terminal"}});
                }
                if let Some(total) = value
                    .as_object_mut()
                    .and_then(|map| map.remove("total"))
                    .and_then(|v| v.as_u64())
                    && let Err(message) = window::fit(&mut value["result"], &args, total as usize)
                {
                    return invalid(&message);
                }
                return ok(value);
            }
            _ => {}
        }
        if value.is_null() {
            return no("not_known");
        }
        if value["state"] != "open"
            || value["approval_waiting"] == true
            || !poll_again(
                started,
                deadline,
                door.peers.upgrade().is_some_and(|p| p.stopping()),
            )
            .await
        {
            return finish(&door, Ok(value));
        }
    }
}

pub(super) fn finish(door: &Door, result: anyhow::Result<Value>) -> Value {
    match result {
        Ok(v) => v["call"]
            .as_str()
            .and_then(|id| {
                calls::managed::summary(&door.root, &door.binding.launch.session_id, id).ok()
            })
            .map_or_else(uncertain, ok),
        Err(e) if e.is::<calls::ToolLimit>() => {
            if let Some(&calls::managed::TurnLimit { limit, used }) = e.downcast_ref() {
                return call_limit(limit, used);
            }
            if matches!(
                e.downcast_ref::<calls::ToolLimit>(),
                Some(calls::ToolLimit("call limit" | "open call limit"))
            ) {
                return json!({"schema":1,"state":"error","error":{"code":"concurrency_limit","admission":"not_submitted"}});
            }
            no("tool_limit")
        }
        Err(e)
            if e.is::<calls::PresetDenied>()
                || e.is::<crate::join::route_review::ReviewPresetDenied>() =>
        {
            no("preset_refused")
        }
        Err(e) if e.is::<calls::managed::NoSource>() => {
            let why = e.downcast_ref::<calls::managed::NoSource>();
            refused("source_unavailable", why.map_or("", |e| e.0))
        }
        Err(e) if e.is::<No>() => no(agent_use::DENIED),
        Err(e) if e.is::<calls::Moved>() => account_changed(),
        Err(_) => uncertain(),
    }
}

fn call_limit(limit: u64, used: u64) -> Value {
    let mut refusal = json!({"schema":1,"state":"error","error":{"code":"call_limit","admission":"not_submitted"}});
    refusal["error"]["limit"] = json!(limit);
    refusal["error"]["used"] = json!(used);
    refusal["error"]["retryable"] = json!(false);
    refusal["error"]["resets_on"] = json!("owner_prompt");
    refusal["error"]["message"] = json!(format!(
        "this turn already admitted {used} of its {limit} managed calls; nothing was submitted"
    ));
    refusal["error"]["hint"] = json!(
        "the budget resets when the session's owner sends a new message; notices and results do not reset it. Do not retry in this turn; report the skipped call."
    );
    refusal
}
