//! control.apply {name, input}: the old catalogue of control operations.
//! Each group of names is one part with its own file.
mod queue;
mod sessions;

use super::{
    Ask, Door, Family, Reply,
    answer::no,
    help::{Topic, declared},
};
use serde_json::json;

pub(super) struct Part {
    /// The names that `control.apply` accepts for this part.
    names: &'static [&'static str],
    /// Gets the whole request; `arguments` is still `{name, input}`.
    answer: fn(Door, Ask) -> Reply,
}

const PARTS: &[Part] = &[queue::PART, sessions::PART];

pub(super) const FAMILY: Family = Family {
    operations: &["control.apply"],
    receipts: None,
    open: |_| offered().next().is_some(),
    answer: |door, ask| {
        let name = ask.arguments["name"].as_str().unwrap_or_default();
        match PARTS.iter().find(|part| part.names.contains(&name)) {
            Some(part) => (part.answer)(door, ask),
            None => Box::pin(async { no("unsupported_action") }),
        }
    },
};

fn offered() -> impl Iterator<Item = &'static str> {
    PARTS.iter().flat_map(|part| part.names).copied()
}

const DOMAINS: &[&str] = &[
    "sessions",
    "queue",
    "drafts",
    "configuration",
    "tools",
    "folders",
    "usage",
    "machines",
    "projects",
    "plugins",
    "diagnostics",
    "sync",
];

pub(super) const TOPIC: Topic = Topic {
    name: "control",
    open: FAMILY.open,
    value: |door| {
        let domains: Vec<_> = DOMAINS
            .iter()
            .filter(|domain| offered().any(|name| name.split('.').next() == Some(domain)))
            .collect();
        json!({"types":declared(door, "control", &[SDK]),"domains":domains})
    },
    actions: |_| {
        let mut text = String::new();
        if offered().any(|name| name == "sessions.delegate") {
            text.push_str(DELEGATE);
        }
        text.push_str(APPLY);
        text
    },
    cards: &[],
};

const DELEGATE: &str = r#"// Isolated worktree edits: control.apply {name:"sessions.delegate",input};
//   control.describe("sessions.delegate"); wait_ms_before_async for tasks under a minute.
"#;
const APPLY: &str = "// control.apply: {name:string,input:object}; discover via matrix.control.list(domain)/describe(name).\n";
const SDK: &str = r#"
export interface Cowboy {
 control: {
  list(domain?:string):Promise<unknown>; // small catalog; no payloads or schemas
  describe(name:string):Promise<unknown>; // exact operation input, authority and receipt contract
  read(name:string,input?:object,selection?:{path?:string;offset?:number;limit?:number;chars?:number;describe?:boolean}):Promise<unknown>;
 };
}
// Writes: matrix_execute({action:'control.apply',operation,arguments:{name,input}}).
// Reads cannot invoke writes. Same operation + identical input never submits twice.
// Receipts: matrix_receipt({domain:'control',operation}). Pending/unknown needs observation,
// never an automatic new operation. Domain admission does not prove asynchronous completion.
// Prefer MCP for Matrix state and control. CLI remains a supported fallback when the
// live MCP capability is unavailable; do not repeatedly reload help at the same revision.
"#;
