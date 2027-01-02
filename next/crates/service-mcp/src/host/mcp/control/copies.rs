//! Copies of a session, and the change of its agent: sessions.fork, duplicate,
//! context_set and context_send.
use super::{
    Operation, Part, Write,
    create::wanted_target,
    edits::{id, ids, no, session},
    errors::{Error, argument, only_keys},
    patient, sessions,
};
use crate::{
    generated::{Handoff, HandoffAction},
    join::{
        Joined,
        control::{Target, Way, content::Message, copies::Options, create::No, past},
    },
};
use serde_json::{Value, json};

pub(super) const PART: Part = Part {
    open: |door| door.root.copies_sessions(),
    operations: &[
        Operation {
            name: "sessions.fork",
            write: true,
            input: "{session_id:string,body:{operation?:string,message_id?:string,latest_completed?:boolean,reuse?:string,config?:{model?:string,reasoning_effort?:string}}}; a new session beside the source on the same agent, account and project that natively copies the conversation (Codex), in a worktree of its own. message_id names the answer that ends a finished turn; latest_completed the newest finished turn, without waiting for a running one; reuse an earlier fork to return while it starts from that same answer. A whole fork needs an idle source. No turn starts. For another agent or account use sessions.duplicate (a copy) or sessions.context_set (continue)",
        },
        Operation {
            name: "sessions.duplicate",
            write: true,
            input: "{session_id:string,body:{operation?:string,provider:string,provider_account_id?:string,preset?:string|null,inherit_settings?:boolean,config?:{model?:string,reasoning_effort?:string},before_seq?:number,copy_workspace?:boolean,include_uncommitted?:boolean}}; a linked copy on another provider or account, or up to an earlier answer (before_seq is the position after it). On the same project and Machine its worktree begins as the one of the source: with uncommitted changes while the source is idle, else at its committed HEAD. include_uncommitted:false takes only what is committed, copy_workspace:false a clean checkout of the project. Inspect the destination before retrying",
        },
        Operation {
            name: "sessions.context_set",
            write: true,
            input: "{session_id:string,body:{revision:number,sources:string[],next_agent?:{provider:string,provider_account_id?:string,machine_id?:string,cwd?:string,preset?:string,inherit_settings?:boolean}|null,resolve_operation?:string}}; CAS staging only, see sessions.context. Up to 32 same-owner sources. The new agent goes on in a session of its own. Without next_agent the sources are links alone: the next message of this session carries them, and a staged change is taken back. Without both, staged change and waiting links are gone. resolve_operation, the operation of the last send, lets the old session go on beside its continuation",
        },
        Operation {
            name: "sessions.context_send",
            write: true,
            input: "{session_id:string,body:{revision:number,operation?:string,text?:string,consume_queued_id?:string}}; the first prompt of the staged agent. It creates that session and returns destination; the drafts of the source go along. The source must be at rest and its queue empty, but for consume_queued_id: that message is the first prompt then (text is omitted or the same); if the send is refused, it is a draft of the source. With links alone it is the next message of this session. Attachments use queue.submit",
        },
    ],
    answer: |write| Box::pin(answer(write)),
};

const BODY: &[&str] = &["session_id", "body"];

fn options(body: &Value) -> Result<Options, Error> {
    let config = &body["config"];
    if config.is_null() {
        return Ok(Options::default());
    }
    only_keys(
        config,
        &["model", "reasoning_effort", "effort", "thought_level"],
    )?;
    let text = |key: &str| match &config[key] {
        Value::Null => Ok(None),
        Value::String(text) => Ok(Some(text.clone())),
        _ => Err(argument(format!("{key} must be a string"))),
    };
    Ok(Options {
        model: text("model")?,
        effort: text("reasoning_effort")?
            .or(text("effort")?)
            .or(text("thought_level")?),
    })
}

fn flag(body: &Value, key: &str) -> Result<Option<bool>, Error> {
    match &body[key] {
        Value::Null => Ok(None),
        Value::Bool(flag) => Ok(Some(*flag)),
        _ => Err(argument(format!("{key} must be a boolean"))),
    }
}

