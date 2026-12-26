//! The rows that the main Store gets when a session goes back to the Hub.
use std::collections::BTreeSet;

use anyhow::{Context as _, Result, ensure};
use serde_json::{Value, json};

use super::{Refusal, build};
use crate::{
    core::attempt_cmid,
    matrix_session_rules::{
        Now, Rules as _, Status,
        request::{FOR_PERSON_FIELD, NOT_STORED, TARGET_REASON},
        session::{
            Command as Rule, Context, Facts, Input, PauseReason, Sent, Session, Stage, State,
        },
        trash,
    },
    model::{QueuedMessage, settings_keys as keys},
    prompt_origin::DeliveryOrigin,
    server::session_actor::{shown, sought},
    session_import::{Back, Dispatch, Echo, StoredSession, back as stored_back},
};

/// What the actor must finish first.
#[must_use]
pub fn refusals(state: &State) -> Vec<Refusal> {
    let uncertain = |state: &State| {
        let sent = state.sent.as_ref();
        let unconfirmed = |sent: &Sent| sent.stage == Stage::Unconfirmed && !sent.over;
        state.unshown() || sent.is_some_and(unconfirmed)
    };
    let running = matches!(state.status, Status::Starting | Status::Busy);
    let checks = [
        (running || state.flight.turn.is_some(), "turn"),
        // It may arrive any moment. One that nobody can confirm goes as a draft, and so
        // does one whose turn is over while nobody has seen it in the transcript.
        (
            state.sent.is_some() && !uncertain(state),
            "prompt_in_flight",
        ),
        (
            (state.sent.is_none() || state.unshown()) && !state.flight.free(),
            "prompt_in_flight",
        ),
        (state.reserved_by.is_some(), "reserved"),
        (state.clear.is_some(), "clear_pending"),
        (state.moving, "handoff"),
        (state.fork_staging, "fork_staging"),
        // The release that writes it back comes after the one that keeps it.
        (state.unresolved.is_some(), "delivery_hold"),
        (!state.steered.is_empty(), "steer"),
        (!state.held_drafts.is_empty(), "draft_transfer"),
        (state.has_leases(), "work"),
        (!state.notices.is_empty(), "notice"),
        (state.supervisor.is_some(), "supervisor"),
        (
            matches!(state.pause_reason, Some(PauseReason::Unknown(_))),
            "pause_reason",
        ),
    ];
    let open = checks.into_iter().filter(|(is, _)| *is);
    open.map(|(_, name)| Refusal::Hub(name)).collect()
}

/// What still waits in a session. A return would take it along, but a session of the
/// delivery trial has to be empty first. Only a prompt that nobody has seen after its
/// turn may go: as a draft with its full text, which every release can show.
#[must_use]
pub fn waiting(state: &State) -> Vec<Refusal> {
    let checks = [
        (!state.queue.is_empty(), "queue"),
        (!state.drafts.is_empty(), "drafts"),
        (state.sent.is_some() && !state.unshown(), "prompt_in_flight"),
        (state.wakeup.is_some(), "wakeup"),
        (!state.deferred.is_empty(), "draft_due"),
        (state.editing.is_some(), "editing"),
        (state.delivery_hold.is_some(), "delivery_hold"),
        (state.has_leases(), "work"),
        (!state.notices.is_empty(), "notice"),
    ];
    let waits = checks.into_iter().filter(|(is, _)| *is);
    waits.map(|(_, name)| Refusal::Hub(name)).collect()
}

/// The Hub knows no hold of the storm guard. What waits here would leave there.
pub fn holds_prompts(held: bool) -> Option<Refusal> {
    held.then_some(Refusal::Hub("automatic_prompts_held"))
}

/// An unconfirmed or unshown prompt becomes a draft that only a person can send. The rules
/// do it, as if a search had found nothing.
fn park(session: &str, generation: u64, state: &State, now_ms: i64) -> Result<State> {
    let Some(sent) = &state.sent else {
        return Ok(state.clone());
    };
    let no_trace = Rule::NoTrace {
        epoch: sent.epoch,
        own: Vec::new(),
        absent: sought(session, generation, sent),
    };
    let state = decided(state, no_trace, now_ms)?;
    ensure!(state.sent.is_none(), "a prompt is still on its way");
    Ok(state)
}

/// What the rules make of the state, while nothing can leave.
fn decided(state: &State, command: Rule, now_ms: i64) -> Result<State> {
    let facts = Facts {
        prompts_held: false,
        open: false,
        unread: true,
        context: Context::Held { except: None },
        known: Vec::new(),
    };
    let input = Input { facts, command };
    let out = Session::decide(state, input, Now::from_unix_ms(now_ms));
    Ok(out.map_err(super::super::Refused)?.state)
}

