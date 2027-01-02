//! The extensions of a Machine: one can be removed, as on the page, and the old
//! reads tell from the history of this service what was changed.
use super::{
    Door, Operation, Part, Write,
    errors::{Error, only_keys, text},
};
use serde_json::{Value, json};
use service_core::host::extension::agent::{Refusal, Wish};

pub(super) const PART: Part = Part {
    open: |_| true,
    operations: &[
        Operation {
            name: "plugins.install",
            write: true,
            input: "{machine:string,plugin:string,version:string,digest:string}; only a person installs an extension, in Settings under Manage extensions",
        },
        Operation {
            name: "plugins.uninstall_plan",
            write: true,
            input: "{machine:string,plugin:string}; prepares a plan that can be used once within ten minutes; removes nothing",
        },
        Operation {
            name: "plugins.uninstall",
            write: true,
            input: "{machine:string,plugin:string,body:{plan_id:string,confirm_active_sessions?:boolean}}; read uninstall_plan first. No session ends with an extension, so confirm_active_sessions changes nothing",
        },
    ],
    answer: |write| Box::pin(change(write)),
};

pub(super) const OPERATIONS: Operation = read(
    "plugins.operations",
    "{machine:string,plugin:string}; what was removed",
);
pub(super) const INSTALLS: Operation = read(
    "plugins.install_operations",
    "{machine:string,plugin:string}; what was installed",
);
pub(super) const HISTORY: Operation = read(
    "plugins.history",
    "{machine:string,plugin:string}; the last 32 of each kind",
);
pub(super) const RECEIPT: Operation = read(
    "plugins.machine_receipt",
    "{machine:string,plugin:string,operation:string}; what the Machine confirmed for a removal, as stored at confirmed_at_ms; the Machine is not asked again",
);

const fn read(name: &'static str, input: &'static str) -> Operation {
    Operation {
        name,
        write: false,
        input,
    }
}

fn refusal((code, detail): Refusal) -> Error {
    Error {
        code: code.into(),
        detail: Some(detail),
    }
}

async fn change(write: Write) -> Value {
    if write.name == "plugins.install" {
        return write.refused(refusal((
            "capability_disabled",
            "only a person installs an extension here, in Settings under Manage extensions".into(),
        )));
    }
    let (machine, plugin, wish) = match wish(&write.name, &write.input) {
        Ok(asked) => asked,
        Err(error) => return write.refused(error),
    };
    match write.door.root.reaches_all(write.caller()) {
        Ok(true) => {}
        Ok(false) => return write.refused("machine_scope_denied".into()),
        Err(_) => return write.refused("unavailable".into()),
    }
    let Some(peers) = write.door.peers.upgrade() else {
        return write.refused("unavailable".into());
    };
    let (root, order) = (&write.door.root, write.order(json!({})));
    let done = peers.change_extension(root, order, &machine, &plugin, wish);
    match done.await {
        Ok(()) => write.settled(None),
        Err(error) => write.refused(refusal(error)),
    }
}

fn wish(name: &str, input: &Value) -> Result<(String, String, Wish), Error> {
    let wish = match name {
        "plugins.uninstall_plan" => {
            only_keys(input, &["machine", "plugin"])?;
            Wish::Plan
        }
        _ => {
            only_keys(input, &["machine", "plugin", "body"])?;
            let body = &input["body"];
            only_keys(body, &["plan_id", "confirm_active_sessions"])?;
            if !matches!(
                body["confirm_active_sessions"],
                Value::Null | Value::Bool(_)
            ) {
                return Err(super::errors::argument(
                    "confirm_active_sessions must be true or false",
                ));
            }
            Wish::Uninstall(text(body, "plan_id")?.to_owned())
        }
    };
    let named = |key| text(input, key).map(str::to_owned);
    Ok((named("machine")?, named("plugin")?, wish))
}

fn history(door: &Door, input: &Value) -> Result<Value, Error> {
    let peers = door.peers.upgrade().ok_or("unavailable")?;
    peers
        .extension_history(text(input, "machine")?, text(input, "plugin")?)
        .map_err(refusal)
}

/// The operations of one kind, the last one first.
fn of_kind(all: &mut Value, kind: &str) -> Vec<Value> {
    let Value::Array(entries) = all["entries"].take() else {
        return Vec::new();
    };
    entries
        .into_iter()
        .filter(|entry| entry["kind"] == kind)
        .map(|mut entry| entry["operation"].take())
        .collect()
}

pub(super) fn whole(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["machine", "plugin"])?;
    history(door, input)
}

pub(super) fn removals(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["machine", "plugin"])?;
    let mut all = history(door, input)?;
    let rows = of_kind(&mut all, "uninstall");
    Ok(json!({"admission_enabled":all["admission"]["uninstall"],
        "requires_reconciliation":all["requires_reconciliation"],"operations":rows}))
}

pub(super) fn installs(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["machine", "plugin"])?;
    let mut all = history(door, input)?;
    let rows = of_kind(&mut all, "install");
    Ok(
        json!({"schema":"dravengarden.cowboy.plugin-install-history/v2",
        "admission_enabled":all["admission"]["install"],"execution_authorized":false,
        "requires_reconciliation":all["requires_reconciliation"],"operations":rows}),
    )
}

pub(super) fn confirmed(door: &Door, input: &Value) -> Result<Value, Error> {
    only_keys(input, &["machine", "plugin", "operation"])?;
    let id = text(input, "operation")?;
    let mut all = history(door, input)?;
    let found = of_kind(&mut all, "uninstall")
        .into_iter()
        .find(|row| row["operation_id"] == id)
        .ok_or("not_found")?;
    let receipt = &found["machine_receipt"];
    if receipt.is_null() {
        return Err(refusal((
            "unavailable",
            "the Machine confirmed nothing for this operation; it remains unchanged".into(),
        )));
    }
    Ok(json!({"operation_id":id,"reconciliation_performed":false,
        "source":"stored_answer","confirmed_at_ms":found["updated_at_ms"],
        "machine_observation":{"result":{"state":"found","receipt":{"outcome":receipt}}}}))
}
