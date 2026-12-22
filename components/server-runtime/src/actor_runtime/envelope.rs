//! Translation between the Actor SDK's JSON proposal and the borrowed K1 inputs.
use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{CrashPoint, Turn, now_ms, turn::TurnContext};
use crate::actor_ledger::{
    Authority, EffectClass, EffectIntent, HomeWriter, LocalCas, Message, ObjectRef, Receipt,
    Transition, TurnMeta, Wake, is_reserved,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Proposal {
    actor_id: String,
    expected_version: i64,
    op_id: String,
    #[serde(default, deserialize_with = "explicit_state")]
    state: Option<Value>,
    events: Vec<Value>,
    messages: Vec<Outgoing>,
    wakes: Vec<Timer>,
    effects: Vec<Intent>,
    reservations: Vec<Hold>,
    resources: Vec<super::resources::ResourceChange>,
    objects: Vec<Blob>,
}

// An explicit JSON null replaces state. Only absence preserves it.
fn explicit_state<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(de).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Outgoing {
    recipient: String,
    payload: Value,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Timer {
    at_ms: i64,
    payload: Value,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Intent {
    effect_id: String,
    class: String,
    payload: Value,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Hold {
    effect_id: String,
    reserved_minor: i64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Blob {
    sha256: String,
    size_bytes: i64,
    content_type: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActorSnapshot {
    pub actor_id: String,
    pub version: i64,
    pub state: Value,
}

pub(super) fn amount(n: i64) -> Result<()> {
    ensure!(
        (0..=9_007_199_254_740_991).contains(&n),
        "expected nonnegative safe integer"
    );
    Ok(())
}

pub(super) fn digest(turn: &Turn<'_>) -> Result<[u8; 32]> {
    let mut input = turn.input.clone();
    input.sort_all_objects();
    Ok(Sha256::digest(serde_json::to_vec(&(
        "matrix.actor.v1",
        turn.actor,
        turn.op_id,
        input,
    ))?)
    .into())
}

pub(super) fn pin(cas: &LocalCas, digest: &str) -> Result<ObjectRef> {
    let bytes = cas.read(digest)?;
    cas.stage(&bytes)
}

pub(super) fn snapshot(
    writer: &HomeWriter,
    turn: &TurnContext,
    auth: Authority<'_>,
) -> Result<ActorSnapshot> {
    let now = now_ms();
    ensure!(turn.home_epoch == writer.epoch()?, "stale Home epoch");
    ensure!(
        (now - 30 * 86_400_000..=now).contains(&turn.created_at_ms),
        "expired or future envelope"
    );
    ensure!(
        !turn.actor.trim().is_empty() && !turn.op_id.trim().is_empty(),
        "missing identity"
    );
    ensure!(!is_reserved(&turn.actor), "actor unavailable");
    writer.checkpoints().with_reader(|db| {
        let (allowed, version, bytes) = db.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM deleted WHERE actor=?1)
                AND NOT EXISTS(SELECT 1 FROM revoked WHERE device=?2 AND generation>=?3)
                AND (a.owner_scope IS NULL OR a.owner_scope=?4),coalesce(a.revision,0),a.state
             FROM home LEFT JOIN actors a ON a.actor=?1",
            (&turn.actor, auth.device, auth.generation, auth.owner_scope),
            |row| {
                Ok((
                    row.get::<_, bool>(0)?,
                    row.get(1)?,
                    row.get::<_, Option<Vec<u8>>>(2)?,
                ))
            },
        )?;
        ensure!(allowed, "actor unavailable");
        let state = match bytes {
            None => Value::Null,
            Some(bytes) if version == 1 && bytes.first() == Some(&b'[') => {
                super::session::initial_state(&bytes, auth.owner_scope, &turn.actor)?
            }
            Some(bytes) => serde_json::from_slice::<Value>(&bytes)?
                .get("state")
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("unexpected actor state"))?,
        };
        Ok(ActorSnapshot {
            actor_id: turn.actor.to_owned(),
            version,
            state,
        })
    })
}

/// Commit what a Pack made (`output`) of a turn's `input`.
pub(super) fn commit(
    home: &mut super::Home,
    auth: Authority<'_>,
    turn: &TurnContext,
    snapshot: ActorSnapshot,
    (input, output): (&Value, Value),
    request_digest: [u8; 32],
    admitted_now: i64,
) -> Result<Receipt> {
    ensure!(!home.resources_fenced, "reopen Home after K3 failure");
    let writer = &mut home.writer;
    let t: Proposal = serde_json::from_value(output)?;
    ensure!(
        t.actor_id == turn.actor && t.op_id == turn.op_id,
        "Pack changed turn identity"
    );
    amount(t.expected_version)?;
    ensure!(t.expected_version == snapshot.version, "stale revision");
    super::resources::validate(writer, &turn.actor, &t.resources, admitted_now)?;
    let state = serde_json::to_vec(&json!({
        "state": t.state.unwrap_or(snapshot.state), "atMs": admitted_now, "opId": t.op_id
    }))?;
    let record = serde_json::to_vec(&json!({
        "input": input, "resources": t.resources, "events": t.events, "atMs": admitted_now
    }))?;
    let mut holds = BTreeMap::new();
    for hold in &t.reservations {
        amount(hold.reserved_minor)?;
        ensure!(
            holds.insert(&hold.effect_id, hold.reserved_minor).is_none(),
            "duplicate reservation"
        );
    }
    let mut ids = BTreeSet::new();
    let mut effects = Vec::new();
    let mut messages = Vec::new();
    let mut wakes = Vec::new();
    let encode = |value: &Value| serde_json::to_vec(value);
    let payloads = t
        .effects
        .iter()
        .map(|e| encode(&e.payload))
        .collect::<Result<Vec<_>, _>>()?;
    for (e, payload) in t.effects.iter().zip(&payloads) {
        ensure!(
            !e.effect_id.trim().is_empty() && ids.insert(&e.effect_id),
            "invalid effect identity"
        );
        effects.push(EffectIntent {
            effect_id: &e.effect_id,
            class: match e.class.as_str() {
                "idempotent" => EffectClass::Idempotent,
                "authoritative" => EffectClass::Authoritative,
                "unverifiable" => EffectClass::Unverifiable,
                _ => anyhow::bail!("invalid effect class"),
            },
            payload,
            reservation: holds.remove(&e.effect_id).unwrap_or_default(),
        });
    }
    ensure!(holds.is_empty(), "reservation without effect");
    let message_bytes = t
        .messages
        .iter()
        .map(|m| encode(&m.payload))
        .collect::<Result<Vec<_>, _>>()?;
    for (m, payload) in t.messages.iter().zip(&message_bytes) {
        ensure!(!m.recipient.trim().is_empty(), "missing recipient");
        messages.push(Message {
            recipient: &m.recipient,
            payload,
        });
    }
    let wake_bytes = t
        .wakes
        .iter()
        .map(|w| encode(&w.payload))
        .collect::<Result<Vec<_>, _>>()?;
    for (w, payload) in t.wakes.iter().zip(&wake_bytes) {
        amount(w.at_ms)?;
        wakes.push(Wake {
            at_ms: w.at_ms,
            payload,
        });
    }
    let mut objects = Vec::new();
    for blob in &t.objects {
        amount(blob.size_bytes)?;
        ensure!(
            blob.content_type
                .as_ref()
                .is_none_or(|s| !s.trim().is_empty()),
            "invalid content type"
        );
        let bytes = writer.cas().read(&blob.sha256)?;
        ensure!(
            i64::try_from(bytes.len())? == blob.size_bytes,
            "CAS size mismatch"
        );
        objects.push(writer.cas().stage(&bytes)?);
    }
    CrashPoint::BeforeCommit.hit();
    let transition = Transition {
        priority: turn.priority,
        authority: auth,
        actor: &turn.actor,
        home_epoch: turn.home_epoch,
        expected_revision: t.expected_version,
        op_id: &turn.op_id,
        request_digest,
        created_at_ms: turn.created_at_ms,
        state: &state,
        messages: &messages,
        wakes: &wakes,
        effects: &effects,
        objects: &objects,
    };
    let receipt = writer.commit_turn(
        &transition,
        TurnMeta {
            component: Some(&turn.component),
            delivery: turn.delivery,
            record: Some(&record),
        },
    )?;
    CrashPoint::AfterCommit.hit();
    if !receipt.replay {
        home.activate(&turn.actor, turn.home_epoch, &t.resources, admitted_now)?;
    }
    Ok(receipt)
}

// Avoid re-executing a Pack after a lost ACK, even across a generation
// change. HomeWriter repeats the comparison transactionally for racing turns.
pub(super) fn replay(
    writer: &HomeWriter,
    turn: &TurnContext,
    digest: [u8; 32],
) -> Result<Option<Receipt>> {
    writer.checkpoints().with_reader(|db| {
        let mut query = db.prepare("SELECT receipt,revision,actor,request_digest FROM seen_ops
            JOIN log USING(receipt) WHERE owner_scope=?1 AND op_id=?2 AND
            (created_at_ms>=?3 OR EXISTS(SELECT 1 FROM effects e WHERE e.receipt=seen_ops.receipt AND charged IS NULL))")?;
        let mut rows = query.query((&turn.owner_scope,&turn.op_id,now_ms()-30*86_400_000))?;
        let Some(row) = rows.next()? else {return Ok(None)};
        ensure!(row.get::<_,String>(2)? == turn.actor && row.get::<_,Vec<u8>>(3)? == digest, "operation conflict");
        Ok(Some(Receipt {id:row.get(0)?,revision:row.get(1)?,replay:true}))
    })
}