/// A refusal before anything was stored, or a rejection with its reason.
enum Stop {
    Refused(Error),
    Said(String),
}

impl From<Error> for Stop {
    fn from(error: Error) -> Self {
        Self::Refused(error)
    }
}

impl From<anyhow::Error> for Stop {
    fn from(error: anyhow::Error) -> Self {
        match error.downcast::<No>() {
            Ok(No(code, detail)) => Self::Refused(Error {
                code: code.into(),
                detail,
            }),
            Err(error) => {
                let said = error.to_string();
                match said.strip_prefix("not accepted: ") {
                    Some(said) => Self::Said(said.into()),
                    None => Self::Refused("unavailable".into()),
                }
            }
        }
    }
}

fn refusal(said: &str) -> Value {
    if said == past::NEEDS_PERSON {
        return no(said);
    }
    json!({"status":"rejected","http_status":409,"result":said})
}

async fn answer(write: Write) -> Value {
    let session = match session(&write) {
        Ok(session) => session,
        Err(refusal) => return refusal,
    };
    if let Err(error) = only_keys(&write.input, BODY) {
        return sessions::wrong(&write, error);
    }
    let done = match write.name.as_str() {
        "sessions.fork" => fork(&write, &session).await,
        "sessions.duplicate" => duplicate(&write, &session).await,
        "sessions.context_set" => stage(&write, &session).await,
        _ => send(&write, &session).await,
    };
    match done {
        Ok(answer) => answer,
        Err(Stop::Refused(error)) => match error.code.as_str() {
            "invalid_argument" => sessions::wrong(&write, error),
            _ => write.refused(error),
        },
        Err(Stop::Said(said)) => write.rejected(refusal(&said)),
    }
}

async fn copied(write: &Write, wish: crate::generated::Fork) -> Value {
    let mut order = write.order(json!({"status":"accepted","http_status":201,
        "result":{"session_id":wish.session,"source_session_id":wish.source}}));
    order.plain = true;
    let root = &write.door.root;
    let done = patient(|| root.copy_now(wish.clone(), &order)).await;
    sessions::settle(write, done, refusal)
}

async fn fork(write: &Write, session: &str) -> Result<Value, Stop> {
    let body = &write.input["body"];
    only_keys(
        body,
        &[
            "operation",
            "message_id",
            "latest_completed",
            "reuse",
            "config",
        ],
    )?;
    let message = match &body["message_id"] {
        Value::Null => None,
        Value::String(id) => Some(id.clone()),
        _ => return Err(argument("message_id must be a string").into()),
    };
    let newest = flag(body, "latest_completed")?.unwrap_or(false);
    if newest && message.is_some() {
        return Err(argument("give message_id or latest_completed").into());
    }
    let root = &write.door.root;
    let wish = root.native_copy(session, &write.domain, (message, newest), &options(body)?)?;
    if !body["reuse"].is_null() {
        let earlier = id(body, "reuse")?;
        if sessions::target(write, &earlier).is_ok_and(|trashed| !trashed)
            && root.same_copy(&earlier, &wish)?
        {
            return Ok(write.rejected(json!({"status":"accepted","http_status":200,
                "result":{"session_id":earlier,"source_session_id":session,"reused":true}})));
        }
    }
    Ok(copied(write, wish).await)
}

