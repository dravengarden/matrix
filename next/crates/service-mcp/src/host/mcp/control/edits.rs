//! Changes of what waits in another session: the old names queue.* and drafts.*.
use super::{
    Operation, Part, Write,
    errors::{self, Error, argument, only_keys},
    patient, sessions,
};
use crate::join::control::{
    Order,
    content::Message,
    edits::{DraftEdit, QueueEdit},
    past,
};
use serde_json::{Value, json};

const fn write(name: &'static str, input: &'static str) -> Operation {
    Operation {
        name,
        write: true,
        input,
    }
}

pub(super) const QUEUE: Part = Part {
    open: |door| door.root.edits_queues(),
    operations: &[
        write(
            "queue.edit",
            "{session_id:string,id:string,text:string,content:unknown[]}; replaces the text of a message that waits. Its attachments stay; content takes text blocks only. To change attachments use queue.to_draft, drafts.edit and drafts.activate, which loses its place in the queue",
        ),
        write("queue.clear", "{session_id:string}"),
        write(
            "queue.send",
            "{session_id:string,id:string}; the next turn, also past a pause of the queue",
        ),
        write(
            "queue.force_send",
            "{session_id:string,id:string}; interrupts current work",
        ),
        write(
            "queue.reorder",
            "{session_id:string,order:string[]}; every waiting message once",
        ),
        write(
            "queue.policy_set",
            "{session_id:string,mode:'steer'|'tool_boundary'|'next_turn',revision:number}; CAS session preference, including empty or dormant sessions; affects future choices only",
        ),
    ],
    answer: |write| Box::pin(queue(write)),
};

pub(super) const DRAFTS: Part = Part {
    open: |door| door.root.keeps_drafts(),
    operations: &[
        write(
            "drafts.add",
            "{session_id:string,text:string,content?:unknown[]}",
        ),
        write(
            "drafts.edit",
            "{session_id:string,id:string,text:string,content:unknown[]}; explicit complete replacement",
        ),
        write("drafts.remove", "{session_id:string,id:string}"),
        write(
            "drafts.move",
            "{session_id:string,id:string,to_session:string}; both sessions must be owned",
        ),
        write("drafts.clear", "{session_id:string}"),
        write("drafts.activate", "{session_id:string,id:string}"),
        write(
            "drafts.activate_all",
            "{session_id:string}; those without a time, in their order",
        ),
        write(
            "drafts.reorder",
            "{session_id:string,order:string[]}; every draft once",
        ),
        write(
            "drafts.schedule",
            "{session_id:string,id?:string,text?:string,content?:unknown[],fire_at_ms:number,delivery?:'back'|'front'}",
        ),
        write("drafts.unschedule", "{session_id:string,id:string}"),
        write(
            "documents.undo_copy",
            "{session_id:string,cmid:string,body:{text:string,content:unknown[]}}; removes the draft copy only if unchanged",
        ),
    ],
    answer: |write| Box::pin(drafts(write)),
};

pub(super) fn id(input: &Value, key: &str) -> Result<String, Error> {
    errors::text(input, key)
        .ok()
        .filter(|id| crate::id(key, id).is_ok())
        .map(str::to_owned)
        .ok_or_else(|| argument(format!("{key} must be an id string")))
}

pub(super) fn ids(input: &Value, key: &str) -> Result<Vec<String>, Error> {
    input[key]
        .as_array()
        .and_then(|all| {
            all.iter()
                .map(|id| {
                    id.as_str()
                        .filter(|id| crate::id(key, id).is_ok())
                        .map(str::to_owned)
                })
                .collect()
        })
        .ok_or_else(|| argument(format!("{key} must be an array of ids")))
}

