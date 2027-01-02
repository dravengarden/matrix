//! What is left of the old names sessions.* and tools.*: a new conversation, the
//! last prompt again, the planned update, hidden calls and narrower tools.
use super::{
    Operation, Part, Write,
    edits::{ids, no, plain, session},
    errors::{Error, argument, only_keys},
    patient, sessions,
};
use serde_json::{Value, json};
use service_wire::preferences::{SessionPolicy, ToolRead};

const fn write(name: &'static str, input: &'static str) -> Operation {
    Operation {
        name,
        write: true,
        input,
    }
}

pub(super) const PART: Part = Part {
    open: |door| door.root.acts_on_sessions(),
    operations: &[
        write(
            "sessions.reset",
            "{session_id:string}; destructive: clears conversation context",
        ),
        write(
            "sessions.retry",
            "{session_id:string}; explicitly repeats the last prompt if it ended without an answer. Nothing else may run or wait there",
        ),
        write(
            "sessions.update_policy",
            "{session_id:string,body:{enabled?:boolean,when_idle?:boolean}}; enabled: move to each installed release by itself; when_idle: move to the one of sessions.reload_plan once it rests, or take that back",
        ),
        write(
            "sessions.calls_dismiss",
            "{session_id:string,body:{call_ids:string[],dismissed:boolean}}; hide at most 100 ended calls; false restores them; keeps results and admission receipts",
        ),
        write(
            "sessions.acknowledge_uncertain_effect",
            "{session_id:string,body:{sequence:number}}; deprecated compatibility no-op: uncertain target effects no longer park session queues",
        ),
        write(
            "sessions.sol_delegation_set",
            "{session_id:string,body:{revision:number,enabled:boolean}}; retired; rejects new IDs (operation_retired)",
        ),
        write(
            "tools.session_set",
            "{session_id:string,body:{memory?:{tools?:boolean,recall?:boolean},calls?:{enabled?:boolean,targets?:string[],default?:string,max_per_turn?:number}}}; replaces the own rules of the session; tools.session supplies them. It can only take something away (tools_widening_denied)",
        ),
        write(
            "tools.defaults_set",
            "{provider:string,body:{settings:object|null}}; the owner sets shared defaults in the app (tools_widening_denied)",
        ),
    ],
    answer: |write| Box::pin(answer(write)),
};

async fn answer(write: Write) -> Value {
    if write.name == "tools.defaults_set" {
        return write.refused("tools_widening_denied".into());
    }
    if write.name == "sessions.sol_delegation_set" {
        return retired(&write);
    }
    let session = match session(&write) {
        Ok(session) => session,
        Err(refusal) => return refusal,
    };
    match write.name.as_str() {
        "sessions.reset" | "sessions.retry" => again(&write, &session).await,
        "sessions.update_policy" => update(&write, &session).await,
        "sessions.calls_dismiss" => dismiss(&write, &session).await,
        "tools.session_set" => tools(&write, &session).await,
        _ => acknowledge(&write),
    }
}

/// The state of the old switch, which no session here ever had.
fn retired(write: &Write) -> Value {
    let body = &write.input["body"];
    if write.input["session_id"] != write.caller() {
        return write.refused("not_owner".into());
    }
    if only_keys(body, &["revision", "enabled"]).is_err()
        || !body["enabled"].is_boolean()
        || !body["revision"].is_u64()
    {
        return write.refused(argument("give revision and enabled"));
    }
    write.rejected(json!({"status":"rejected","error":"operation_retired"}))
}

fn acknowledge(write: &Write) -> Value {
    let body = &write.input["body"];
    if only_keys(body, &["sequence"]).is_err() || !body["sequence"].is_u64() {
        return sessions::wrong(write, argument("sequence must be a number"));
    }
    write.rejected(json!({"status":"accepted","http_status":200,
        "result":{"acknowledged":true,"uncertain_effects":[]}}))
}

async fn again(write: &Write, session: &str) -> Value {
    if session == write.caller() {
        return sessions::wrong(write, "would_interrupt_caller".into());
    }
    if let Err(error) = only_keys(&write.input, &["session_id"]) {
        return sessions::wrong(write, error);
    }
    let root = &write.door.root;
    let mut order = plain(write);
    let done = if write.name == "sessions.reset" {
        patient(|| async { root.clear_now(session, &write.domain, &order) }).await
    } else {
        order.plain = false;
        patient(|| root.repeat_last(session, &write.domain, &order)).await
    };
    sessions::settle(write, done, no)
}

