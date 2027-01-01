//! Permanent deletion, with the rights of the old Matrix: a session of a person
//! may delete what that person has in the Trash, within its own reach.
use super::{
    Operation, Part, Write,
    errors::{self, argument, only_keys, text},
    sessions::{closed, ids, settle, target, wrong},
};
use crate::join::control::{acts, again, busy, gone::Kept};
use serde_json::{Value, json};
use std::time::Duration;

pub(super) const PART: Part = Part {
    open: |door| door.root.deletes_for_good(),
    operations: &[
        Operation {
            name: "sessions.delete",
            write: true,
            input: "{session_id:string}; PERMANENT, skips Trash; a trashed root also deletes its remaining Trash batch. A working session refuses it: cancel its turn first. The result says in_trash:true when it lies in the Trash and could not be deleted yet; observe session absence before assuming deletion. Prefer sessions.trash",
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
/// result. Until then a session stays.
const TRIES: [u64; 6] = [0, 500, 1000, 2000, 4000, 8000];

fn no(said: &str) -> Value {
    match said {
        acts::PERSON_ONLY => closed(),
        acts::INTERRUPTS | acts::ELSEWHERE => {
            json!({"status":"rejected","error":said,"message":errors::hint(said)})
        }
        said => json!({"status":"rejected","completion":"observe domain state","message":said}),
    }
}

fn stays(kept: &Kept) -> String {
    let names = kept.iter().take(3);
    let names: Vec<_> = names.map(|(id, why)| format!("{id}: {why}")).collect();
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
) -> anyhow::Result<Result<(), Kept>> {
    let mut last = Ok(Ok(()));
    for pause in TRIES {
        tokio::time::sleep(Duration::from_millis(pause)).await;
        let mut order =
            write.order(json!({"status":"accepted","completion":"observe domain state"}));
        order.plain = true;
        let (root, id) = (write.door.root.clone(), write.domain.clone());
        let (sessions, folders) = (sessions.to_vec(), folders.to_vec());
        last =
            tokio::task::spawn_blocking(move || root.purge_all(&sessions, &folders, &id, &order))
                .await?;
        match &last {
            Ok(Err(_)) => {}
            Err(error) if busy(&error.to_string()) => {}
            _ => break,
        }
    }
    last
}

async fn purge(write: Write) -> Value {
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
        let (root, id, order) = (
            write.door.root.clone(),
            write.domain.clone(),
            write.order(json!({})),
        );
        let named = session.clone();
        let moved =
            tokio::task::spawn_blocking(move || root.trash_alone(&named, &id, &order)).await;
        match moved {
            Ok(Ok(())) => {}
            Ok(Err(error)) => return settle(&write, Err(error), no),
            Err(_) => return errors::uncertain(),
        }
    }
    let why = match erase(&write, std::slice::from_ref(&session), &[]).await {
        Ok(Ok(())) => return write.settled(None),
        Ok(Err(kept)) => stays(&kept),
        Err(error) if again(&error.to_string()) => return write.settled(Some(error)),
        Err(error) => error.to_string().replace("not accepted: ", ""),
    };
    if trashed {
        return write.rejected(no(&why));
    }
    // It was asked for and has begun. It can still be restored.
    let receipt = json!({"status":"accepted","completion":"observe domain state",
        "result":{"in_trash":true},"message":format!("The session is in the Trash and was not deleted yet. {why} Delete it later with sessions.purge.")});
    let stored = write.door.root.keep(&write.order(receipt));
    write.settled(stored.err())
}