async fn duplicate(write: &Write, session: &str) -> Result<Value, Stop> {
    let body = &write.input["body"];
    only_keys(
        body,
        &[
            "operation",
            "provider",
            "provider_account_id",
            "preset",
            "inherit_settings",
            "config",
            "before_seq",
            "copy_workspace",
            "include_uncommitted",
        ],
    )?;
    let tree = (
        flag(body, "copy_workspace")?,
        flag(body, "include_uncommitted")?,
    );
    let before = match &body["before_seq"] {
        Value::Null => None,
        n => Some(
            n.as_u64()
                .ok_or_else(|| argument("before_seq must be a position"))?,
        ),
    };
    let root = &write.door.root;
    let wanted = wanted_target(body, root.place_of(session)?)?;
    let ready = root.prepare_session(write.caller(), &write.domain, &wanted)?;
    let inherit = flag(body, "inherit_settings")?;
    let (mut target, machine) = Joined::linked_target(&ready, before, inherit, &options(body)?)?;
    target.tree = root.wanted_tree(session, (&target, &machine), tree)?;
    let wish = Joined::linked_copy(session, &write.domain, target)?;
    Ok(copied(write, wish).await)
}

async fn stage(write: &Write, session: &str) -> Result<Value, Stop> {
    let body = &write.input["body"];
    only_keys(
        body,
        &["revision", "sources", "next_agent", "resolve_operation"],
    )?;
    let revision = body["revision"]
        .as_u64()
        .ok_or_else(|| argument("revision of sessions.context is required"))?;
    let sources = ids(body, "sources")?;
    let root = &write.door.root;
    for source in &sources {
        if let Err(refusal) = readable(write, source) {
            return Ok(refusal);
        }
    }
    let next = &body["next_agent"];
    let mut wish = Handoff {
        session: session.into(),
        action: HandoffAction::Stage,
        revision: Some(revision),
        operation: None,
        text: None,
        target: None,
        machine: None,
        sources: Some(sources.clone()),
        draft: None,
    };
    if body.get("resolve_operation").is_some() {
        let operation = id(body, "resolve_operation")?;
        if !sources.is_empty() || !next.is_null() {
            return Err(argument("resolve_operation takes no sources and no next_agent").into());
        }
        let now = root.hand_over(reading(session), None).await?;
        if now.operation.as_deref() != Some(&*operation) {
            return Err(Stop::Said("that send is not the last one here".into()));
        }
        wish.action = HandoffAction::Resume;
        wish.sources = None;
    } else if !next.is_null() {
        only_keys(
            next,
            &[
                "provider",
                "provider_account_id",
                "machine_id",
                "cwd",
                "runtime_machine_id",
                "preset",
                "inherit_settings",
            ],
        )?;
        let wanted = wanted_target(next, root.place_of(session)?)?;
        let ready = root.prepare_session(write.caller(), &write.domain, &wanted)?;
        let inherit = flag(next, "inherit_settings")?;
        let (target, machine) = Joined::linked_target(&ready, None, inherit, &Options::default())?;
        (wish.target, wish.machine) = (Some(target), Some(machine));
    }
    let mut order = write.order(json!({"status":"accepted","http_status":200,
        "next":"Read sessions.context for the new revision."}));
    order.plain = true;
    let done = patient(|| async {
        root.hand_over(wish.clone(), Some(order.clone())).await?;
        Ok(())
    })
    .await;
    Ok(sessions::settle(write, done.map_err(plainly), refusal))
}

pub(super) fn reading(session: &str) -> Handoff {
    Handoff {
        session: session.into(),
        action: HandoffAction::Read,
        revision: None,
        operation: None,
        text: None,
        target: None,
        machine: None,
        sources: None,
        draft: None,
    }
}

/// A session of the owner whose text may be read, wherever it runs.
fn readable(write: &Write, source: &str) -> Result<(), Value> {
    match write.door.root.message_target(write.caller(), source) {
        Ok(Target::Open(_) | Target::Elsewhere | Target::PersonOnly) => Ok(()),
        Ok(_) => Err(write.refused("not_found".into())),
        Err(_) => Err(write.refused("unavailable".into())),
    }
}

/// These rules have no prefix of their own, and nothing was stored.
fn plainly(error: anyhow::Error) -> anyhow::Error {
    const KNOWN: &[&str] = &[
        "stale revision",
        "no delivery",
        "source unavailable",
        "session busy",
        "linked context pending",
        "different placement",
        "no staged change",
        "queued prompts",
        "agent changed",
        "use an ordinary prompt",
    ];
    let said = error.to_string();
    if KNOWN.contains(&said.as_str()) {
        anyhow::anyhow!("not accepted: {said}")
    } else {
        error
    }
}

