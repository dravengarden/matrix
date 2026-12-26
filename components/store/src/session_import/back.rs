//! What a session takes back to the main Store. The rows that it left there
//! are the old ones; whatever did not change since then stays as it was.
use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context as _, Result};
use rusqlite::params;
use serde_json::{Value, json};

use super::{Dispatch, Echo, HUB, Refusal, SETTINGS, Setting, StoredSession, Transfer, keys};
use crate::actor_ledger::{Connection, CoreTx};
use crate::delivery_origin::{DeliveryOrigin, compute_dispatch_origin};
use crate::model::QueuedMessage;
use crate::session_rows::SessionTables;
use crate::store::is_settled_attempt;

/// A prompt that the actor sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sent {
    pub cmid: Option<String>,
    /// As the rules of a session write it, or null.
    pub origin: Value,
    pub sender: Value,
    pub stage: String,
    pub at_ms: i64,
    pub item: String,
    /// Together with `epoch`, this attempt.
    pub generation: u64,
    pub epoch: u64,
}

/// What the ledger has of a session beside its state and its texts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Records {
    /// Without those of the Hub's time, in the order in which they left.
    pub sent: Vec<Sent>,
    pub messages: BTreeMap<String, i64>,
    /// Whether each still waits, and since when.
    pub requests: BTreeMap<String, (bool, i64)>,
    pub transfers: BTreeMap<String, (String, bool)>,
}

/// What the Hub still has open of a prompt while the actor has the session. It
/// would take that prompt for one of its own. The record of an attempt of the actor may
/// be the last place with the text, so it stays open until its message ID is `settled`.
#[must_use]
pub fn open(stored: &StoredSession, settled: &BTreeSet<String>) -> Vec<Refusal> {
    const OPEN: &[&str] = &[
        keys::SESSION_IN_FLIGHT_PROMPTS_PREFIX,
        keys::SESSION_CANCELLED_PROMPTS_PREFIX,
        keys::SESSION_STEER_RESERVATIONS_PREFIX,
        keys::SESSION_PENDING_UNDELIVERED_NOTICES_PREFIX,
    ];
    let checks = SETTINGS.iter().filter(|(prefix, _)| OPEN.contains(prefix));
    // Null: it was taken back, as on the way there. Most real sessions have one.
    let set = |prefix: &str| stored.settings.get(prefix).filter(|value| !value.is_null());
    let found = checks.filter_map(|(prefix, setting)| match setting {
        Setting::Settled(check) if *prefix == keys::SESSION_IN_FLIGHT_PROMPTS_PREFIX => {
            check(&without_settled(set(prefix)?, settled))
        }
        Setting::Settled(check) => check(set(prefix)?),
        _ => None,
    });
    found.collect()
}

fn attempts(value: &Value) -> Option<&Vec<Value>> {
    let prompts = value.get("prompts").and_then(Value::as_array);
    value.as_array().or(prompts)
}

/// What cannot be read stays, and is refused.
fn without_settled(value: &Value, settled: &BTreeSet<String>) -> Value {
    let Some(rows) = attempts(value) else {
        return value.clone();
    };
    let open = |row: &&Value| {
        let prompt = row.get("prompt");
        !prompt.is_some_and(|prompt| is_settled_attempt(prompt, settled))
    };
    let rows = rows.iter().filter(open).cloned().collect();
    if value.is_array() {
        return Value::Array(rows);
    }
    let mut value = value.clone();
    value["prompts"] = Value::Array(rows);
    value
}

/// The message IDs of the records that [`open`] lets pass.
#[must_use]
pub fn recorded(stored: &StoredSession, settled: &BTreeSet<String>) -> Vec<String> {
    let value = stored.settings.get(keys::SESSION_IN_FLIGHT_PROMPTS_PREFIX);
    let rows = value.and_then(attempts).into_iter().flatten();
    let prompts = rows.filter_map(|row| row.get("prompt"));
    let its = prompts.filter(|prompt| is_settled_attempt(prompt, settled));
    let ids = its.filter_map(|prompt| prompt.get("cmid")?.as_str());
    ids.map(str::to_owned).collect()
}

