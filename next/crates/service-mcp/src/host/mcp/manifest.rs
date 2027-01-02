//! The operations as one Blitz v2 manifest with limits, and the status.
//! Both are those of the old Matrix. Its manifest also carried the list of
//! the resident tools (`resident_discovery`). Here only the worker has that
//! list, and the service does not guess it.
use super::{
    Door, FAMILIES, Mode,
    answer::no,
    calls, control,
    help::{self, API_VERSION, READ_OPERATIONS},
    sessions,
};
use serde_json::{Value, json};
use service_core::host::mcp::Ask;
use sha2::{Digest as _, Sha256};
use std::collections::BTreeMap;

const PROTOCOL: &str = "2";
/// The first Machine whose relay carries an operation ID (`AGENT_CONTROL_PROTOCOL_VERSION`).
const CONTROL_PROTOCOL: u16 = 32;
const PROGRAM_CALLS: u64 = 16;
const REPLY_BYTES: u64 = 256 * 1024;
const LOAD_BYTES: u64 = 14_336;

fn effects(name: &str) -> (bool, bool, bool) {
    // (requires_confirmation, long_running, external_effects)
    match name {
        "calls.start" | "review.start" => (false, true, true),
        "calls.cancel" => (false, false, true),
        "automations.check" => (false, false, false),
        "control.apply" => (true, false, true),
        name if name.starts_with("automations.") => (false, false, true),
        name if name.starts_with("accounts.") => (true, true, true),
        _ => (false, false, false),
    }
}

/// The literal reads of skills need their argument; the others have a topic.
fn input(name: &str) -> Value {
    let (key, more) = match name {
        "skills.list" => return json!({"type":"object","additionalProperties":false}),
        "skills.get" | "skills.read" => ("uri", false),
        "skills.config" => ("group", false),
        "skills.load" => ("id", false),
        "skills.prompt" => ("name", true),
        _ => return json!({"type":"object","additionalProperties":true}),
    };
    let mut properties = json!({(key):{"type":"string"}});
    if more {
        properties["args"] = json!({"type":"object","additionalProperties":false,
            "properties":{"request":{"type":"string"}}});
    }
    json!({"type":"object","additionalProperties":false,"properties":properties,"required":[key]})
}

fn declared(name: &str) -> Value {
    let open = json!({"type":"object","additionalProperties":true});
    let read = READ_OPERATIONS.contains(&name);
    let domain = FAMILIES
        .iter()
        .find(|family| family.operations.contains(&name))
        .and_then(|family| family.receipts)
        .filter(|_| !read)
        .unwrap_or_else(|| name.split('.').next().unwrap_or(name));
    let mut value = json!({
        "name":name,"kind":if read { "read" } else { "action" },
        "summary":if read { format!("Read Matrix {name} state.") } else { format!("Execute scoped Matrix action {name}.") },
        "input":input(name),"output":open,"numeric":{},"scope":{"resource":domain},
        "budgets":{"max_rows":if read { 2000 } else { PROGRAM_CALLS },
            "max_bytes":if name == "skills.load" { LOAD_BYTES } else { REPLY_BYTES },"timeout_ms":60_000}
    });
    if !read {
        let (requires_confirmation, long_running, external_effects) = effects(name);
        value["action"] = json!({"guarantee":"none","domain":domain,"staged":false,
            "requires_confirmation":requires_confirmation,"long_running":long_running,
            "external_effects":external_effects});
    }
    value
}

/// The snapshot and the digest of its canonical JSON: the keys are sorted,
/// because a JSON object here is a sorted map.
fn snapshot(door: &Door, revision: &str) -> (Value, String) {
    let mut names = help::offered(door);
    names.sort_unstable();
    names.dedup();
    let operations: Vec<_> = names.into_iter().map(declared).collect();
    let snapshot = json!({
        "manifest_version":PROTOCOL,"api":API_VERSION,
        "server":{"name":"matrix","revision":revision},
        "operations":operations,
    });
    let digest = format!("sha256:{:x}", Sha256::digest(snapshot.to_string()));
    (snapshot, digest)
}

pub(super) fn topic(door: &Door, revision: &str) -> Value {
    let (manifest, digest) = snapshot(door, revision);
    let mut topics = BTreeMap::<&str, [u64; 2]>::new();
    for op in manifest["operations"].as_array().into_iter().flatten() {
        let name = op["name"].as_str().unwrap_or_default();
        let kind = usize::from(op["kind"] != "read");
        topics
            .entry(name.split('.').next().unwrap_or(name))
            .or_default()[kind] += 1;
    }
    let index: Vec<_> = topics
        .iter()
        .map(|(topic, [reads, actions])| json!({"topic":topic,"reads":reads,"actions":actions}))
        .collect();
    json!({"manifest_revision":digest,"help":{"index":index,"manifest":manifest},
        "sdk":help::read_types(door)})
}

/// This session in one call, without a program.
pub(super) fn status(door: Door) -> Value {
    let mode = door.policy.mode;
    let revision = help::revision(&door);
    let ask = Ask {
        action: "session.info".into(),
        arguments: json!({}),
        operation: None,
    };
    let session = sessions::own(door.clone(), ask);
    if session["state"] != "ok" {
        return no("not_found");
    }
    let writes = (control::FAMILY.open)(&door)
        && (door.root.controls(&door.binding.launch.session_id)).unwrap_or(false);
    json!({
        "schema":1,"state":"ok","api":API_VERSION,"revision":revision,
        "blitz_manifest_revision":snapshot(&door, &revision).1,
        "actions":true,"session":session["value"],
        "calls":{"enabled":(calls::FAMILY.open)(&door) && mode != Mode::List},
        "list_only":mode == Mode::List,"reviews":mode == Mode::Reviews,
        "control":{"writes":writes,"minimum_execution_protocol":CONTROL_PROTOCOL},"peer_wait_limit_ms":control::WAIT_LIMIT_MS,
    })
}
