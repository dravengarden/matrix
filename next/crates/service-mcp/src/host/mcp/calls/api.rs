//! Only the bound parent is supplied to the native receipt store.
use super::*;
use crate::join::{
    calls::{
        asks,
        managed::{Chosen, Start},
    },
    control::create::{CallAgent, Wanted},
};
use machine_wire::execution as ex;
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

/// A saved agent or a route of the owner, in place of provider and preset.
/// Both are for a new call only, which then names what was found.
fn named_agent(
    door: &Door,
    action: &str,
    args: &mut Value,
) -> Result<Option<CallAgent>, &'static str> {
    let Some(map) = args.as_object_mut() else {
        return Ok(None);
    };
    if action != "calls.start" || !map.contains_key("agent") {
        return Ok(None);
    }
    let name = map.remove("agent");
    if map.contains_key("child_session_id") {
        return Err("invalid_contract");
    }
    let overrides = map.remove("overrides").unwrap_or_else(|| json!({}));
    let effort = match overrides.get("effort") {
        None => None,
        Some(effort) => Some(effort.as_str().ok_or("invalid_argument")?.to_owned()),
    };
    if ["provider", "preset", "provider_account_id"]
        .iter()
        .any(|key| map.contains_key(*key))
        || only_keys(&overrides, &["effort"]).is_err()
    {
        return Err("invalid_argument");
    }
    let text = |key: &str| map.get(key).and_then(Value::as_str).map(str::to_owned);
    let wanted = Wanted {
        agent: Some(
            name.as_ref()
                .and_then(Value::as_str)
                .ok_or("invalid_argument")?
                .to_owned(),
        ),
        effort,
        role: text("role"),
        risk: text("risk"),
        ..Wanted::default()
    };
    let found = door
        .root
        .call_agent(&door.binding.launch.session_id, &wanted)
        .map_err(|error| match error.downcast::<No>() {
            Ok(No(code, _)) => code,
            Err(_) => "unavailable",
        })?;
    if let Some(role) = found.role {
        let purpose = if role == "reviewer" {
            "review"
        } else {
            "analysis"
        };
        if map.get("purpose").is_some_and(|v| v != purpose) {
            return Err("invalid_route");
        }
        map.insert("purpose".into(), json!(purpose));
        map.insert("role".into(), json!(role));
    }
    map.insert("provider".into(), json!(found.provider));
    if let Some(preset) = found.preset {
        map.insert("preset".into(), json!(preset));
    }
    Ok(Some(found))
}

/// Why a call that names a preset for the owner did not start yet.
fn asked(gate: asks::Gate) -> Option<Value> {
    let refused = |code: &str, hint: &str| {
        let mut value = no(code);
        value["error"]["hint"] = json!(hint);
        value
    };
    Some(match gate {
        asks::Gate::Open => return None,
        asks::Gate::Unasked => refused(RESTRICTED, UNASKED),
        asks::Gate::Declined => no("calls_declined"),
        asks::Gate::Pending(id) => {
            let mut value = refused(RESTRICTED, PENDING);
            value["approval"] = json!("pending");
            if let Some(id) = id {
                value["approval_request_id"] = json!(id);
            }
            value
        }
        asks::Gate::Conflict(id) => {
            let mut value = refused("approval_request_conflict", CONFLICT);
            value["approval_request_id"] = json!(id);
            value
        }
    })
}
const RESTRICTED: &str = "astra_max_approval_required";
// Without the words of the old text about a chat answer: no service reads the
// chat for it here. High is no preset of a call either.
const UNASKED: &str = "Astra efforts above high (xhigh, max, ultra) require an explicit human approval. Omit preset for automatic routing (astra-6-3-medium). Only when a stronger effort is genuinely warranted, resubmit with ask:true and notify:true to request one-time approval in Matrix.";
const PENDING: &str = "Waiting for the owner to approve this Codex Astra effort above high in Matrix. End your turn cleanly — if the owner clicks Allow once, Matrix will start the call automatically and deliver a completion notice; if declined, Matrix will notify you so you can fall back to automatic routing (omit preset).";
const CONFLICT: &str = "This request id already waits for (or holds) an owner decision for different call inputs. Retry the original inputs unchanged, or use a new request id.";

/// The Machine looks for what is wrong in root, base and files. Only its clear
/// refusal stops the call. An older, absent or slow Machine changes nothing.
async fn preflight(door: &Door, op: &str, input: &Start) -> Option<Value> {
    let parent = &door.binding.launch.session_id;
    let look = calls::rounds::preflight(&door.root, parent, op, input).ok()??;
    let peers = door.peers.upgrade()?;
    let action = ex::Action::PreflightManagedRound {
        preflight: Box::new(look),
    };
    let answer = peers.image_round(&door.machine, &door.binding, action);
    let Ok(Ok(ex::Response::ManagedRoundPreflight {
        refused: Some(detail),
    })) = clock::timeout(Duration::from_secs(3), answer).await
    else {
        return None;
    };
    let mut value = no("invalid_input");
    value["error"]["hint"] = json!(calls::rounds::input_hint(&detail));
    value["error"]["detail"] = json!(detail);
    Some(value)
}

async fn start(
    door: &Door,
    (action, mut args, op): (String, Value, String),
    wanted: Value,
    agent: Option<CallAgent>,
) -> Value {
    let (root, mode) = (&door.root, door.policy.mode);
    let parent = &door.binding.launch.session_id;
    let mut input = match input::parse(&action, wanted, &op) {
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
    if let Some(agent) = agent {
        input.account = agent.account;
        if input.preset.is_some() {
            input.chosen = agent.agent.map(Chosen::Agent);
        }
    }
    match asks::gate(root, parent, &op, &mut input, (&action, &mut args)) {
        Ok(gate) => {
            if let Some(answer) = asked(gate) {
                return answer;
            }
        }
        Err(_) => return uncertain(),
    }
    if let Some(answer) = preflight(door, &op, &input).await {
        return answer;
    }
    let limits = door.policy.limits;
    finish(
        door,
        calls::managed::start(root, parent, input, &action, args, op, limits).await,
    )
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
        let mut wanted = args.clone();
        let agent = match named_agent(&door, &action, &mut wanted) {
            Ok(agent) => agent,
            Err(code) => return no(code),
        };
        let route = agent.as_ref().and_then(|a| a.route.clone());
        let mut answer = start(&door, (action, args, op), wanted, agent).await;
        if let Some(route) = route {
            answer["matrix_route"] = route;
        }
        return answer;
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
            let Some(why) = e.downcast_ref::<calls::managed::NoSource>() else {
                return uncertain();
            };
            refused(why.0, why.1)
        }
        Err(e) if e.is::<No>() => no(match e.downcast_ref() {
            Some(No("agent_conflict", _)) => "agent_conflict",
            _ => agent_use::DENIED,
        }),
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