/// # Errors
/// When the ledger cannot be read.
pub fn records(db: &Connection, session: &str) -> Result<Records> {
    let mut records = Records::default();
    let mut query = db.prepare(
        "SELECT cmid, origin, sender, stage, left_at_ms, item_id, generation, epoch
         FROM core_session_prompts
         WHERE session_id=? AND generation<>? ORDER BY generation, epoch",
    )?;
    let sent = query.query_map(params![session, HUB], |row| {
        let text = |at| row.get::<_, String>(at);
        let attempt = (text(5)?, row.get(6)?, row.get(7)?);
        let sent = (row.get(0)?, text(1)?, text(2)?, row.get(3)?, row.get(4)?);
        Ok((sent, attempt))
    })?;
    for sent in sent {
        let ((cmid, origin, sender, stage, at_ms), (item, generation, epoch)) = sent?;
        records.sent.push(Sent {
            cmid,
            origin: serde_json::from_str(&origin)?,
            sender: serde_json::from_str(&sender)?,
            stage,
            at_ms,
            item,
            generation,
            epoch,
        });
    }
    let mut query =
        db.prepare("SELECT kind, id, state, at_ms FROM core_session_commands WHERE session_id=?")?;
    let commands = query.query_map([session], |row| {
        let text = |at| row.get::<_, String>(at);
        Ok((text(0)?, text(1)?, text(2)?, row.get(3)?))
    })?;
    for command in commands {
        let (kind, id, state, at_ms) = command?;
        if kind == "message" {
            records.messages.insert(id, at_ms);
        } else {
            records.requests.insert(id, (state == "waiting", at_ms));
        }
    }
    let mut query = db.prepare(
        "SELECT transfer_id, record, ended FROM core_session_transfers WHERE session_id=?",
    )?;
    let transfers = query.query_map([session], |row| {
        Ok((row.get(0)?, (row.get(1)?, row.get(2)?)))
    })?;
    records.transfers = transfers.collect::<rusqlite::Result<_>>()?;
    Ok(records)
}

fn origin(from: &Value) -> Result<Option<DeliveryOrigin>> {
    let text = |name: &str| Some(from.get(name)?.as_str()?.to_owned());
    Ok(Some(match text("actor").as_deref() {
        None if from.is_null() => return Ok(None),
        Some("owner") => DeliveryOrigin::Owner,
        Some("automation") => DeliveryOrigin::Automation,
        Some("peer") => DeliveryOrigin::Peer {
            from_session: text("from_session").context("a peer without its session")?,
        },
        Some("controller") => {
            DeliveryOrigin::matrix(text("source").context("a source without its name")?)
        }
        _ => anyhow::bail!("an unknown origin of a prompt"),
    }))
}

