//! Messages to another session: the old names queue.*.
use super::{
    Door, Operation, Part, Write,
    errors::{self, Error, argument, only_keys},
    patient, protected, sessions,
};
use crate::{
    generated::{DeliveryMode, DeliveryTarget},
    join::{
        control::{INVALID, Target, Way, again, content::Message, past},
        present::NoRoom,
    },
};
use serde_json::{Value, json};
use std::time::Duration;

pub(super) const PART: Part = Part {
    open: |door| door.root.writes_to_sessions(),
    operations: &[
        Operation {
            name: "queue.submit",
            write: true,
            input: SUBMIT,
        },
        Operation {
            name: "queue.remove",
            write: true,
            input: "{session_id:string,id:string}",
        },
        Operation {
            name: "queue.to_draft",
            write: true,
            input: "{session_id:string,id:string}",
        },
    ],
    answer: |write| {
        Box::pin(async move {
            match write.name.as_str() {
                "queue.submit" => submit(write).await,
                _ => take_back(write).await,
            }
        })
    },
};

pub(super) const OPTIONS: Operation = Operation {
    name: "queue.options",
    write: false,
    input: "{session_id:string}",
};

/// Takes a message that still waits out of the queue, away or to the drafts.
async fn take_back(write: Write) -> Value {
    let id = |key: &str| {
        errors::text(&write.input, key)
            .ok()
            .filter(|id| crate::id(key, id).is_ok())
            .map(str::to_owned)
            .ok_or_else(|| argument(format!("{key} must be an id string")))
    };
    let session = match id("session_id") {
        Ok(session) => session,
        Err(error) => return write.refused(error),
    };
    let trashed = match sessions::target(&write, &session) {
        Ok(trashed) => trashed,
        Err(refusal) => return refusal,
    };
    let prompt = match only_keys(&write.input, &["session_id", "id"]).and_then(|()| id("id")) {
        Ok(prompt) => prompt,
        Err(error) => return sessions::wrong(&write, error),
    };
    let no = |said: &str| json!({"status":"rejected","completion":"observe domain state","message":said});
    if trashed {
        return write.rejected(no("the session is in the Trash"));
    }
    let mut order = write.order(json!({"status":"accepted","completion":"observe domain state"}));
    order.plain = true;
    let (root, drafts) = (&write.door.root, write.name == "queue.to_draft");
    let (session, prompt, order) = (&session, &prompt, &order);
    let done = patient(|| root.withdraw_now(session, &write.domain, order, prompt, drafts)).await;
    sessions::settle(&write, done, no)
}

/// The state and the running turn that a delivery needs.
pub(super) fn options(door: &Door, input: &Value) -> Result<Value, Error> {
    errors::only_keys(input, &["session_id"])?;
    let session = errors::text(input, "session_id")?;
    let caller = &door.binding.launch.session_id;
    match door.root.message_target(caller, session) {
        Ok(Target::Missing | Target::Trashed) => return Err("not_found".into()),
        Ok(_) => {}
        Err(_) => return Err("unavailable".into()),
    }
    door.root
        .queue_options(session)
        .map_err(|_| "unavailable".into())
}

// The old text without the wait command of the CLI.
const SUBMIT: &str = "{session_id:string,text:string,content?:unknown[],delivery?:'next_turn'|'current_turn'|'next_checkpoint'|'interrupt'|'session_default',target?:{worker_epoch:string,turn_id:string},front?:boolean,force?:boolean,notify?:boolean,wait_ms_before_async?:integer}; omitted delivery is next_turn. notify:true (next_turn, another session) queues one [Matrix] notice into this session when that prompt's turn ends (and a no-activity reminder): end your turn instead of polling; the receipt's next says what to do. wait_ms_before_async requires notify:true; eligible callers can receive the result inline before the watch falls back to its notice. Read queue.options for exact target and native controls. next_checkpoint consumes after foreground tools or at turn end. interrupt requires target, cancels that turn and sends once while preserving Pause/other rows. session_default resolves before self-steer checks. Observe pending/unknown receipts; never retry with a new operation. To correct a running target use current_turn; a not_delivered receipt means its turn already ended, so resubmit as next_turn with notify:true";

/// How long the answer waits for the worker to take an addition to its turn.
const REPLY: Duration = Duration::from_millis(500);
/// How long it waits for the end of the turn that a message replaces.
const STOPPED: Duration = Duration::from_secs(4);

pub(super) fn rejected(code: &str, next: &str) -> Value {
    json!({"status":"rejected","error":code,"next":next})
}