/// The next message of the session itself, which carries the links.
async fn linked(write: &Write, session: &str, text: &str, queued: bool) -> Result<Value, Stop> {
    let root = &write.door.root;
    if queued {
        return Err(Stop::Said(
            "Consuming a queued message requires a fresh agent".into(),
        ));
    }
    match root.message_target(write.caller(), session) {
        Ok(Target::Open(_)) => {}
        Ok(Target::Elsewhere) => return Err(Stop::Refused("machine_scope_denied".into())),
        _ => return Err(Stop::Refused("unavailable".into())),
    }
    if root.waiting_messages(session)? > 0 {
        return Err(Stop::Said("queued prompts".into()));
    }
    let message = Message::new(text, &[]).map_err(|said| argument(said))?;
    let order = write.order(json!({"status":"accepted","http_status":202,
        "result":{"destination":session,"operation":write.domain,
            "initial_prompt_id":write.domain}}));
    let way = Way::Queue { front: false };
    let done =
        patient(|| root.send_message(session, &write.domain, &message, way.clone(), order.clone()))
            .await;
    Ok(sessions::settle(write, done, refusal))
}

async fn send(write: &Write, session: &str) -> Result<Value, Stop> {
    let body = &write.input["body"];
    only_keys(
        body,
        &["revision", "operation", "text", "consume_queued_id"],
    )?;
    let root = &write.door.root;
    let now = root.hand_over(reading(session), None).await?;
    let revision = body["revision"]
        .as_u64()
        .ok_or_else(|| argument("revision of sessions.context is required"))?;
    let text = match &body["text"] {
        Value::Null => None,
        Value::String(text) => Some(text.as_str()).filter(|text| !text.trim().is_empty()),
        _ => return Err(argument("text must be a string").into()),
    };
    let queued = match &body["consume_queued_id"] {
        Value::Null => None,
        _ => Some(id(body, "consume_queued_id")?),
    };
    if text.is_none() && queued.is_none() {
        return Err(argument("text is required").into());
    }
    if revision != now.revision {
        return Err(Stop::Said("stale revision".into()));
    }
    if let (None, Some(text)) = (&now.target, text) {
        let links = root.links(session)?;
        if !links.claimed && !links.sources.is_empty() {
            return linked(write, session, text, queued.is_some()).await;
        }
    }
    let (Some(target), true) = (&now.target, now.destination.is_none()) else {
        return Err(Stop::Said("no staged change".into()));
    };
    // What was staged can come from elsewhere.
    if !now
        .machine
        .as_deref()
        .is_some_and(|machine| root.reaches(write.caller(), machine).unwrap_or(false))
    {
        return Err(Stop::Refused("machine_scope_denied".into()));
    }
    let (text, draft) = match &queued {
        None => (text.unwrap_or_default().to_owned(), None),
        Some(prompt) => {
            let order = write.order(Value::Null);
            let (text, mark) = root
                .first_from_queue(session, &write.domain, prompt, (&order, text))
                .await?;
            (text, Some(mark))
        }
    };
    let destination = Joined::continuation(session, &write.domain)?;
    let wish = Handoff {
        session: session.into(),
        action: HandoffAction::Send,
        revision: Some(revision),
        operation: Some(write.domain.clone()),
        text: Some(text),
        target: None,
        machine: None,
        sources: None,
        draft,
    };
    let order = write.order(json!({"status":"accepted","http_status":200,
        "result":{"destination":destination,"operation":write.domain,
            "provider":target.provider,"initial_prompt_id":write.domain}}));
    let done = patient(|| async {
        root.hand_over(wish.clone(), Some(order.clone())).await?;
        Ok(())
    })
    .await;
    Ok(sessions::settle(write, done.map_err(plainly), refusal))
}