fn rows(state: &State, texts: &shown::Texts) -> Result<(Vec<QueuedMessage>, Vec<QueuedMessage>)> {
    let shown = shown::rows(state, texts.clone());
    let give = |rows: Vec<crate::core::ActorRow>| {
        let rows = rows.into_iter().map(|row| {
            ensure!(row.text, "an item has no text");
            Ok(row.row)
        });
        rows.collect::<Result<Vec<_>>>()
    };
    Ok((give(shown.queue)?, give(shown.drafts)?))
}

/// The draft that [`export`] made of the prompt on its way, and the message IDs under
/// which that can have left.
pub fn parked(
    (session, generation): (&str, u64),
    state: &State,
    drafts: &[QueuedMessage],
) -> Option<(QueuedMessage, Vec<String>)> {
    let sent = state.sent.as_ref()?;
    let recovery = format!("{}{}", build::RECOVERY, sent.item.id);
    let its = |draft: &&QueuedMessage| draft.id == recovery || draft.id == sent.item.id;
    let draft = drafts.iter().find(its)?;
    Some((draft.clone(), sought(session, generation, sent)))
}

/// The open row by the ID that the Hub has for it, and its token.
pub fn editing(state: &State, drafts: &[QueuedMessage]) -> Option<(String, Option<String>)> {
    let open = state.editing.as_ref()?;
    let recovery = format!("{}{}", build::RECOVERY, open.id);
    let is_recovery = drafts.iter().any(|draft| draft.id == recovery);
    let row = if is_recovery {
        recovery
    } else {
        open.id.clone()
    };
    Some((row, open.token.clone()))
}

/// The wait that the Hub reads of a queue. The one from before the move stays
/// if it means the same.
fn wait(state: &State, old: Option<&Value>, now_ms: i64) -> Value {
    let head = state.queue.first();
    let before = build::waits(old, head);
    // Nobody but a person sends one again that was refused for good.
    let returned = state.returned_head();
    let passing = returned.filter(|back| back.passes);
    // The Hub shows why this one stays, and does not send it either.
    let not_stored = returned.filter(|back| back.reason.as_deref() == Some(NOT_STORED));
    let target = state.requests.awaits_target;
    // It may name a prompt that is not the head any more.
    let of_head = head.is_some_and(|head| {
        let named = old.and_then(|old| old.get("retry_dispatch")?.as_str());
        named.is_none() || named == head.cmid.as_deref()
    });
    if of_head
        && before.came_back.as_ref() == passing.or(not_stored)
        && before.awaits_target == target
    {
        return old.cloned().unwrap_or_default();
    }
    let named = passing.and_then(|_| head?.cmid.as_ref());
    if not_stored.is_some() && !target {
        let cmid = head.and_then(|head| head.cmid.as_ref());
        return json!({"reason": NOT_STORED, "since_ms": now_ms, FOR_PERSON_FIELD: [cmid]});
    }
    if named.is_none() && !target {
        return Value::Null;
    }
    let reason = passing.and_then(|back| back.reason.as_deref());
    let mut wait = json!({"reason": reason.unwrap_or(TARGET_REASON), "since_ms": now_ms});
    if let Some(cmid) = named {
        wait["retry_dispatch"] = json!(cmid);
    }
    if target {
        wait["retry_target"] = json!(true);
    }
    wait
}

/// What the main Store does not have yet.
pub struct Sides<'a> {
    pub generation: u64,
    pub state: &'a State,
    /// What the Hub says of the Trash.
    pub trash: trash::State,
    pub texts: &'a shown::Texts,
    pub records: &'a stored_back::Records,
    /// The old rows in the main Store.
    pub stored: &'a StoredSession,
    pub echoes: &'a [Echo],
}

/// The message IDs of attempts whose text is in what goes back, or in the transcript.
/// Nobody can say that of any other attempt, whatever the state says of its turn.
fn settled(sides: &Sides<'_>) -> BTreeSet<String> {
    let (session, state) = (&sides.stored.id, sides.state);
    let mut ids: BTreeSet<String> = (sides.echoes.iter())
        .map(|echo| echo.cmid.clone())
        .collect();
    let mut items = BTreeSet::new();
    if let Some(sent) = &state.sent {
        ids.extend(sought(session, sides.generation, sent));
        items.insert(&sent.item.id);
    }
    for item in state.queue.iter().chain(&state.drafts) {
        ids.extend(item.cmid.clone());
        items.insert(&item.id);
    }
    // One item can have left more than once, also under the ID of the attempt.
    for sent in &sides.records.sent {
        if items.contains(&sent.item) {
            ids.extend(sent.cmid.clone());
            ids.insert(attempt_cmid(session, sent.generation, sent.epoch));
        }
    }
    ids
}