/// Whether the input asks for a notice, and in the right form.
pub(super) fn asks_notice(input: &Value) -> Result<bool, Value> {
    if let Some(wait) = input.get("wait_ms_before_async")
        && (wait.as_u64().is_none() || input["notify"] != true)
    {
        return Err(rejected(
            "invalid_argument",
            "wait_ms_before_async requires a non-negative integer and notify:true.",
        ));
    }
    let Some(notify) = input.get("notify") else {
        return Ok(false);
    };
    notify
        .as_bool()
        .ok_or_else(|| rejected("invalid_argument", "notify is a boolean."))
}

pub(super) fn room_for_notice(write: &Write) -> Result<(), Value> {
    if write.door.root.watches_full().unwrap_or(true) {
        return Err(rejected(
            "capacity",
            "Too many pending notices; retry with a new operation later.",
        ));
    }
    Ok(())
}

/// The `notify` option. `Err` is a definite refusal receipt: nothing was
/// submitted, and the same operation cannot run later.
fn notify(write: &Write, delivery: &str) -> Result<bool, Value> {
    let input = &write.input;
    if !asks_notice(input)? {
        return Ok(false);
    }
    if input["session_id"] == write.caller() {
        return Err(rejected(
            "notify_requires_another_session",
            "A prompt to this session runs after you end this turn.",
        ));
    }
    if input["force"] == true || delivery != "next_turn" {
        return Err(rejected(
            "notify_requires_next_turn",
            "Send with next_turn delivery to be notified.",
        ));
    }
    if input["text"].as_str().is_none_or(|t| t.trim().is_empty()) {
        return Err(rejected(
            "notify_unavailable",
            "This prompt cannot run as its own turn of that session.",
        ));
    }
    room_for_notice(write)?;
    Ok(true)
}

fn flag(input: &Value, key: &str) -> Result<bool, Error> {
    match input.get(key) {
        None => Ok(false),
        Some(value) => value.as_bool().ok_or_else(|| argument(CHECK)),
    }
}
const CHECK: &str = "check required fields, argument types and accepted enum options";

/// The delivery, checked as in the old Matrix, and the text.
fn message(input: &Value, delivery: &str) -> Result<(Way, Message), Error> {
    let turn = match delivery {
        "current_turn" | "next_checkpoint" => true,
        // The short form `force` names no turn.
        "interrupt" => input.get("delivery").is_some(),
        "next_turn" | "wrap_up" => false,
        _ => return Err(argument(CHECK)),
    };
    let mut keys = vec![
        "session_id",
        "text",
        "content",
        "front",
        "force",
        "delivery",
    ];
    if turn {
        keys.push("target");
    }
    only_keys(input, &keys)?;
    let (front, force) = (flag(input, "front")?, flag(input, "force")?);
    if force && input.get("delivery").is_some() && delivery != "interrupt" {
        return Err("delivery conflicts with force".into());
    }
    if front && matches!(delivery, "current_turn" | "next_checkpoint") {
        return Err("current_turn has no queue position".into());
    }
    if delivery == "wrap_up" {
        return Err(argument(
            "this command route takes queued delivery; consult queue.options for supported delivery modes",
        ));
    }
    let Some(text) = input.get("text") else {
        return Err(argument("text is required"));
    };
    let text = text.as_str().ok_or_else(|| argument(CHECK))?;
    let content = match input.get("content") {
        Some(content) => content.as_array().ok_or_else(|| argument(CHECK))?,
        None => &Vec::new(),
    };
    let text = Message::new(text, content).map_err(argument)?;
    if text.text.trim().is_empty() {
        return Err(argument("text must not be empty"));
    }
    if matches!(delivery, "current_turn" | "next_checkpoint") && !text.only_text() {
        return Err(argument("a running turn takes only text blocks"));
    }
    if delivery == "interrupt" && !turn {
        return Ok((Way::Past(None), text));
    }
    if !turn {
        return Ok((Way::Queue { front }, text));
    }
    let target = input
        .get("target")
        .map(|target| serde_json::from_value::<DeliveryTarget>(target.clone()))
        .transpose()
        .map_err(|_| argument(CHECK))?;
    if delivery == "interrupt" {
        let target = target.ok_or("interrupt_requires_target_from_queue_options")?;
        return Ok((Way::Past(Some(target)), text));
    }
    Ok((Way::Turn(target, delivery == "next_checkpoint"), text))
}

