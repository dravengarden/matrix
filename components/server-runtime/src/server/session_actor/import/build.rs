//! The state of the actor, made of what the main Store and the Hub have.
use std::collections::BTreeSet;

use anyhow::{Context as _, Result};
use serde_json::Value;

use super::{Import, Stays, Text, timers};
use crate::{
    account_protection,
    agent_model::{SCHED_PREFIX, WAKEUP_PREFIX},
    core::Leaving,
    matrix_session_rules::{
        Now, Status,
        request::{self, Receipts, Request},
        restart::Interruption,
        session::{
            CameBack, Delivery, Editor, Identity, Item, Kind, Origin, PauseReason, Schedule,
            Session, Settings, State, Wakeup,
        },
        snapshot, stop,
    },
    model::{Delivery as StoredDelivery, QueuedMessage, settings_keys as keys},
    prompt_origin::DeliveryOrigin,
    session_import::{self, Echo, Refusal, StoredSession},
};

/// The ID of a draft that Matrix made of a prompt that may have arrived is this
/// and the ID of the item.
pub(super) const RECOVERY: &str = super::super::SAVED;

/// Both sides of a session that wants to leave.
pub struct Sides<'a> {
    pub stored: &'a StoredSession,
    pub hub: &'a Leaving,
    /// Every message ID of its transcript.
    pub echoes: &'a [Echo],
    pub managed: bool,
    pub automated: bool,
}

fn setting<'a>(stored: &'a StoredSession, prefix: &str) -> Option<&'a Value> {
    (stored.settings.get(prefix)).filter(|value| !value.is_null())
}

fn flag(stored: &StoredSession, prefix: &str) -> bool {
    setting(stored, prefix) == Some(&Value::Bool(true))
}

fn waits_for_person(stored: &StoredSession) -> bool {
    setting(stored, keys::SESSION_PAUSE_REASON_PREFIX).is_some()
}

/// What the two sides say differently.
#[must_use]
pub fn differences(sides: &Sides<'_>) -> Vec<Refusal> {
    let (stored, hub) = (sides.stored, sides.hub);
    let rows = |rows: Option<Vec<QueuedMessage>>| rows.map(|rows| serde_json::json!(rows));
    let column = |name: &str| stored.columns.get(name).and_then(Value::as_str);
    let preferences = column("config_preferences").map(serde_json::from_str::<Value>);
    let flags = stop::State {
        hibernated: flag(stored, keys::SESSION_HIBERNATED_PREFIX),
        failed: flag(stored, keys::SESSION_FAILURE_HOLD_PREFIX),
        // The Store does not have it.
        recycled: hub.stop.recycled,
    };
    let checks = [
        (
            rows(stored.queue()) == Some(serde_json::json!(hub.queue)),
            "queue_differs",
        ),
        (
            rows(stored.drafts()) == Some(serde_json::json!(hub.drafts)),
            "drafts_differ",
        ),
        (column("title") == Some(&hub.title), "title_differs"),
        (
            matches!(&preferences, Some(Ok(found)) if *found == hub.config_preferences),
            "options_differ",
        ),
        (
            // The reason alone pauses, whatever an older release wrote.
            (flag(stored, keys::SESSION_QUEUE_PAUSED_PREFIX) || waits_for_person(stored))
                == hub.paused,
            "pause_differs",
        ),
        (flags == hub.stop, "stop_differs"),
        (settings_match(stored, hub), "settings_differ"),
        (stored.wakeup == hub.wakeup, "wakeup_differs"),
    ];
    let differs = checks.into_iter().filter(|(same, _)| !same);
    differs.map(|(_, name)| Refusal::Hub(name)).collect()
}

fn settings_match(stored: &StoredSession, hub: &Leaving) -> bool {
    (hub.settings.iter()).all(|(prefix, value)| setting(stored, prefix) == value.as_ref())
}

fn origin(from: &DeliveryOrigin) -> Result<Origin> {
    Ok(serde_json::from_value(session_import::origin(from))?)
}

fn item(row: &QueuedMessage) -> Result<(Item, Text)> {
    let recovery = row.id.strip_prefix(RECOVERY);
    let cmid = row.cmid.as_deref().unwrap_or_default();
    let kind = if recovery.is_some() {
        Kind::Recovery
    } else if cmid.starts_with(SCHED_PREFIX) || cmid.starts_with(WAKEUP_PREFIX) {
        Kind::Timer
    } else {
        Kind::Prompt
    };
    let schedule = row.schedule.as_ref().map(|at| {
        let by = at.scheduled_by.as_ref().map(origin).transpose()?;
        let delivery = match at.delivery {
            StoredDelivery::Back => Delivery::Queue,
            StoredDelivery::Front => Delivery::Front,
        };
        anyhow::Ok(Schedule {
            at_ms: at.fire_at_ms,
            delivery,
            by,
        })
    });
    let item = Item {
        id: recovery.unwrap_or(&row.id).to_owned(),
        cmid: row.cmid.clone(),
        kind,
        origin: row.origin.as_ref().map(origin).transpose()?,
        by: row.initiator.as_ref().map(origin).transpose()?,
        schedule: schedule.transpose()?,
        request: row.explicit.as_ref().map(|held| Request {
            command: held.command.clone(),
        }),
    };
    let text = Text {
        text: row.text.clone(),
        content: row.content.clone(),
    };
    Ok((item, text))
}

