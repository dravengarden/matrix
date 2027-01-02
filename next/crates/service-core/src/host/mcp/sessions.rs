//! Same-owner observations. The Machine admits the worker, then we check
//! the exact launch again in the transaction that reads the target.
use super::{
    Ask, Door, Family, Mode,
    answer::{ok, refused},
};
use anyhow::{Context, ensure};
use machine_link::{Session, View};
use rusqlite::{OptionalExtension, Transaction};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

mod json_reads;
mod protocol;
pub mod recorded;
mod storage;
pub(super) use storage::caller;
#[cfg(any(test, feature = "mcp-fixture"))]
pub mod tests;
use protocol::{arg_chars, arg_u64, explicit_arg, optional_bool, page_limit};

pub const FAMILY: Family = Family {
    operations: &[
        "sessions.info",
        "sessions.list",
        "sessions.history",
        "sessions.event",
        "sessions.events",
        "sessions.search",
        "sessions.usage",
        "sessions.queue",
        "sessions.drafts",
        "sessions.message",
    ],
    receipts: None,
    open: |door| door.policy.mode != Mode::List,
    answer: |door, ask| {
        Box::pin(async move {
            tokio::task::spawn_blocking(move || answer(door, ask))
                .await
                .unwrap_or_else(|_| super::answer::no("unavailable"))
        })
    },
};

/// The reads of the agent's own session. They share the reader; the session
/// comes from the binding.
pub fn own(door: Door, ask: Ask) -> Value {
    let result = door
        .root
        .journal()
        .read_with(|tx| {
            if !storage::own(tx, &door.binding)? {
                return Ok(Err("not_found".into()));
            }
            let owner = String::new();
            let id = &door.binding.launch.session_id;
            Ok(Reader { tx, owner }.read_own(id, &ask.action, &ask.arguments))
        })
        .unwrap_or_else(|_| Err("unavailable".into()));
    finish(&ask, result)
}

fn answer(door: Door, ask: Ask) -> Value {
    let result = door
        .root
        .journal()
        .read_with(|tx| {
            let Some(owner) = storage::caller(tx, &door.binding)? else {
                return Ok(Err("not_found".into()));
            };
            Ok(Reader { tx, owner }.read(&ask.action, ask.arguments.clone()))
        })
        .unwrap_or_else(|_| Err("unavailable".into()));
    finish(&ask, result)
}

fn finish(ask: &Ask, result: Result<Value, String>) -> Value {
    match result {
        Ok(value) => ok(value),
        Err(error) => protocol::failure(&ask.action, &ask.arguments.to_string(), &error),
    }
}

pub struct Reader<'a> {
    pub(super) tx: &'a Transaction<'a>,
    pub(super) owner: String,
}

struct Envelope {
    seq: u64,
    event: Event,
}

// Only the old public event fields, never private Machine frames or command IDs.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Event {
    Update {
        update: Value,
    },
    PermissionRequest {
        request_id: String,
        tool_call: Value,
        options: Value,
    },
    PermissionResolved {
        request_id: String,
        option_id: Option<String>,
    },
    Lifecycle {
        status: String,
        detail: Option<String>,
    },
    TurnEnd {
        stop_reason: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        usage: Option<Value>,
    },
}

fn canonical_digest(value: &Value) -> String {
    let mut sorted = value.clone();
    sorted.sort_all_objects();
    format!("sha256:{:x}", Sha256::digest(sorted.to_string().as_bytes()))
}

fn available<T>(result: anyhow::Result<T>) -> Result<T, String> {
    result.map_err(|_| "unavailable".into())
}