async fn update(write: &Write, session: &str) -> Value {
    let body = &write.input["body"];
    let parsed = only_keys(&write.input, &["session_id", "body"])
        .and_then(|()| only_keys(body, &["enabled", "when_idle"]))
        .and_then(|()| match (&body["enabled"], &body["when_idle"]) {
            (Value::Bool(on), Value::Null) => Ok((Some(*on), None)),
            (Value::Null, Value::Bool(on)) => Ok((None, Some(*on))),
            _ => Err(argument("give either enabled or when_idle as a boolean")),
        });
    let plan = match parsed {
        Ok(plan) => plan,
        Err(error) => return sessions::wrong(write, error),
    };
    let mut order = write.order(json!({"status":"accepted","http_status":200}));
    order.plain = true;
    let root = &write.door.root;
    let done = patient(|| async { root.plan_update(session, &write.domain, &order, plan) }).await;
    sessions::settle(
        write,
        done,
        |said| json!({"status":"rejected","http_status":409,"result":said}),
    )
}

async fn dismiss(write: &Write, session: &str) -> Value {
    let body = &write.input["body"];
    let parsed = only_keys(body, &["call_ids", "dismissed"])
        .and_then(|()| ids(body, "call_ids"))
        .and_then(|calls| {
            let on = body["dismissed"]
                .as_bool()
                .ok_or_else(|| argument("dismissed must be a boolean"))?;
            if calls.is_empty() || calls.len() > 100 {
                return Err(argument("call_ids takes 1 to 100 ids"));
            }
            Ok((calls, on))
        });
    let (calls, on) = match parsed {
        Ok(parsed) => parsed,
        Err(error) => return sessions::wrong(write, error),
    };
    let mut order = write.order(json!({"status":"accepted","http_status":200}));
    order.plain = true;
    let root = &write.door.root;
    let done =
        patient(|| async { root.dismiss_now(session, &write.domain, &order, calls.clone(), on) })
            .await;
    sessions::settle(
        write,
        done,
        |said| json!({"status":"rejected","http_status":409,"result":said}),
    )
}

/// The rules of this service in the shape of the old override.
fn rules(body: &Value) -> Result<Option<Value>, Error> {
    only_keys(body, &["schema", "memory", "calls"])?;
    let nothing = json!({});
    let part = |key: &str, allowed: &[&str]| -> Result<Value, Error> {
        let part = body.get(key).unwrap_or(&nothing);
        only_keys(part, allowed)?;
        Ok(part.clone())
    };
    let memory = part("memory", &["tools", "recall"])?;
    if body["calls"].get("review").is_some() {
        return Err(argument(
            "calls.review is not here yet: it orders Claude and GPT reviewers, and no Claude is connected to this Matrix so far. Until then the order of the owner counts for all sessions, see skills.config review. Nothing was changed",
        ));
    }
    let calls = part("calls", &["enabled", "targets", "default", "max_per_turn"])?;
    let mut rules = json!({});
    for (from, key, to) in [
        (&memory, "tools", "memory_tools"),
        (&memory, "recall", "memory_recall"),
        (&calls, "enabled", "enabled"),
        (&calls, "default", "preferred"),
        (&calls, "max_per_turn", "per_turn"),
    ] {
        if !from[key].is_null() {
            rules[to] = from[key].clone();
        }
    }
    if let Some(targets) = calls.get("targets").filter(|t| !t.is_null()) {
        rules["targets"] = targets
            .as_array()
            .ok_or_else(|| argument("targets must be an array of providers"))?
            .iter()
            .map(|t| t.get("agent").unwrap_or(t).clone())
            .collect();
    }
    Ok((rules != json!({})).then_some(rules))
}

async fn tools(write: &Write, session: &str) -> Value {
    let root = &write.door.root;
    let read = |change| ToolRead {
        session: session.into(),
        change,
    };
    let rules = match only_keys(&write.input, &["session_id", "body"])
        .and_then(|()| rules(&write.input["body"]))
        .and_then(|rules| {
            rules
                .map(serde_json::from_value)
                .transpose()
                .map_err(|_| argument("a rule has a wrong type"))
        }) {
        Ok(rules) => rules,
        Err(error) => return sessions::wrong(write, error),
    };
    let mut order = write.order(json!({"status":"accepted","http_status":200,
        "next":"Read tools.session for the rules that count now."}));
    order.plain = true;
    let done = patient(|| async {
        let now = root.session_tools(write.caller(), read(None), None)?;
        let change = SessionPolicy {
            rules: rules.clone(),
            ..now
        };
        root.session_tools(write.caller(), read(Some(change)), Some(&order))?;
        Ok(())
    })
    .await;
    if let Err(error) = &done {
        let said = error.to_string();
        match said.as_str() {
            "recent sign-in required" => return write.refused("tools_widening_denied".into()),
            "stale settings" | "unsupported override" | "session unavailable" => {
                return write.rejected(json!({"status":"rejected","http_status":409,
                    "result":said}));
            }
            _ => {}
        }
    }
    sessions::settle(write, done, no)
}
