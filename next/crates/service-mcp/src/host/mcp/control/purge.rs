//! Permanent deletion, with the rights of the old Matrix: a session of a person
//! may delete what that person has in the Trash, within its own reach.
use super::{
    Operation, Part, Write,
    errors::{self, argument, only_keys, text},
    sessions::{closed, definite, ids, settle, target, wrong},
};
use crate::join::control::{
    acts, again, busy,
    gone::{Kept, MOST},
};
use serde_json::{Value, json};
use std::time::Duration;

pub(super) const PART: Part = Part {
    open: |door| door.root.deletes_for_good(),
    operations: &[
        Operation {
            name: "sessions.delete",
            write: true,
            input: "{session_id:string}; PERMANENT, skips Trash; a trashed root also deletes its remaining Trash batch. The sessions of its calls go along, its copies do not. A working session and one with waiting prompts refuse it: cancel its turn, withdraw the prompts first. The result says in_trash:true when it lies in the Trash and could not be deleted yet; observe session absence before assuming deletion. Prefer sessions.trash",
        },
        Operation {
            name: "sessions.purge",
            write: true,
            input: "{session_ids?:string[],folder_ids?:string[]}; PERMANENT deletion of items already in Trash; a session takes its remaining Trash batch and a folder takes its trashed contents. All-or-nothing",
        },
    ],
    answer: |write| {
        Box::pin(async move {
            if write.name == "sessions.delete" {
                delete(write).await
            } else {
                purge(write).await
            }
        })
    },
};

/// The Machine has to confirm the end of a worker, and an account its last
/// result. Until then a session stays. The link gives up after 8 seconds, and
/// the agent has to hear the reason before that.
const TRIES: [u64; 6] = [0, 500, 500, 1000, 1500, 1500];

/// Another moment for what ends by itself. Everything else is asked twice,
/// since a turn that just ended can look unclear for a moment.
fn passes(done: &anyhow::Result<Result<(), Vec<Kept>>>, tried: usize) -> bool {
    match done {
        Ok(Ok(())) => false,
        Ok(Err(kept)) => tried == 0 || kept.iter().all(|one| one.soon),
        Err(error) => busy(&error.to_string()),
    }
}

fn no(said: &str) -> Value {
    match said {
        acts::PERSON_ONLY => closed(),
        acts::INTERRUPTS | acts::ELSEWHERE => {
            json!({"status":"rejected","error":said,"message":errors::hint(said)})
        }
        said => json!({"status":"rejected","completion":"observe domain state","message":said}),
    }
}

/// What an agent can do about a reason that does not pass by itself.
fn way_out(reason: &str) -> &'static str {
    const WAYS: &[(&str, &str)] = &[
        (
            "prompts are waiting",
            " (sessions.restore, then queue.remove, queue.clear or queue.send)",
        ),
        (
            "a call between sessions",
            " (it ends with its turn; calls.cancel or sessions.call_cancel ends it now)",
        ),
        (
            "the session that asked",
            " (that session takes the result with its next turn)",
        ),
        (
            "a session it started is not",
            " (sessions.restore this one, then sessions.delete or sessions.trash takes both)",
        ),
        (
            "a copy of it",
            " (send the copy its first message, or move it to the Trash too)",
        ),
        ("an outcome is unknown", " (a person does that on the page)"),
        ("the outcome of a call", " (a person does that on the page)"),
    ];
    let mut ways = WAYS.iter();
    ways.find(|(start, _)| reason.starts_with(start))
        .map_or("", |(_, way)| way)
}

fn stays(kept: &[Kept]) -> String {
    let names = kept.iter().take(3);
    let names: Vec<_> = names
        .map(|one| {
            let reason: &str = &one.item.reason;
            format!("{}: {reason}{}", &*one.item.session, way_out(reason))
        })
        .collect();
    let more = match kept.len().saturating_sub(3) {
        0 => String::new(),
        more => format!(" {more} more stay in Trash."),
    };
    format!("Nothing was deleted. {}.{more}", names.join("; "))
}

