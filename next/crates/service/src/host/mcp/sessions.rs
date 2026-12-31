//! Same-owner observations. The Machine admits the worker, then we check
//! the exact launch again in the transaction that reads the target.
use super::{
    Ask, Door, Family, Mode,
    answer::{ok, refused},
    help::{SDK_HEADER, SESSION_TYPES, SESSION_VIEW, TEXT_TYPES, Topic, declared},
};
use anyhow::{Context, ensure};
use machine_link::{Session, View};
use rusqlite::{OptionalExtension, Transaction};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

mod json_reads;
mod protocol;
mod storage;
pub(super) use storage::caller;
#[cfg(test)]
pub(super) mod tests;
use protocol::{arg_chars, arg_u64, explicit_arg, optional_bool, page_limit};

pub(super) const FAMILY: Family = Family {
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
pub(super) fn own(door: Door, ask: Ask) -> Value {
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

pub(super) struct Reader<'a> {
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

pub(super) const TOPIC: Topic = Topic {
    name: "sessions",
    open: FAMILY.open,
    value: |door| json!({"types":declared(door, "sessions", SDK)}),
    actions: |_| String::new(),
    cards: &[("sessions.event", |_| {
        "// await matrix.sessions.event(id, seq, {path?, describe?, offset?, chars?, limit?, expected?})\n\
        // Inspect raw JSON of a visible session: event(id, seq) without path describes the root shape.\n\
        // Then pass a string JSON pointer in path (e.g. '/update/content/text') with offset/chars (default 1000, max 4000).\n\
        // Objects/arrays page with offset/limit; use describe:true for shape. Continue from page.range.next; expected:revision detects changes.\n".into()
    })],
};

pub(super) const SDK: &[&str] = &[SDK_HEADER, TEXT_TYPES, SESSION_VIEW, SESSION_TYPES, METHODS];

const METHODS: &str = r#"
export interface Cowboy {
  sessions: { // same owner; id order; default50/max200; live pages; after=next
    list(q?:{after?:string;status?:string;limit?:number;query?:string;provider?:string;machine?:string;workspace?:string}):Promise<{sessions:SessionView[];next:string|null}>;
    info(id: string):Promise<SessionView>;
    usage(id: string):Promise<SessionUsageView>;
    queue(id: string, q?: MessageQuery):Promise<Message[]>;
    drafts(id: string, q?: MessageQuery):Promise<Message[]>;
    message(id: string, message_id: string, q?: TextWindow):Promise<Message>;
    events(id: string, q?: EventQuery):Promise<EventPage>;
    history(id: string, q?: Omit<EventQuery,"after">):Promise<HistoryPage>;
    event(id:string, seq:Seq, q?:EventDetailQuery):Promise<EventDetail>;
    search(id:string, q:SearchQuery):Promise<SearchPage>;
  };
}
"#;
