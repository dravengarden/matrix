//! The reads of the old catalogue that came before a new session or a message:
//! the projects, the agents, the placements and the receipt of a delivery.
use super::{
    Door, Operation, cache, diagnostics,
    errors::{Error, only_keys, text},
    evals, looks, page,
};
use serde_json::{Value, json};

type Answer = fn(&Door, &Value) -> Result<Value, Error>;

pub(super) const ALL: &[(Operation, Answer)] = &[
    (
        Operation {
            name: "operations.receipt",
            write: false,
            input: "{operation:string}; full durable result for this parent; select/paginate large results",
        },
        receipt,
    ),
    (super::queue::OPTIONS, super::queue::options),
    (
        Operation {
            name: "queue.delivery_receipt",
            write: false,
            input: "{session_id:string,operation:string}; the receipt of your message to that session, without resending",
        },
        delivery,
    ),
    (
        Operation {
            name: "projects.workspaces",
            write: false,
            input: "{}; registered New Session choices. value is a cwd and machine a machine_id for sessions.create",
        },
        workspaces,
    ),
    (
        Operation {
            name: "projects.list",
            write: false,
            input: "{machine:string}",
        },
        projects,
    ),
    (
        Operation {
            name: "agents.list",
            write: false,
            input: "{}; owner Agents and revision",
        },
        agents,
    ),
    (
        Operation {
            name: "sessions.placements",
            write: false,
            input: "{}; a session runs on the Machine of its project, there is no other placement",
        },
        placements,
    ),
    (super::plugins::OPERATIONS, super::plugins::removals),
    (super::plugins::INSTALLS, super::plugins::installs),
    (super::plugins::HISTORY, super::plugins::whole),
    (super::plugins::RECEIPT, super::plugins::confirmed),
];

/// The ones that the page answers.
pub(super) const PAGES: &[&[(Operation, page::Read)]] =
    &[diagnostics::READS, evals::READS, looks::READS, cache::READS];

/// Without an input it is asked for everything.
pub(super) async fn answer(door: &Door, name: &str, input: &Value) -> Result<Value, Error> {
    let nothing = json!({});
    let input = if input.is_null() { &nothing } else { input };
    if let Some((_, answer)) = ALL.iter().find(|(op, _)| op.name == name) {
        return answer(door, input);
    }
    let mut asked = PAGES.iter().flat_map(|part| part.iter());
    let (_, read) = asked
        .find(|(op, _)| op.name == name)
        .ok_or("unknown_operation")?;
    page::owner(door)?;
    read(door.clone(), input.clone()).await
}

fn kept(door: &Door, operation: &str) -> Result<Option<Value>, Error> {
    let caller = &door.binding.launch.session_id;
    let found = door.root.operation(caller, operation);
    Ok(found
        .map_err(|_| "unavailable")?
        .map(|(_, receipt)| receipt))
}

fn receipt(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["operation"])?;
    Ok(kept(door, text(input, "operation")?)?.unwrap_or_else(super::unknown))
}

fn delivery(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["session_id", "operation"])?;
    let session = text(input, "session_id")?;
    kept(door, text(input, "operation")?)?
        .filter(|receipt| receipt["target"] == session)
        .ok_or_else(|| "not_found".into())
}

fn workspaces(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &[])?;
    let rows = door.sources.projects.iter().map(
        |p| json!({"value":p["path"],"label":p["project"],"help":p["path"],"machine":p["machine"]}),
    );
    Ok(rows.collect())
}

pub(super) fn projects(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["machine"])?;
    let machine = text(input, "machine")?;
    let rows: Vec<_> = door
        .sources
        .projects
        .iter()
        .filter(|p| p["machine"] == machine)
        .map(|p| json!({"id":p["project"],"display_name":p["project"],"canonical_path":p["path"]}))
        .collect();
    if rows.is_empty() {
        return Err("not_found".into());
    }
    Ok(json!({"managed":true,"projects":rows}))
}

fn agents(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &[])?;
    let caller = &door.binding.launch.session_id;
    let agents = door.root.own_agents(caller).map_err(|_| "unavailable")?;
    Ok(json!({"agents":agents}))
}

fn placements(_: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &[])?;
    Ok(json!({"enabled":false,"default_runtime_machine_id":null}))
}