/// Away from the network thread, since it goes through a whole conversation.
async fn erase(
    write: &Write,
    sessions: &[String],
    folders: &[String],
) -> anyhow::Result<Result<(), Vec<Kept>>> {
    let mut last = Ok(Ok(()));
    for (tried, pause) in TRIES.into_iter().enumerate() {
        tokio::time::sleep(Duration::from_millis(pause)).await;
        let mut order =
            write.order(json!({"status":"accepted","completion":"observe domain state"}));
        order.plain = true;
        let (root, id) = (write.door.root.clone(), write.domain.clone());
        let (sessions, folders) = (sessions.to_vec(), folders.to_vec());
        last =
            tokio::task::spawn_blocking(move || root.purge_all(&sessions, &folders, &id, &order))
                .await?;
        if !passes(&last, tried) {
            break;
        }
    }
    last
}

async fn purge(write: Write) -> Value {
    let sessions = match ids(&write.input, "session_ids", "session") {
        Ok(sessions) if sessions.len() <= MOST => sessions,
        Ok(_) => return write.refused(argument(format!("at most {MOST} sessions at once"))),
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
    match erase(&write, &sessions, &folders).await {
        Ok(Err(kept)) => write.rejected(no(&stays(&kept))),
        done => settle(&write, done.map(drop), no),
    }
}

async fn move_away(
    write: &Write,
    session: &str,
) -> Result<anyhow::Result<()>, tokio::task::JoinError> {
    let (root, id, order) = (
        write.door.root.clone(),
        write.domain.clone(),
        write.order(json!({})),
    );
    let named = session.to_owned();
    tokio::task::spawn_blocking(move || root.trash_alone(&named, &id, &order)).await
}

async fn delete(write: Write) -> Value {
    let session = match text(&write.input, "session_id") {
        Ok(session) if crate::id("session", session).is_ok() => session.to_owned(),
        _ => return write.refused(argument("session_id must be an id string")),
    };
    let trashed = match target(&write, &session) {
        Ok(trashed) => trashed,
        Err(refusal) => return refusal,
    };
    if session == write.caller() {
        return wrong(&write, acts::INTERRUPTS.into());
    }
    if let Err(error) = only_keys(&write.input, &["session_id"]) {
        return wrong(&write, error);
    }
    if !trashed {
        let mut moved = move_away(&write, &session).await;
        if moved.as_ref().is_ok_and(Result::is_err) {
            tokio::time::sleep(Duration::from_millis(500)).await;
            moved = move_away(&write, &session).await;
        }
        match moved {
            Ok(Ok(())) => {}
            Ok(Err(error)) => return settle(&write, Err(error), no),
            Err(_) => return errors::uncertain(),
        }
    }
    let why = match erase(&write, std::slice::from_ref(&session), &[]).await {
        Ok(Ok(())) => return write.settled(None),
        Ok(Err(kept)) => stays(&kept),
        Err(error) if trashed => return settle(&write, Err(error), no),
        Err(error) => {
            let said = error.to_string();
            if definite(&said) {
                errors::hint(&said)
            } else if again(&said) {
                return write.settled(Some(error));
            } else {
                said.replace("not accepted: ", "")
            }
        }
    };
    if trashed {
        return write.rejected(no(&why));
    }
    // A person can have taken it back meanwhile.
    if let Ok(false) = target(&write, &session) {
        return write.rejected(no(
            "The session was restored from the Trash meanwhile. Nothing was deleted.",
        ));
    }
    // It was asked for and has begun. It can still be restored.
    let receipt = json!({"status":"accepted","completion":"observe domain state",
        "result":{"in_trash":true},"message":format!("The session is in the Trash and was not deleted yet. {why} Delete it later with sessions.purge.")});
    let stored = write.door.root.keep(&write.order(receipt));
    write.settled(stored.err())
}