async fn submit(mut write: Write) -> Value {
    let root = write.door.root.clone();
    let session = match write.input["session_id"].as_str() {
        Some(id) if crate::id("session", id).is_ok() => id.to_owned(),
        _ => return write.refused(argument("session_id must be an id string")),
    };
    let own = session == write.caller();
    let preferred = match root.message_target(write.caller(), &session) {
        Ok(Target::Open(mode)) => mode,
        Ok(Target::Missing | Target::Trashed) => return write.refused("not_found".into()),
        Ok(Target::Elsewhere) => return write.refused("machine_scope_denied".into()),
        Ok(Target::Protected) => return write.rejected(protected()),
        Ok(Target::PersonOnly) => {
            return write.rejected(json!({"status":"rejected","error":"provider_refused",
                "message":"This session's provider is closed for messages from other sessions in the new Matrix. Only a person can prompt it."}));
        }
        Err(_) => return write.refused("unavailable".into()),
    };
    let delivery = match write.input.get("delivery") {
        None if write.input["force"] == true => "interrupt".to_owned(),
        None => "next_turn".to_owned(),
        Some(chosen) if chosen == "session_default" => {
            let resolved = match preferred {
                _ if root.is_antigravity(&session) => "next_turn",
                DeliveryMode::Steer => "current_turn",
                DeliveryMode::ToolBoundary => "next_checkpoint",
                DeliveryMode::NextTurn => "next_turn",
            };
            write.input["delivery"] = json!(resolved);
            resolved.to_owned()
        }
        Some(chosen) => chosen.as_str().unwrap_or_default().to_owned(),
    };
    let notify = match notify(&write, &delivery) {
        Ok(notify) => notify,
        Err(receipt) => return write.rejected(receipt),
    };
    if own
        && matches!(
            delivery.as_str(),
            "interrupt" | "current_turn" | "next_checkpoint" | "wrap_up"
        )
    {
        return write.rejected(json!({"status":"rejected","error":"would_interrupt_caller"}));
    }
    let waits = write.input.get("wait_ms_before_async").is_some();
    if let Some(input) = write.input.as_object_mut() {
        input.remove("notify");
        input.remove("wait_ms_before_async");
    }
    let (way, text) = match message(&write.input, &delivery) {
        Ok(message) => message,
        Err(error) => {
            // Stored, as the old Matrix did, but as what it is: a refusal.
            let message = errors::hint(&error.code);
            let said = match error.detail {
                Some(detail) => format!("{}: {detail}", error.code),
                None => error.code,
            };
            return write.rejected(json!({"status":"rejected","error":said,"message":message}));
        }
    };
    let interrupt = matches!(way, Way::Past(Some(_)));
    let turn = interrupt || matches!(way, Way::Turn(..));
    let mut order = write.order(if turn {
        json!({"status":"pending","outcome":"unknown","delivery":delivery,"target":session})
    } else {
        json!({"status":"accepted","completion":"observe domain state",
            "prompt":write.domain,"target":session,"next":next_step(notify, own)})
    });
    if notify {
        write.watch(&mut order, waits);
    }
    // The state of the target can change while this is decided. Then nothing
    // is stored, and the same message is tried again.
    let sent =
        patient(|| root.send_message(&session, &write.domain, &text, way.clone(), order.clone()))
            .await;
    let Err(error) = sent else {
        return if turn {
            taken(&write, if interrupt { STOPPED } else { REPLY }).await
        } else {
            write.settled(None)
        };
    };
    let said = error.to_string();
    if error.is::<NoRoom>() {
        return write.refused(Error {
            code: "storage_full".into(),
            detail: Some("storage is almost full".into()),
        });
    }
    if said == INVALID {
        return write.refused(argument("text is too long or not accepted"));
    }
    if again(&said) {
        return write.settled(Some(error));
    }
    let said = said
        .strip_prefix("not accepted: ")
        .filter(|said| past::is_reason(said))
        .map_or(said.clone(), str::to_owned);
    if said == past::NEEDS_PERSON {
        return write.rejected(json!({"status":"rejected","error":said}));
    }
    // A definite no of the service. Whatever got a receipt meanwhile wins.
    write.rejected(if turn {
        let mut receipt = json!({"status":"not_delivered","delivery":delivery,"message":said});
        if interrupt {
            receipt["reason"] = json!("turn_unavailable");
        }
        receipt
    } else {
        json!({"status":"rejected","completion":"observe domain state","message":said})
    })
}

fn next_step(notify: bool, own: bool) -> &'static str {
    if own {
        "This prompt runs after you end this turn."
    } else if notify {
        super::NEXT_NOTICE
    } else {
        "To act on its result, send with notify:true and end your turn."
    }
}

async fn taken(write: &Write, wait: Duration) -> Value {
    let until = tokio::time::Instant::now() + wait;
    loop {
        let answer = write.settled(None);
        if answer["value"]["status"] != "pending" || tokio::time::Instant::now() >= until {
            return answer;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}
