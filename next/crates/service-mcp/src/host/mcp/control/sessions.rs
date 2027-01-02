//! What a session does with another one as a whole: the old names sessions.*.
use super::{
    Operation, Part, Write,
    errors::{self, Error, argument, only_keys, text},
    patient, protected,
};
use crate::join::control::{INVALID, Target, acts, again, create::No, past::NEEDS_PERSON};
use serde_json::{Value, json};

pub(super) const PART: Part = Part {
    open: |door| door.root.acts_on_sessions(),
    operations: &[
        Operation {
            name: "sessions.wake",
            write: true,
            input: "{session_id:string}; restores the worker without submitting a model turn",
        },
        Operation {
            name: "sessions.hibernate",
            write: true,
            input: "{session_id:string}",
        },
        Operation {
            name: "sessions.reload",
            write: true,
            input: "{session_id:string}; a new worker of the same provider version continues the conversation. While a newer provider release is installed it is refused (confirm the installed release): only a person moves a session to another version",
        },
        Operation {
            name: "sessions.pause",
            write: true,
            input: "{session_id:string,paused:boolean}; true holds the queue after the running turn, false lets it go on. A queue whose prompts may already have been sent waits for a person",
        },
        Operation {
            name: "sessions.rename",
            write: true,
            input: "{session_id:string,title:string}",
        },
        Operation {
            name: "sessions.configure",
            write: true,
            input: "{session_id:string,config_id:'model'|'effort'|'reasoning_effort'|'thought_level',value:string}; from the next prompt on. The access mode is for a person",
        },
        Operation {
            name: "sessions.config_revert_restore",
            write: true,
            input: "{session_id:string}; Back: sets the model and the effort of sessions.config_revert back, together; refused once a message was sent. The access mode stays as it is, for a person",
        },
        Operation {
            name: "sessions.review_open",
            write: true,
            input: "{session_id:string,path:string,line?:integer}; select a worktree-relative file in this session's Review using the existing tabs. Markdown opens as rendered preview; other files use their normal viewer. line (1-based) moves Desktop Review's cursor to that line. Does not switch the user's active session, grant filesystem access, or start an agent. accepted means navigation state saved, NOT proof a browser displayed it. Offline clients adopt the newest one when they next open this session. Use native Git to identify changed paths",
        },
        Operation {
            name: "sessions.cancel",
            write: true,
            input: "{session_id:string}; accepted means cancellation requested, not confirmed stopped",
        },
        Operation {
            name: "sessions.trash",
            write: true,
            input: "{session_ids?:string[],folder_ids?:string[]}; move to Trash (recoverable until the owner's preferences.trash retention_days). A session takes its ordinary sidebar descendants; a folder takes every session filed in it. All-or-nothing: a working session refuses the request. Observe trashed_at_ms on the sessions",
        },
        Operation {
            name: "sessions.restore",
            write: true,
            input: "{session_ids?:string[],folder_ids?:string[]}; restore from Trash to the original folder, or its nearest live ancestor. A session restores its original Trash batch; a folder restores everything below it. All-or-nothing. Restored sessions stay asleep until opened or sent work",
        },
    ],
    answer: |write| {
        Box::pin(async move {
            match write.name.as_str() {
                "sessions.trash" | "sessions.restore" => several(write).await,
                _ => single(write).await,
            }
        })
    },
};

/// What the old Matrix said of an operation that its own check refused.
pub(super) fn wrong(write: &Write, error: Error) -> Value {
    let message = errors::hint(&error.code);
    let said = match error.detail {
        Some(detail) => format!("{}: {detail}", error.code),
        None => error.code,
    };
    write.rejected(json!({"status":"rejected","error":said,"message":message}))
}

/// `None` if this session may be acted on, and whether it is in the Trash.
pub(super) fn target(write: &Write, session: &str) -> Result<bool, Value> {
    Err(
        match write.door.root.message_target(write.caller(), session) {
            Ok(Target::Open(_)) => return Ok(false),
            Ok(Target::Trashed) => return Ok(true),
            Ok(Target::Missing) => write.refused("not_found".into()),
            Ok(Target::Elsewhere) => write.refused(acts::ELSEWHERE.into()),
            Ok(Target::Protected) => write.rejected(protected()),
            Ok(Target::PersonOnly) => write.rejected(closed()),
            Err(_) => write.refused("unavailable".into()),
        },
    )
}

pub(super) fn closed() -> Value {
    json!({"status":"rejected","error":acts::PERSON_ONLY,
        "message":"This session's provider is closed for other sessions in the new Matrix. Only a person can act on it."})
}