/// Whether the starts of a session that nobody asked for are counted. The default
/// account and the named ones have the same rule here.
pub fn counts_restarts(provider: &str) -> bool {
    let table = account_protection::of(provider, false).counts_restarts();
    let older = provider == "claude-code";
    account_protection::covers("actor_starts", provider, older, table)
}

/// What of the queue has no place in the state of an actor.
fn unfit(queue: &[Item], drafts: &[Item]) -> Vec<Refusal> {
    let all = || queue.iter().chain(drafts);
    let ids: BTreeSet<_> = all().map(|item| &item.id).collect();
    let cmids: Vec<_> = all().filter_map(|item| item.cmid.as_ref()).collect();
    let requested = |items: &[Item]| items.iter().any(|item| item.request.is_some());
    let checks = [
        (ids.len() != all().count(), "duplicate_row"),
        (
            cmids.iter().collect::<BTreeSet<_>>().len() != cmids.len(),
            "duplicate_message_id",
        ),
        (
            queue.iter().any(|item| item.kind == Kind::Recovery),
            "queued_recovery_draft",
        ),
        (
            queue.iter().any(|item| item.schedule.is_some()),
            "queued_schedule",
        ),
        (
            (drafts.iter()).any(|item| item.kind == Kind::Recovery && item.schedule.is_some()),
            "scheduled_recovery_draft",
        ),
        (
            requested(queue.get(1..).unwrap_or_default()) || requested(drafts),
            "request_behind_the_head",
        ),
    ];
    let unfit = checks.into_iter().filter(|(is, _)| *is);
    unfit.map(|(_, name)| Refusal::Hub(name)).collect()
}

/// What the stored wait of the queue means for the actor.
pub(super) struct Waits {
    pub came_back: Option<CameBack>,
    pub awaits_target: bool,
}

pub(super) fn waits(wait: Option<&Value>, head: Option<&Item>) -> Waits {
    let text = |name: &str| wait.and_then(|wait| wait.get(name)?.as_str());
    let named = head.filter(|head| {
        let returned = text("retry_dispatch");
        returned.is_some() && head.cmid.as_deref() == returned
    });
    // A request goes all the same.
    let kept = head.filter(|head| head.request.is_none());
    let cmid = kept.and_then(|head| head.cmid.as_deref());
    let not_stored = cmid.is_some() && request::for_person(wait).any(|kept| Some(kept) == cmid);
    // Only one that nobody refused for good is named there.
    let came_back = if not_stored { head } else { named };
    Waits {
        came_back: came_back.map(|head| CameBack {
            id: head.id.clone(),
            passes: !not_stored,
            reason: if not_stored {
                Some(request::NOT_STORED.to_owned())
            } else {
                text("reason").map(str::to_owned)
            },
        }),
        awaits_target: wait.is_some_and(request::awaits_target),
    }
}

