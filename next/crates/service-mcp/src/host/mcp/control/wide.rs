//! Changes beside a single conversation: a call or a subagent that ends, the
//! folders, and a fresh look at the Machines and the limits. The routes of the
//! page carry them out. Who may ask is decided here, as in the old Matrix.
use super::{
    Operation, Part, Write,
    edits::{id, no},
    errors::{Error, argument, only_keys},
    page::{self, Ask},
    reads, sessions,
};
use serde_json::{Value, json};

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
            "sessions.call_cancel",
            "{session_id:string,call:string}; request cancellation of this exact managed call; observe terminal state",
        ),
        write(
            "sessions.cancel_subagent",
            "{session_id:string,subagent_session_id:string}; stop one subagent while the turn continues; only while it can be cancelled; observe its state",
        ),
        write(
            "folders.create",
            "{body:{name:string,parent?:string|null,defaults?:Record<string,string|null>}}; defaults keys: project,machine,runtime_machine,default_agent_id,provider,preset,review_directory,language_servers (on|off)",
        ),
        write(
            "folders.defaults_set",
            "{folder:string,body:{values:Record<string,string|null>,inherit?:string[]}}; keys: project,machine,runtime_machine,default_agent_id,provider,preset,review_directory,language_servers (on|off); null blocks inheritance; inherit removes override",
        ),
        write(
            "machines.refresh",
            "{machine:string}; the inventory of a connected Machine is always current here, so this only says whether it is connected",
        ),
        write(
            "projects.request",
            "{machine:string,body:{action:'list'}}; the projects of the Machine, in result. They are part of the deployed configuration here, so adopt, upsert, remove and discover are refused: a release changes them",
        ),
        write(
            "usage.refresh",
            "{account?:string}; asks for the limits of an account of usage.list again; no account asks for all. Shared cooldown per account",
        ),
    ],
    answer: |write| Box::pin(answer(write)),
};

async fn answer(write: Write) -> Value {
    let done = match write.name.as_str() {
        "sessions.call_cancel" | "sessions.cancel_subagent" => one_session(&write).await,
        "folders.create" | "folders.defaults_set" => folder(&write).await,
        "machines.refresh" => machine(&write).await,
        "projects.request" => projects(&write),
        _ => limits(&write).await,
    };
    done.unwrap_or_else(|refusal| refusal)
}

fn post(path: impl Into<String>, body: Value) -> Ask {
    Ask {
        path: path.into(),
        body: Some(body),
        reads: "",
        headers: Vec::new(),
    }
}

async fn one_session(write: &Write) -> Result<Value, Value> {
    let input = &write.input;
    let wrong = |error| sessions::wrong(write, error);
    let session = id(input, "session_id").map_err(|error| write.refused(error))?;
    sessions::target(write, &session)?;
    if write.name == "sessions.call_cancel" {
        only_keys(input, &["session_id", "call"]).map_err(wrong)?;
        let call = id(input, "call").map_err(wrong)?;
        let body = json!({"session":session,"call":call,"operation":write.domain});
        return Ok(page::change(write, post("/v1/calls/stop", body)).await);
    }
    only_keys(input, &["session_id", "subagent_session_id"]).map_err(wrong)?;
    let subagent = id(input, "subagent_session_id").map_err(wrong)?;
    let peers = write.door.peers.upgrade();
    let peers = peers.ok_or_else(|| write.refused("unavailable".into()))?;
    let found = peers.subagent(&write.door.root, &session, &subagent);
    let Some((worker, position, slot)) = found.map_err(|_| write.refused("unavailable".into()))?
    else {
        return Ok(write.rejected(no("this subagent cannot be cancelled now")));
    };
    let body = json!({"session":session,"operation":write.domain,
        "worker":worker,"position":position,"slot":slot});
    Ok(page::change(write, post("/v1/activity/stop", body)).await)
}

/// A folder holds sessions of every Machine, and so does an account.
pub(super) fn everywhere(write: &Write) -> Result<(), Value> {
    match write.door.root.reaches_all(write.caller()) {
        Ok(true) => Ok(()),
        Ok(false) => Err(write.refused("machine_scope_denied".into())),
        Err(_) => Err(write.refused("unavailable".into())),
    }
}

pub(super) fn settings(values: &Value) -> Result<Value, Error> {
    let values = values
        .as_object()
        .ok_or_else(|| argument("give the values as an object"))?;
    Ok(values
        .iter()
        .map(|(field, value)| match value {
            // Without a value the field inherits nothing.
            Value::Null => json!({"field":field}),
            value => json!({"field":field,"value":value}),
        })
        .collect())
}

async fn folder(write: &Write) -> Result<Value, Value> {
    everywhere(write)?;
    let change = match write.name.as_str() {
        "folders.create" => creation(write),
        _ => defaults(&write.input),
    };
    let change = change.map_err(|error| sessions::wrong(write, error))?;
    arranged(write, change).await
}

