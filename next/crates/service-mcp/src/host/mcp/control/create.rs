//! `sessions.create`: a new session for the owner of the caller.
use super::{
    Operation, Part, Write,
    errors::{Error, argument, only_keys},
    notice, patient,
};
use crate::join::{
    control::{
        acts, again,
        create::{No, Wanted},
    },
    present::NoRoom,
};
use serde_json::{Value, json};

pub(super) const PART: Part = Part {
    open: |door| door.root.creates_sessions(),
    operations: &[Operation {
        name: "sessions.create",
        write: true,
        input: CREATE,
    }],
    answer: |write| Box::pin(create(write)),
};

// The old text without the wait command of the CLI and what is not here.
const CREATE: &str = "{body:{agent?:string,overrides?:{effort?:string},provider?:string,provider_account_id?:string,machine_id?:string,cwd?:string,runtime_machine_id?:string,folder_id?:string,preset?:string,title?:string,initial_prompt?:string,context_sources?:string[]},notify?:boolean,wait_ms_before_async?:integer}; creates an owned ordinary session on a managed worktree; optional same-owner context links, never copied credentials or native history. machine_id and cwd (a project) default to yours. Without folder_id the session is filed beside you in the Sessions list: your folder (or the top level), right after you and your earlier spawns, in creation order; an explicit folder_id (\"\" is the top level) wins; missing fields inherit its defaults. title (text, trimmed, not empty) replaces the title otherwise derived from initial_prompt. notify:true (requires initial_prompt) queues one [Matrix] notice into this session when that first prompt's turn ends, plus a no-activity reminder after 30 min: end your turn instead of polling. wait_ms_before_async requires notify:true; eligible callers can receive the result inline before the watch falls back to its notice";

const BODY: &[&str] = &[
    "agent",
    "overrides",
    "provider",
    "provider_account_id",
    "machine_id",
    "cwd",
    "runtime_machine_id",
    "folder_id",
    "preset",
    "title",
    "initial_prompt",
    "context_sources",
];

fn wanted(body: &Value) -> Result<Wanted, Error> {
    only_keys(body, BODY)?;
    let text = |of: &Value, key: &str| match &of[key] {
        Value::Null => Ok(None),
        Value::String(text) => Ok(Some(text.clone())),
        _ => Err(argument(format!("{key} must be a string"))),
    };
    let overrides = &body["overrides"];
    if !overrides.is_null() {
        only_keys(overrides, &["effort"])?;
    }
    let sources = match &body["context_sources"] {
        Value::Null => None,
        list => Some(
            list.as_array()
                .into_iter()
                .flatten()
                .map(|id| id.as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()
                .filter(|_| list.is_array())
                .ok_or_else(|| argument("context_sources must be an array of session IDs"))?,
        ),
    };
    Ok(Wanted {
        delegation: None,
        role: None,
        risk: None,
        route_preset: None,
        agent: text(body, "agent")?,
        effort: text(overrides, "effort")?,
        provider: text(body, "provider")?,
        account: text(body, "provider_account_id")?,
        preset: text(body, "preset")?,
        project: text(body, "cwd")?,
        machine: text(body, "machine_id")?,
        runtime: text(body, "runtime_machine_id")?,
        folder: text(body, "folder_id")?,
        title: text(body, "title")?,
        sources,
        // Without a text there is no first turn.
        first: text(body, "initial_prompt")?.filter(|text| !text.trim().is_empty()),
    })
}

/// The agent that goes on with a session: `of` has its project and Machine.
pub(super) fn wanted_target(body: &Value, of: (Option<String>, String)) -> Result<Wanted, Error> {
    let keys = [
        "provider",
        "provider_account_id",
        "machine_id",
        "cwd",
        "runtime_machine_id",
        "preset",
    ];
    let mut named = json!({});
    for key in keys {
        named[key] = body[key].clone();
    }
    let mut wanted = wanted(&named)?;
    if wanted.provider.is_none() {
        return Err(argument("provider is required"));
    }
    wanted.project = wanted.project.or(of.0);
    wanted.machine = wanted.machine.or(Some(of.1));
    Ok(wanted)
}

async fn create(write: Write) -> Value {
    if let Err(error) = only_keys(&write.input, &["body", "notify", "wait_ms_before_async"]) {
        return write.refused(error);
    }
    let wanted = match wanted(&write.input["body"]) {
        Ok(wanted) => wanted,
        Err(error) => return write.refused(error),
    };
    let notify = match notice(&write, wanted.first.is_some()) {
        Ok(notify) => notify,
        Err(receipt) => return write.rejected(receipt),
    };
    spawn(write, wanted, notify, None).await
}

/// `task`: what the caller calls the work that it delegates.
pub(super) async fn spawn(
    write: Write,
    wanted: Wanted,
    notify: bool,
    task: Option<String>,
) -> Value {
    let root = write.door.root.clone();
    let ready = match root.prepare_session(write.caller(), &write.domain, &wanted) {
        Ok(ready) => ready,
        Err(error) => {
            return match error.downcast::<No>() {
                Ok(No(acts::PERSON_ONLY, _)) => write.rejected(json!({"status":"rejected",
                    "error":acts::PERSON_ONLY,
                    "message":"This provider is closed for sessions that another session creates in the new Matrix. Only a person can start it."})),
                Ok(No(code, detail)) => write.refused(Error {
                    code: code.into(),
                    detail,
                }),
                Err(_) => write.refused("unavailable".into()),
            };
        }
    };
    if task.is_some() && wanted.delegation.is_none() {
        return write.refused("unavailable".into());
    }
    let result = ready.result();
    let mut receipt = json!({"status":"accepted","http_status":201,"result":result});
    if let Some(task) = task {
        receipt["task_id"] = json!(task);
    }
    if notify {
        receipt["prompt"] = result["initial_prompt_id"].clone();
        receipt["target"] = result["session_id"].clone();
        receipt["next"] = json!(super::NEXT_NOTICE);
    }
    let mut order = write.order(receipt);
    if notify {
        let waits = write.input.get("wait_ms_before_async").is_some();
        write.watch(&mut order, waits);
    }
    let Err(error) = patient(|| root.create_session(&ready, &order)).await else {
        return write.settled(None);
    };
    let said = error.to_string();
    if error.is::<NoRoom>() {
        return write.refused(Error {
            code: "storage_full".into(),
            detail: Some("storage is almost full".into()),
        });
    }
    if again(&said) {
        return write.settled(Some(error));
    }
    // A definite no of the service. Whatever got a receipt meanwhile wins.
    let said = said.strip_prefix("not accepted: ").unwrap_or(&said);
    write.rejected(json!({"status":"rejected","http_status":409,"result":said}))
}