/// Everything that the actor gets, or why the session stays.
///
/// # Errors
/// [`Stays`], or when a row cannot be read.
pub fn import(sides: &Sides<'_>, generation: u64, now_ms: i64) -> Result<Import> {
    let Sides { stored, hub, .. } = *sides;
    let mut reasons = session_import::refusals(stored);
    reasons.extend(hub.reasons.iter().map(|name| Refusal::Hub(name)));
    reasons.extend(differences(sides));
    let echoed = |cmid: &String| sides.echoes.iter().any(|echo| echo.cmid == *cmid);
    // Nobody knows what became of it. Its session stays until that is settled.
    let lost = !hub.awaited.iter().all(echoed);
    reasons.extend(lost.then_some(Refusal::Hub("prompt_unconfirmed")));
    Stays::check(reasons)?;

    let mut texts = Vec::new();
    let mut items = |rows: Option<Vec<QueuedMessage>>| {
        let rows = rows.context("the queue cannot be read")?;
        let items = rows.iter().map(|row| {
            let (item, text) = item(row)?;
            texts.push((item.id.clone(), text));
            Ok(item)
        });
        items.collect::<Result<Vec<_>>>()
    };
    let (queue, drafts) = (items(stored.queue())?, items(stored.drafts())?);
    Stays::check(unfit(&queue, &drafts))?;

    let wakeup = hub.wakeup.as_ref().map(|(at_ms, prompt)| {
        let id = format!("wakeup-{generation}-{at_ms}");
        let text = Text {
            text: prompt.clone(),
            content: Vec::new(),
        };
        texts.push((id.clone(), text));
        Wakeup { id, at_ms: *at_ms }
    });

    let wait = setting(stored, keys::SESSION_RESOURCE_WAIT_PREFIX);
    // The actor keeps only its head for a person.
    let behind = queue.iter().skip(1).filter_map(|item| item.cmid.as_deref());
    let mut behind = behind.filter(|cmid| request::for_person(wait).any(|kept| kept == *cmid));
    Stays::check(
        (behind.next().is_some()).then_some(Refusal::Hub("not_recorded_behind_the_head")),
    )?;
    let now = Now::from_unix_ms(now_ms);
    let receipts = setting(stored, keys::SESSION_HELD_SENDS_PREFIX);
    let mut receipts = Receipts::restored(receipts, now);
    let mut heads: Vec<_> = queue
        .iter()
        .map(|item| request::Row {
            id: item.id.clone(),
            request: item.request.clone(),
        })
        .collect();
    let (requests, corrected) = request::restore(&mut receipts, wait, &mut heads, now);
    // The Hub corrects this at its start and stores it with the next change.
    Stays::check(corrected.then_some(Refusal::Hub("request_has_ended")))?;

    let restart = setting(stored, keys::SESSION_AUTOMATIC_RESTART_PREFIX);
    let provider = stored.columns.get("provider").and_then(Value::as_str);
    let identity = Identity {
        counts_restarts: counts_restarts(provider.unwrap_or_default()),
        timer_prefix: format!("{SCHED_PREFIX}{}-", stored.id),
        managed: sides.managed,
        automated: sides.automated,
        born_at_ms: (stored.columns.get("created_at_ms"))
            .and_then(Value::as_i64)
            .context("a session without a birth")?,
    };
    let waits = waits(wait, queue.first());
    let state = State {
        stop: hub.stop,
        restart: restart.cloned().map(serde_json::from_value).transpose()?,
        requests,
        paused: hub.paused,
        pause_reason: waits_for_person(stored).then_some(PauseReason::MayHaveBeenSent),
        settings: Settings {
            title: Some(hub.title.clone()),
            preferences: Some(hub.config_preferences.clone()),
        },
        came_back: waits.came_back,
        interrupted: (hub.rule_status == Status::Interrupted).then_some(
            if hub.interrupted_by_restart {
                Interruption::Restart
            } else {
                Interruption::Other
            },
        ),
        stop_asked: flag(stored, keys::SESSION_STOP_ASKED_PREFIX),
        queue,
        drafts,
        editing: (hub.editing.clone()).map(|(row, token)| Editor {
            id: row.strip_prefix(RECOVERY).unwrap_or(&row).to_owned(),
            token,
        }),
        editing_epoch: hub.editing_epoch,
        delivery_hold: setting(stored, keys::SESSION_DELIVERY_HOLD_PREFIX)
            .and_then(|operation| Some(operation.as_str()?.to_owned())),
        wakeup,
        unattended: hub.unattended,
        clear_generation: u64::try_from(stored.clear_generation)?,
        ..State::new(identity, hub.rule_status)
    };
    let fits = snapshot::encode::<Session>(&state)
        .is_ok_and(|bytes| bytes.len() <= snapshot::MAX_BYTES - super::super::RESERVED_BYTES);
    Stays::check((!fits).then_some(Refusal::Hub("too_many_prompts")))?;
    Ok(Import {
        generation,
        state,
        texts,
        ids: session_import::ids(stored, sides.echoes, &hub.known)?,
        transfers: stored.transfers.clone(),
    })
}

/// The timers of its drafts and of its wakeup. One that is overdue says so: several of them do
/// not fire at once on one account.
pub(super) fn wakes(state: &State, generation: u64, now_ms: i64) -> Result<Vec<(i64, Value)>> {
    let due = state.drafts.iter().filter_map(|draft| {
        let at_ms = draft.schedule.as_ref()?.at_ms;
        Some(timers::Due {
            draft: draft.id.clone(),
            at_ms,
            generation,
            late: at_ms <= now_ms,
        })
    });
    let due = due.map(|due| Ok((due.at_ms, serde_json::to_value(due)?)));
    let wakeup = state.wakeup.iter().map(|held| {
        let due = timers::WakeupDue {
            wakeup: held.id.clone(),
            at_ms: held.at_ms,
            generation,
            late: held.at_ms <= now_ms,
        };
        Ok((held.at_ms, serde_json::to_value(due)?))
    });
    due.chain(wakeup).collect()
}