/// What is to be done with one session, with its checked input.
enum Act {
    Wake,
    Sleep { reload: bool },
    Cancel,
    Pause,
    Resume,
    Rename(String),
    Configure(String, Value),
    Restore,
    Show(String, Option<u64>),
}

/// Codes of the old Matrix that leave the operation unused.
const REFUSALS: &[&str] = &["model_retired", "astra_max_approval_required"];

fn act(write: &Write) -> Result<Act, Error> {
    let input = &write.input;
    let keys: &[&str] = match write.name.as_str() {
        "sessions.reload" => &["session_id", "query"],
        "sessions.pause" => &["session_id", "paused"],
        "sessions.rename" => &["session_id", "title"],
        "sessions.configure" => &["session_id", "config_id", "value"],
        "sessions.review_open" => &["session_id", "path", "line"],
        _ => &["session_id"],
    };
    only_keys(input, keys)?;
    Ok(match write.name.as_str() {
        "sessions.reload" => {
            let query = input.get("query");
            if query.is_some_and(|q| *q != json!({}) && *q != json!({"upgrade_provider":false})) {
                return Err(argument(
                    "only a person moves a session to another provider version",
                ));
            }
            Act::Sleep { reload: true }
        }
        "sessions.pause" => match &input["paused"] {
            Value::Bool(true) => Act::Pause,
            Value::Bool(false) => Act::Resume,
            _ => return Err(argument("paused must be a boolean")),
        },
        "sessions.rename" => match input["title"].as_str().map(str::trim) {
            Some(title) if !title.is_empty() => Act::Rename(title.into()),
            _ => return Err(argument("title must be a text that is not empty")),
        },
        "sessions.configure" => {
            let option = input["config_id"].as_str().unwrap_or_default();
            if !matches!(
                option,
                "model" | "effort" | "reasoning_effort" | "thought_level"
            ) {
                return Err(argument("config_id must be the model or the effort"));
            }
            if !input["value"].is_string() {
                return Err(argument("value must be a string"));
            }
            Act::Configure(option.into(), input["value"].clone())
        }
        "sessions.config_revert_restore" => Act::Restore,
        "sessions.review_open" => {
            let path = input["path"]
                .as_str()
                .ok_or_else(|| argument("path must be a string"))?;
            if path.len() > 1024
                || path.trim().is_empty()
                || path.chars().any(char::is_control)
                || path.split('/').any(|part| matches!(part, "" | "." | ".."))
            {
                return Err(argument("path must name a file below the worktree"));
            }
            let line = match input.get("line") {
                None => None,
                Some(line) => Some(
                    line.as_u64()
                        .filter(|line| (1..=u64::from(u32::MAX)).contains(line))
                        .ok_or_else(|| {
                            argument(format!("line must be an integer 1..={}", u32::MAX))
                        })?,
                ),
            };
            Act::Show(path.into(), line)
        }
        "sessions.hibernate" => Act::Sleep { reload: false },
        "sessions.cancel" => Act::Cancel,
        _ => Act::Wake,
    })
}

async fn single(write: Write) -> Value {
    let root = write.door.root.clone();
    let session = match text(&write.input, "session_id") {
        Ok(session) if crate::id("session", session).is_ok() => session.to_owned(),
        _ => return write.refused(argument("session_id must be an id string")),
    };
    let trashed = match target(&write, &session) {
        Ok(trashed) => trashed,
        Err(refusal) => return refusal,
    };
    let name = write.name.as_str();
    if session == write.caller()
        && matches!(
            name,
            "sessions.hibernate" | "sessions.reload" | "sessions.cancel"
        )
    {
        return wrong(&write, acts::INTERRUPTS.into());
    }
    let act = match act(&write) {
        Ok(act) => act,
        Err(error) => return wrong(&write, error),
    };
    let sleeps = matches!(act, Act::Sleep { .. });
    let no = |said: &str| {
        if sleeps {
            json!({"status":"rejected","http_status":409,"result":old_reason(said)})
        } else if said == NEEDS_PERSON {
            json!({"status":"rejected","error":said})
        } else {
            json!({"status":"rejected","completion":"observe domain state","message":said})
        }
    };
    if trashed {
        return write.rejected(no("the session is in the Trash"));
    }
    let mut order = write.order(match act {
        Act::Sleep { reload } => json!({"status":"accepted","http_status":202,
            "result":if reload {"reloading"} else {"hibernating"}}),
        _ => json!({"status":"accepted","completion":"observe domain state"}),
    });
    order.plain = true;
    let (root, session, id, order, act) = (&root, &session, &write.domain, &order, &act);
    let done = patient(|| async move {
        match act {
            Act::Cancel => root.cancel_turn(session, id, order).await,
            Act::Sleep { reload } => root.sleep_now(session, id, order, *reload),
            Act::Wake => root.wake_now(session, id, order).await,
            Act::Pause => root.pause_now(session, id, order),
            Act::Resume => root.resume_now(session, id, order).await,
            Act::Rename(title) => root.rename_now(session, id, order, title),
            Act::Restore => root.restore_now(session, id, order),
            Act::Show(path, line) => root.show_now(session, order, path, *line),
            Act::Configure(option, value) => {
                root.choose_now(session, id, order, (option.as_str(), value))
            }
        }
    })
    .await;
    if let Err(error) = &done
        && let Some(code) = REFUSALS.iter().find(|code| error.to_string() == **code)
    {
        return write.refused((*code).into());
    }
    settle(&write, done, no)
}

