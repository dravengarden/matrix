//! Create, delegate, cancel, trash, wake and hibernate: the old names sessions.*.
use super::{
    Operation, Part, Write,
    errors::{self, Error, argument, only_keys, text},
    patient, protected,
};
use crate::join::control::{Target, acts, again};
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
            name: "sessions.cancel",
            write: true,
            input: "{session_id:string}; accepted means cancellation requested, not confirmed stopped",
        },
        Operation {
            name: "sessions.trash",
            write: true,
            input: "{session_ids?:string[],folder_ids?:string[]}; move to Trash (recoverable until the owner's preferences.trash retention_days). A session takes its ordinary sidebar descendants; a folder takes every session filed in it. All-or-nothing: a working session refuses the request. Observe trashed_at_ms on the sessions",
        },
    ],
    answer: |write| {
        Box::pin(async move {
            match write.name.as_str() {
                "sessions.trash" => trash(write).await,
                _ => single(write).await,
            }
        })
    },
};

/// What the old Matrix said of an operation that its own check refused.
fn wrong(write: &Write, error: Error) -> Value {
    let message = errors::hint(&error.code);
    let said = match error.detail {
        Some(detail) => format!("{}: {detail}", error.code),
        None => error.code,
    };
    write.rejected(json!({"status":"rejected","error":said,"message":message}))
}

/// `None` if this session may be acted on, and whether it is in the Trash.
fn target(write: &Write, session: &str) -> Result<bool, Value> {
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

fn closed() -> Value {
    json!({"status":"rejected","error":acts::PERSON_ONLY,
        "message":"This session's provider is closed for other sessions in the new Matrix. Only a person can act on it."})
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
    if session == write.caller() && name != "sessions.wake" {
        return wrong(&write, acts::INTERRUPTS.into());
    }
    if let Err(error) = only_keys(&write.input, &["session_id"]) {
        return wrong(&write, error);
    }
    let sleeps = name == "sessions.hibernate";
    let no = |said: &str| {
        if sleeps {
            json!({"status":"rejected","http_status":409,"result":old_reason(said)})
        } else {
            json!({"status":"rejected","completion":"observe domain state","message":said})
        }
    };
    if trashed {
        return write.rejected(no("the session is in the Trash"));
    }
    let mut order = write.order(if sleeps {
        json!({"status":"accepted","http_status":202,"result":"hibernating"})
    } else {
        json!({"status":"accepted","completion":"observe domain state"})
    });
    order.plain = true;
    let (root, session, id, order) = (&root, &session, &write.domain, &order);
    let done = patient(|| async move {
        match name {
            "sessions.cancel" => root.cancel_turn(session, id, order).await,
            "sessions.hibernate" => root.sleep_now(session, id, order),
            _ => root.wake_now(session, id, order).await,
        }
    })
    .await;
    settle(&write, done, no)
}

fn settle(write: &Write, done: anyhow::Result<()>, no: impl Fn(&str) -> Value) -> Value {
    let Err(error) = done else {
        return write.settled(None);
    };
    let said = error.to_string();
    if again(&said) {
        return write.settled(Some(error));
    }
    // A definite no of the service. Whatever got a receipt meanwhile wins.
    write.rejected(no(said.strip_prefix("not accepted: ").unwrap_or(&said)))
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

fn ids(input: &Value, key: &str, what: &str) -> Result<Vec<String>, Error> {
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

async fn trash(write: Write) -> Value {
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
    let done = patient(|| async { root.trash_all(sessions, folders, &write.domain, order) }).await;
    settle(&write, done, |said| match said {
        acts::PERSON_ONLY => closed(),
        acts::INTERRUPTS | acts::ELSEWHERE => {
            json!({"status":"rejected","error":said,"message":errors::hint(said)})
        }
        said => json!({"status":"rejected","completion":"observe domain state","message":said}),
    })
}