/// # Errors
/// [`super::Stays`], or when something cannot be read.
pub fn export(sides: &Sides<'_>, now_ms: i64) -> Result<Back> {
    let stored = sides.stored;
    let settled = settled(sides);
    let open = stored_back::open(stored, &settled);
    super::Stays::check(refusals(sides.state).into_iter().chain(open))?;
    let mut state = park(&stored.id, sides.generation, sides.state, now_ms)?;
    state.in_trash(sides.trash.clone());
    if state.restored {
        state = decided(&state, Rule::KeepMissed, now_ms)?;
    }
    let (queue, drafts) = rows(&state, sides.texts)?;
    let old = |prefix: &str| stored.settings.get(prefix).filter(|value| !value.is_null());
    let flag = |on: bool| if on { json!(true) } else { Value::Null };
    let restart = state.restart.as_ref().map_or(Value::Null, |one| json!(one));
    let settings = [
        // The Hub stores "no" here as well, and it means the same as nothing.
        (keys::SESSION_QUEUE_PAUSED_PREFIX, json!(state.is_paused())),
        (keys::SESSION_PAUSE_REASON_PREFIX, json!(state.pause_reason)),
        (keys::SESSION_HIBERNATED_PREFIX, flag(state.stop.hibernated)),
        (keys::SESSION_FAILURE_HOLD_PREFIX, flag(state.stop.failed)),
        (keys::SESSION_STOP_ASKED_PREFIX, flag(state.stop_asked)),
        (keys::SESSION_AUTOMATIC_RESTART_PREFIX, restart),
        (
            keys::SESSION_DELIVERY_HOLD_PREFIX,
            json!(state.delivery_hold),
        ),
        (
            keys::SESSION_RESOURCE_WAIT_PREFIX,
            wait(&state, old(keys::SESSION_RESOURCE_WAIT_PREFIX), now_ms),
        ),
        (
            keys::SESSION_HELD_SENDS_PREFIX,
            stored_back::receipts(sides.records, stored),
        ),
    ];
    let nothing = |value: &Value| {
        value.is_null() || *value == json!(false) || value.as_array().is_some_and(Vec::is_empty)
    };
    let settings =
        settings
            .into_iter()
            .filter(|(prefix, value)| match stored.settings.get(*prefix) {
                Some(before) => before != value && !(nothing(before) && nothing(value)),
                None => !nothing(value),
            });
    let settings = settings.collect();
    let all: Vec<_> = queue.iter().chain(&drafts).collect();
    let mut dispatches = stored_back::dispatches(sides.records, stored, &all, sides.echoes)
        .context("the records of its prompts")?;
    // Their rows in the ledger may say that they arrived, but their text is in a draft
    // or a queue now. The Hub must neither wait for an echo nor make another draft, also
    // when it finds the record of such an attempt at the next start.
    let parked = (sides.state.sent.iter())
        .flat_map(|sent| sought(&stored.id, sides.generation, sent))
        .chain(stored_back::recorded(stored, &settled));
    for cmid in parked {
        // One in the queue may still leave under its own ID, and an echo says enough.
        let goes = |row: &QueuedMessage| row.cmid.as_ref() == Some(&cmid);
        if queue.iter().any(goes) || sides.echoes.iter().any(|echo| echo.cmid == cmid) {
            continue;
        }
        if let Some(its) = dispatches.iter_mut().find(|one| one.cmid == cmid) {
            its.retired = true;
            continue;
        }
        let unrecorded = DeliveryOrigin::matrix("unrecorded");
        dispatches.push(Dispatch {
            cmid,
            origin: unrecorded.clone(),
            sender: unrecorded,
            at_ms: now_ms,
            retired: true,
            seq: 0,
        });
    }
    let wakeup = state.wakeup.as_ref().map(|held| {
        let text = sides.texts.get(&held.id).context("a wakeup has no text")?;
        anyhow::Ok((held.at_ms, text.text.clone()))
    });
    Ok(Back {
        wakeup: wakeup.transpose()?,
        queue,
        drafts,
        title: state.settings.title.clone(),
        config_preferences: state.settings.preferences.clone(),
        settings,
        dispatches,
        transfers: stored_back::transfers(sides.records, stored, now_ms),
        settled,
    })
}