pub(super) fn settle(write: &Write, done: anyhow::Result<()>, no: impl Fn(&str) -> Value) -> Value {
    let Err(error) = done else {
        return write.settled(None);
    };
    // A rule about what sessions may begin. It has a code and a reason.
    let error = match error.downcast::<No>() {
        Ok(No(code, detail)) => {
            return write.refused(Error {
                code: code.into(),
                detail,
            });
        }
        Err(error) => error,
    };
    let said = error.to_string();
    // The request itself was wrong, and stays so.
    if said == INVALID {
        return wrong(
            write,
            argument(
                "a text is too long or has characters that are not allowed, such as a line break",
            ),
        );
    }
    if again(&said) && !definite(&said) {
        return write.settled(Some(error));
    }
    // A definite no of the service. Whatever got a receipt meanwhile wins.
    write.rejected(no(said.strip_prefix("not accepted: ").unwrap_or(&said)))
}

/// A code of the service that says no for good.
pub(super) fn definite(said: &str) -> bool {
    [
        acts::INTERRUPTS,
        acts::ELSEWHERE,
        acts::PERSON_ONLY,
        NEEDS_PERSON,
    ]
    .contains(&said)
}

/// The reasons that the old Matrix gave in its own words.
fn old_reason(said: &str) -> &str {
    match said {
        "a turn is running, stop it first" => {
            "wait for the current turn to finish before hibernating"
        }
        "the session is not running" => "session is already hibernated",
        said => said,
    }
}

pub(super) fn ids(input: &Value, key: &str, what: &str) -> Result<Vec<String>, Error> {
    let Some(list) = input.get(key) else {
        return Ok(vec![]);
    };
    let wrong = || argument(format!("{key} must be an array of {what} IDs"));
    let list = list.as_array().ok_or_else(wrong)?;
    let mut ids = Vec::new();
    for id in list {
        let id = id
            .as_str()
            .filter(|id| crate::id(what, id).is_ok())
            .ok_or_else(wrong)?;
        if !ids.iter().any(|known| known == id) {
            ids.push(id.to_owned());
        }
    }
    Ok(ids)
}

async fn several(write: Write) -> Value {
    let sessions = match ids(&write.input, "session_ids", "session") {
        Ok(sessions) => sessions,
        Err(error) => return write.refused(error),
    };
    for session in &sessions {
        if let Err(refusal) = target(&write, session) {
            return refusal;
        }
    }
    let folders = match ids(&write.input, "folder_ids", "folder") {
        Ok(folders) => folders,
        Err(error) => return wrong(&write, error),
    };
    // A folder holds sessions on any Machine.
    let reaches = write.door.root.reaches_all(write.caller()).unwrap_or(false);
    if !reaches && (sessions.is_empty() || !folders.is_empty()) {
        return write.refused(acts::ELSEWHERE.into());
    }
    if sessions.iter().any(|id| id == write.caller()) {
        return wrong(&write, acts::INTERRUPTS.into());
    }
    if let Err(error) = only_keys(&write.input, &["session_ids", "folder_ids"]) {
        return wrong(&write, error);
    }
    let mut order = write.order(json!({"status":"accepted","completion":"observe domain state"}));
    order.plain = true;
    let (root, sessions, folders, order) = (&write.door.root, &sessions, &folders, &order);
    let back = write.name == "sessions.restore";
    let done = patient(|| async {
        if back {
            root.restore_all(sessions, folders, &write.domain, order)
        } else {
            root.trash_all(sessions, folders, &write.domain, order)
        }
    })
    .await;
    settle(&write, done, |said| match said {
        acts::PERSON_ONLY => closed(),
        acts::INTERRUPTS | acts::ELSEWHERE => {
            json!({"status":"rejected","error":said,"message":errors::hint(said)})
        }
        said => json!({"status":"rejected","completion":"observe domain state","message":said}),
    })
}