/// A text with its blocks. An old edit has to name them, so that nobody loses
/// an attachment by leaving it out.
fn message(input: &Value, whole: bool) -> Result<Message, Error> {
    let text = match input.get("text") {
        None => return Err(argument("text is required")),
        Some(text) => text
            .as_str()
            .ok_or_else(|| argument("text must be a string"))?,
    };
    let content = match input.get("content") {
        None if whole => {
            return Err(argument(
                "content is required for queue.edit and drafts.edit",
            ));
        }
        None => &Vec::new(),
        Some(content) => content
            .as_array()
            .ok_or_else(|| argument("content must be an array"))?,
    };
    let message = Message::new(text, content).map_err(argument)?;
    if message.text.trim().is_empty() {
        return Err(argument("text must not be empty"));
    }
    Ok(message)
}

/// The session of the input, if it may be changed now.
pub(super) fn session(write: &Write) -> Result<String, Value> {
    let session = id(&write.input, "session_id").map_err(|error| write.refused(error))?;
    if sessions::target(write, &session)? {
        return Err(write.rejected(no("the session is in the Trash")));
    }
    Ok(session)
}

pub(super) fn no(said: &str) -> Value {
    if said == past::NEEDS_PERSON {
        return json!({"status":"rejected","error":said});
    }
    json!({"status":"rejected","completion":"observe domain state","message":said})
}

pub(super) fn plain(write: &Write) -> Order {
    let mut order = write.order(json!({"status":"accepted","completion":"observe domain state"}));
    order.plain = true;
    order
}

async fn queue(write: Write) -> Value {
    let session = match session(&write) {
        Ok(session) => session,
        Err(refusal) => return refusal,
    };
    let (root, input) = (&write.door.root, &write.input);
    if write.name == "queue.policy_set" {
        return policy(&write, &session).await;
    }
    if write.name == "queue.force_send" && session == write.caller() {
        return sessions::wrong(&write, "would_interrupt_caller".into());
    }
    let edit = || -> Result<QueueEdit, Error> {
        let keys: &[&str] = match write.name.as_str() {
            "queue.clear" => &["session_id"],
            "queue.reorder" => &["session_id", "order"],
            "queue.edit" => &["session_id", "id", "text", "content"],
            _ => &["session_id", "id"],
        };
        only_keys(input, keys)?;
        Ok(match write.name.as_str() {
            "queue.clear" => QueueEdit::Clear,
            "queue.reorder" => QueueEdit::Reorder(ids(input, "order")?),
            "queue.send" => QueueEdit::Next(id(input, "id")?),
            "queue.force_send" => QueueEdit::Now(id(input, "id")?),
            _ => {
                let message = message(input, true)?;
                if !message.only_text() {
                    return Err(argument(
                        "attachments of a waiting message cannot be replaced here yet, and nothing was changed. Use queue.to_draft, then drafts.edit, then drafts.activate; the message loses its place in the queue",
                    ));
                }
                QueueEdit::Replace {
                    prompt: id(input, "id")?,
                    text: message.text,
                }
            }
        })
    };
    let edit = match edit() {
        Ok(edit) => edit,
        Err(error) => return sessions::wrong(&write, error),
    };
    let order = plain(&write);
    let done = patient(|| root.edit_queue(&session, &write.domain, &order, &edit)).await;
    sessions::settle(&write, done, no)
}

async fn policy(write: &Write, session: &str) -> Value {
    let input = &write.input;
    let parsed = only_keys(input, &["session_id", "mode", "revision"]).and_then(|()| {
        serde_json::from_value(json!({"mode":input["mode"],"revision":input["revision"]}))
            .map_err(|_| argument("give mode and the revision of queue.options"))
    });
    let policy: crate::generated::DeliveryPolicy = match parsed {
        Ok(policy) => policy,
        Err(error) => return sessions::wrong(write, error),
    };
    let mut order = write.order(json!({"status":"accepted","http_status":200,
        "result":{"mode":policy.mode,"revision":policy.revision + 1}}));
    order.plain = true;
    let root = &write.door.root;
    let done = patient(|| async { root.prefer_delivery(session, &order, policy.clone()) }).await;
    sessions::settle(
        write,
        done,
        |said| json!({"status":"rejected","http_status":409,"result":said}),
    )
}