/// One change of the folders or of an order, through the route of the page.
pub(super) async fn arranged(write: &Write, change: Value) -> Result<Value, Value> {
    let body = json!({"operation":write.domain,"change":change});
    // The route only says that the form is wrong, not where.
    serde_json::from_value::<crate::generated::FolderAsk>(body.clone()).map_err(|_| {
        sessions::wrong(write, argument("check the names and values of the folder"))
    })?;
    Ok(page::change(write, post("/v1/folders", body)).await)
}

fn creation(write: &Write) -> Result<Value, Error> {
    only_keys(&write.input, &["body"])?;
    let body = &write.input["body"];
    only_keys(body, &["name", "parent", "defaults"])?;
    let number = write.domain.rsplit('-').next().unwrap_or_default();
    let id: String = "f-".chars().chain(number.chars().take(32)).collect();
    let mut change = json!({"tag":"create","id":id,"name":body["name"]});
    if !body["parent"].is_null() {
        change["parent"] = body["parent"].clone();
    }
    if let Some(values) = body.get("defaults") {
        change["defaults"] = settings(values)?;
    }
    Ok(change)
}

fn defaults(input: &Value) -> Result<Value, Error> {
    only_keys(input, &["folder", "body"])?;
    let body = &input["body"];
    only_keys(body, &["values", "inherit"])?;
    Ok(
        json!({"tag":"defaults","id":id(input, "folder")?,"values":settings(&body["values"])?,
        "inherit":body.get("inherit").cloned().unwrap_or_else(|| json!([]))}),
    )
}

/// Its own Machine, or any for a session that reaches all of them.
fn within(write: &Write) -> Result<String, Value> {
    let machine = id(&write.input, "machine").map_err(|error| sessions::wrong(write, error))?;
    let own = write.door.root.machine_at(write.caller());
    let own = own.map_err(|_| write.refused("unavailable".into()))?;
    if own.as_deref() != Some(machine.as_str()) {
        everywhere(write)?;
    }
    Ok(machine)
}

fn projects(write: &Write) -> Result<Value, Value> {
    let wrong = |error| sessions::wrong(write, error);
    let machine = within(write)?;
    only_keys(&write.input, &["machine", "body"]).map_err(wrong)?;
    let action = write.input["body"]["action"].as_str().unwrap_or_default();
    if matches!(action, "adopt" | "upsert" | "remove" | "discover") {
        return Ok(write.rejected(no(
            "projects are part of the deployed configuration here; a release changes them",
        )));
    }
    if write.input["body"] != json!({"action":"list"}) {
        return Err(wrong(argument(
            "body.action must be list, adopt, upsert, remove or discover",
        )));
    }
    let list = reads::projects(&write.door, &json!({"machine":machine}))
        .map_err(|error| write.refused(error))?;
    let receipt = json!({"status":"accepted","completion":"observe domain state","result":list});
    let stored = write.door.root.keep(&write.order(receipt));
    Ok(write.settled(stored.err()))
}

async fn machine(write: &Write) -> Result<Value, Value> {
    let wrong = |error| sessions::wrong(write, error);
    only_keys(&write.input, &["machine"]).map_err(wrong)?;
    let machine = within(write)?;
    let root = &write.door.root;
    let rows = page::get(&write.door, "/v1/settings/machines").await;
    let rows = rows.map_err(|error| write.refused(error))?;
    let row = rows["machines"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["machine"] == machine))
        .ok_or_else(|| write.refused("not_found".into()))?;
    if row["connected"] != true {
        return Ok(write.rejected(no("the Machine is not connected")));
    }
    let receipt = json!({"status":"accepted","completion":"observe domain state"});
    let stored = root.keep(&write.order(receipt));
    Ok(write.settled(stored.err()))
}

/// The provider decides which route asks. Reading changes no policy, so every
/// session may do it.
async fn limits(write: &Write) -> Result<Value, Value> {
    let wrong = |error| sessions::wrong(write, error);
    only_keys(&write.input, &["account"]).map_err(wrong)?;
    let wanted = write.input.get("account");
    let wanted = wanted.map(|_| id(&write.input, "account")).transpose();
    let wanted = wanted.map_err(wrong)?;
    let asks: Vec<_> = write
        .door
        .root
        .account_labels()
        .into_iter()
        .filter(|(label, _)| wanted.as_ref().is_none_or(|wanted| wanted == label))
        .filter_map(|(label, provider)| {
            let way = match provider.as_str() {
                "codex" => "usage",
                "antigravity" => "limits",
                _ => return None,
            };
            let ask = post(format!("/v1/settings/{way}/{label}"), json!({}));
            Some((label, ask))
        })
        .collect();
    if asks.is_empty() {
        return Err(write.refused("not_found".into()));
    }
    Ok(page::changes(write, asks).await)
}