/// The records of prompts that the Hub needs so that it takes every message ID
/// that the actor knows for a repeat. `rows` are those that go back, `echoes` the IDs in the transcript.
///
/// # Errors
/// When the ledger has a record that this release does not know.
pub fn dispatches(
    records: &Records,
    stored: &StoredSession,
    rows: &[&QueuedMessage],
    echoes: &[Echo],
) -> Result<Vec<Dispatch>> {
    let mut found: BTreeMap<&str, Dispatch> = BTreeMap::new();
    for sent in &records.sent {
        let Some(cmid) = &sent.cmid else { continue };
        // It is in the queue, or was taken out of it unsent.
        if sent.stage == "returned" {
            continue;
        }
        let sender = origin(&sent.sender)?;
        let dispatch = Dispatch {
            cmid: cmid.clone(),
            origin: compute_dispatch_origin(origin(&sent.origin)?.as_ref(), sender.as_ref()),
            sender: sender.context("a prompt without a sender")?,
            at_ms: sent.at_ms,
            // Nobody knows whether it arrived, so no one may send it again.
            retired: matches!(sent.stage.as_str(), "parked" | "unconfirmed"),
            seq: 0,
        };
        let retired = found.get(cmid.as_str()).is_some_and(|known| known.retired);
        let retired = retired || dispatch.retired;
        found.insert(
            cmid,
            Dispatch {
                retired,
                ..dispatch
            },
        );
    }
    // The Hub finds these elsewhere, or they may still leave.
    let removed = stored.settings.get(keys::SESSION_REMOVED_PROMPTS_PREFIX);
    let removed = removed.and_then(Value::as_array).into_iter().flatten();
    let elsewhere: BTreeSet<&str> = (stored.dispatches.iter().map(|known| known.cmid.as_str()))
        .chain(echoes.iter().map(|echo| echo.cmid.as_str()))
        .chain(rows.iter().filter_map(|row| row.cmid.as_deref()))
        .chain(removed.filter_map(Value::as_str))
        .collect();
    let unrecorded = DeliveryOrigin::matrix("unrecorded");
    for (id, at_ms) in &records.messages {
        if found.contains_key(id.as_str()) || elsewhere.contains(id.as_str()) {
            continue;
        }
        let dispatch = Dispatch {
            cmid: id.clone(),
            origin: unrecorded.clone(),
            sender: unrecorded.clone(),
            at_ms: *at_ms,
            retired: true,
            seq: 0,
        };
        found.insert(id, dispatch);
    }
    let mut found: Vec<_> = found.into_values().collect();
    found.sort_by_key(|dispatch| dispatch.at_ms);
    Ok(found)
}

/// The answers to moves of drafts that the main Store does not have.
#[must_use]
pub fn transfers(records: &Records, stored: &StoredSession, now_ms: i64) -> Vec<Transfer> {
    let known = |id: &str| stored.transfers.iter().any(|transfer| transfer.id == id);
    let new = records.transfers.iter().filter(|(id, _)| !known(id));
    new.map(|(id, (record, ended))| Transfer {
        id: id.clone(),
        record: record.clone(),
        answered_at_ms: now_ms,
        ended_at_ms: ended.then_some(now_ms),
    })
    .collect()
}

/// The setting with the receipts for commands that ended. An old entry stays as
/// it is.
#[must_use]
pub fn receipts(records: &Records, stored: &StoredSession) -> Value {
    let id = |entry: &Value| {
        let id = entry.as_str().or_else(|| entry.get("cmid")?.as_str());
        id.map(str::to_owned)
    };
    let waits = |id: &str| records.requests.get(id).is_some_and(|(waits, _)| *waits);
    let old = stored.settings.get(keys::SESSION_HELD_SENDS_PREFIX);
    let mut entries: Vec<Value> = old.and_then(Value::as_array).cloned().unwrap_or_default();
    entries.retain(|entry| id(entry).is_some_and(|id| !waits(&id)));
    let known: BTreeSet<String> = entries.iter().filter_map(id).collect();
    let new = records.requests.iter();
    let mut new: Vec<_> = new
        .filter(|(id, (waits, _))| !waits && !known.contains(*id))
        .map(|(id, (_, at_ms))| (*at_ms, id))
        .collect();
    new.sort_unstable();
    entries.extend(
        new.into_iter()
            .map(|(at_ms, id)| json!({"cmid": id, "at_ms": at_ms})),
    );
    entries.into()
}

/// The Hub has the session from this commit on. The state of the actor keeps
/// no item either.
///
/// # Errors
/// When the actor does not own the session.
pub fn hand_over(tx: &CoreTx<'_, SessionTables>, session: &str) -> Result<()> {
    for item in crate::session_rows::item_ids(tx, session)? {
        crate::session_rows::drop_item(tx, session, &item)?;
    }
    crate::session_rows::give_back(tx, session)
}