async fn drafts(write: Write) -> Value {
    let session = match session(&write) {
        Ok(session) => session,
        Err(refusal) => return refusal,
    };
    let (root, input) = (&write.door.root, &write.input);
    let order = plain(&write);
    let domain = &write.domain;
    if matches!(write.name.as_str(), "drafts.activate_all" | "drafts.clear") {
        if let Err(error) = only_keys(input, &["session_id"]) {
            return sessions::wrong(&write, error);
        }
        let done = if write.name == "drafts.clear" {
            patient(|| async { root.clear_drafts(&session, &order) }).await
        } else {
            patient(|| root.send_drafts(&session, domain, &order)).await
        };
        return sessions::settle(&write, done, no);
    }
    if write.name == "drafts.move" {
        let to = match id(input, "to_session") {
            Ok(to) => to,
            Err(error) => return write.refused(error),
        };
        match sessions::target(&write, &to) {
            Ok(false) => {}
            Ok(true) => return write.rejected(no("the session is in the Trash")),
            Err(refusal) => return refusal,
        }
    }
    let edit = match edit(&write.name, input) {
        Ok(edit) => edit,
        Err(error) => return sessions::wrong(&write, error),
    };
    // A draft that becomes a message is work for that session.
    let order = Order {
        plain: !matches!(edit, DraftEdit::Send(_) | DraftEdit::Time { .. }),
        ..order
    };
    let done = patient(|| root.edit_draft(&session, domain, &order, &edit)).await;
    sessions::settle(&write, done, no)
}

fn edit(name: &str, input: &Value) -> Result<DraftEdit, Error> {
    let keys: &[&str] = match name {
        "drafts.add" => &["session_id", "text", "content"],
        "drafts.edit" => &["session_id", "id", "text", "content"],
        "drafts.move" => &["session_id", "id", "to_session"],
        "drafts.reorder" => &["session_id", "order"],
        "documents.undo_copy" => &["session_id", "cmid", "body"],
        "drafts.schedule" => &[
            "session_id",
            "id",
            "text",
            "content",
            "fire_at_ms",
            "delivery",
        ],
        _ => &["session_id", "id"],
    };
    only_keys(input, keys)?;
    Ok(match name {
        "drafts.add" => DraftEdit::Add(message(input, false)?),
        "drafts.edit" => DraftEdit::Change(id(input, "id")?, message(input, true)?),
        "drafts.remove" => DraftEdit::Drop(id(input, "id")?),
        "drafts.move" => DraftEdit::Move(id(input, "id")?, id(input, "to_session")?),
        "drafts.reorder" => DraftEdit::Order(ids(input, "order")?),
        "drafts.activate" => DraftEdit::Send(id(input, "id")?),
        "documents.undo_copy" => {
            only_keys(&input["body"], &["text", "content"])?;
            DraftEdit::Undo(id(input, "cmid")?, message(&input["body"], true)?)
        }
        "drafts.unschedule" => DraftEdit::Untime(id(input, "id")?),
        _ => {
            let draft = input.get("id").map(|_| id(input, "id")).transpose()?;
            if input.get("content").is_some() && input.get("text").is_none() {
                return Err(argument("give content with its text"));
            }
            DraftEdit::Time {
                message: input
                    .get("text")
                    .map(|_| message(input, false))
                    .transpose()?,
                draft,
                at_ms: input["fire_at_ms"]
                    .as_u64()
                    .ok_or_else(|| argument("fire_at_ms must be a time in milliseconds"))?,
                front: match input.get("delivery").map(Value::as_str) {
                    None | Some(Some("back")) => false,
                    Some(Some("front")) => true,
                    _ => return Err(argument("delivery must be back or front")),
                },
            }
        }
    })
}
