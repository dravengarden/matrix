//! Translation between the Actor SDK's JSON proposal and the borrowed K1 inputs.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{
    CoreRows, Turn, admission::RevokedDevices, names, now_ms, resources::ResourceChange,
    turn::TurnContext,
};
use crate::actor_ledger::{
    Authority, EffectClass, EffectIntent, HomeWriter, Ledger, LedgerReads, LocalCas, Message,
    ObjectRef, Receipt, Transition, TransitionPriority, TurnMeta, Wake, WriteClass, is_reserved,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Proposal {
    pub actor_id: String,
    pub expected_version: i64,
    pub op_id: String,
    #[serde(default, deserialize_with = "explicit_state")]
    pub state: Option<Value>,
    pub events: Vec<Value>,
    pub messages: Vec<Outgoing>,
    pub wakes: Vec<Timer>,
    pub effects: Vec<Intent>,
    pub reservations: Vec<Hold>,
    pub resources: Vec<ResourceChange>,
    pub objects: Vec<Blob>,
}

// An explicit JSON null replaces state. Only absence preserves it.
fn explicit_state<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(de).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Outgoing {
    pub recipient: String,
    pub payload: Value,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Timer {
    pub at_ms: i64,
    pub payload: Value,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Intent {
    pub effect_id: String,
    pub class: String,
    pub payload: Value,
}
impl From<super::NewEffect> for Intent {
    fn from(effect: super::NewEffect) -> Self {
        let class = match effect.class {
            EffectClass::Idempotent => "idempotent",
            EffectClass::Authoritative => "authoritative",
            EffectClass::Unverifiable => "unverifiable",
        };
        Self {
            effect_id: effect.effect_id,
            class: class.into(),
            payload: effect.payload,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Hold {
    effect_id: String,
    reserved_minor: i64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Blob {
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

/// What a Pack answered, if it keeps to names that are not Core's.
pub(super) fn proposal(output: Value) -> Result<Proposal> {
    let proposal: Proposal = serde_json::from_value(output)?;
    for effect in &proposal.effects {
        ensure!(
            !names::is_own_effect(&effect.effect_id),
            "effect ID not for a Pack"
        );
    }
    for message in &proposal.messages {
        ensure!(
            !names::is_rust_actor(&message.recipient),
            "recipient not for a Pack"
        );
    }
    Ok(proposal)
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
    ledger: &Ledger,
    turn: &TurnContext,
    auth: Authority<'_>,
) -> Result<ActorSnapshot> {
    let now = now_ms();
    ensure!(turn.home_epoch == ledger.epoch(), "stale Home epoch");
    ensure!(
        (now - 30 * 86_400_000..=now).contains(&turn.created_at_ms),
        "expired or future envelope"
    );
    ensure!(
        !turn.actor.trim().is_empty() && !turn.op_id.trim().is_empty(),
        "missing identity"
    );
    ensure!(!is_reserved(&turn.actor), "actor unavailable");
    ledger.read(|db| {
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

struct OwnedEffect {
    id: String,
    class: EffectClass,
    payload: Vec<u8>,
    reservation: i64,
}

/// A valid proposal with its Objects staged, ready for the ledger's writer.
pub(super) struct Admitted {
    turn: Arc<TurnContext>,
    expected_revision: i64,
    request_digest: [u8; 32],
    admitted_now: i64,
    state: Vec<u8>,
    record: Vec<u8>,
    messages: Vec<(String, Vec<u8>)>,
    wakes: Vec<(i64, Vec<u8>)>,
    effects: Vec<OwnedEffect>,
    resources: Vec<ResourceChange>,
    objects: Vec<ObjectRef>,
}

impl Admitted {
    pub(super) fn new(
        cas: &LocalCas,
        turn: Arc<TurnContext>,
        snapshot: ActorSnapshot,
        input: &Value,
        t: Proposal,
        request_digest: [u8; 32],
        admitted_now: i64,
    ) -> Result<Self> {
        ensure!(
            t.actor_id == turn.actor && t.op_id == turn.op_id,
            "Pack changed turn identity"
        );
        amount(t.expected_version)?;
        ensure!(t.expected_version == snapshot.version, "stale revision");
        let state = serde_json::to_vec(&json!({
            "state": t.state.unwrap_or(snapshot.state), "atMs": admitted_now, "opId": t.op_id
        }))?;
        let record = serde_json::to_vec(&json!({
            "input": input, "resources": t.resources, "events": t.events, "atMs": admitted_now
        }))?;
        let mut messages = Vec::new();
        for m in t.messages {
            ensure!(!m.recipient.trim().is_empty(), "missing recipient");
            messages.push((m.recipient, serde_json::to_vec(&m.payload)?));
        }
        let mut wakes = Vec::new();
        for w in t.wakes {
            amount(w.at_ms)?;
            wakes.push((w.at_ms, serde_json::to_vec(&w.payload)?));
        }
        Ok(Self {
            expected_revision: t.expected_version,
            request_digest,
            admitted_now,
            state,
            record,
            messages,
            wakes,
            effects: effects(t.effects, t.reservations)?,
            resources: t.resources,
            objects: stage(cas, &t.objects)?,
            turn,
        })
    }

    fn bytes(&self) -> usize {
        let payloads = self.messages.iter().map(|(_, payload)| payload.len());
        let effects = self.effects.iter().map(|effect| effect.payload.len());
        self.state.len() + self.record.len() + payloads.sum::<usize>() + effects.sum::<usize>()
    }

    /// Blocking.
    pub(super) fn commit(
        self,
        ledger: &Ledger,
        revoked: RevokedDevices,
        rows: Option<CoreRows>,
    ) -> Result<Receipt> {
        let class = match self.turn.priority {
            TransitionPriority::Foreground => WriteClass::Command,
            TransitionPriority::Background => WriteClass::Background {
                bytes: self.bytes(),
            },
        };
        ledger.write(class, move |home| {
            let receipt = self.write(home, &revoked)?;
            if let Some(rows) = rows
                && !receipt.replay
            {
                rows(home, &receipt)?;
            }
            home.keep(self.objects);
            Ok(receipt)
        })
    }

    fn write(&self, home: &mut HomeWriter, revoked: &RevokedDevices) -> Result<Receipt> {
        let turn = &self.turn;
        let authority = turn.peer.authority(&turn.owner_scope)?;
        // The device may have been revoked while the Pack ran.
        revoked.check(authority)?;
        let messages: Vec<_> = self
            .messages
            .iter()
            .map(|(recipient, payload)| Message { recipient, payload })
            .collect();
        let wakes: Vec<_> = self
            .wakes
            .iter()
            .map(|(at_ms, payload)| Wake {
                at_ms: *at_ms,
                payload,
            })
            .collect();
        let effects: Vec<_> = self
            .effects
            .iter()
            .map(|effect| EffectIntent {
                effect_id: &effect.id,
                class: effect.class,
                payload: &effect.payload,
                reservation: effect.reservation,
            })
            .collect();
        let transition = Transition {
            priority: turn.priority,
            authority,
            actor: &turn.actor,
            home_epoch: turn.home_epoch,
            expected_revision: self.expected_revision,
            op_id: &turn.op_id,
            request_digest: self.request_digest,
            created_at_ms: turn.created_at_ms,
            state: &self.state,
            messages: &messages,
            wakes: &wakes,
            effects: &effects,
            objects: &self.objects,
        };
        let meta = TurnMeta {
            component: Some(&turn.component),
            delivery: turn.delivery,
            source: turn.source.clone(),
            record: Some(&self.record),
        };
        let receipt = home.commit_turn(&transition, meta)?;
        if !receipt.replay {
            let (now, changes) = (self.admitted_now, &self.resources);
            super::resources::validate(home.db(), &turn.actor, changes, now)?;
            super::resources::activate(home, &turn.actor, turn.home_epoch, changes, now)?;
        }
        Ok(receipt)
    }
}

fn effects(intents: Vec<Intent>, reservations: Vec<Hold>) -> Result<Vec<OwnedEffect>> {
    let mut holds = BTreeMap::new();
    for hold in reservations {
        amount(hold.reserved_minor)?;
        ensure!(
            holds.insert(hold.effect_id, hold.reserved_minor).is_none(),
            "duplicate reservation"
        );
    }
    let mut ids = BTreeSet::new();
    let mut effects = Vec::new();
    for e in intents {
        ensure!(
            !e.effect_id.trim().is_empty() && ids.insert(e.effect_id.clone()),
            "invalid effect identity"
        );
        effects.push(OwnedEffect {
            class: match e.class.as_str() {
                "idempotent" => EffectClass::Idempotent,
                "authoritative" => EffectClass::Authoritative,
                "unverifiable" => EffectClass::Unverifiable,
                _ => anyhow::bail!("invalid effect class"),
            },
            payload: serde_json::to_vec(&e.payload)?,
            reservation: holds.remove(&e.effect_id).unwrap_or_default(),
            id: e.effect_id,
        });
    }
    ensure!(holds.is_empty(), "reservation without effect");
    Ok(effects)
}

/// Pin published Objects until the commit. The disk work is done here, beside
/// the writer.
fn stage(cas: &LocalCas, blobs: &[Blob]) -> Result<Vec<ObjectRef>> {
    let mut objects = Vec::new();
    for blob in blobs {
        amount(blob.size_bytes)?;
        ensure!(
            blob.content_type
                .as_ref()
                .is_none_or(|s| !s.trim().is_empty()),
            "invalid content type"
        );
        let bytes = cas.read(&blob.sha256)?;
        ensure!(
            i64::try_from(bytes.len())? == blob.size_bytes,
            "CAS size mismatch"
        );
        objects.push(cas.stage(&bytes)?);
    }
    Ok(objects)
}

// Avoid re-executing a Pack after a lost ACK, even across a generation
// change. HomeWriter repeats the comparison transactionally for racing turns.
pub(super) fn replay(
    ledger: &Ledger,
    turn: &TurnContext,
    digest: [u8; 32],
) -> Result<Option<Receipt>> {
    ledger.read(|db| {
        let mut query = db.prepare("SELECT receipt,revision,actor,request_digest FROM seen_ops
            JOIN log USING(receipt) WHERE owner_scope=?1 AND op_id=?2 AND
            (created_at_ms>=?3 OR EXISTS(SELECT 1 FROM effects e WHERE e.receipt=seen_ops.receipt AND charged IS NULL))")?;
        let mut rows = query.query((&turn.owner_scope,&turn.op_id,now_ms()-30*86_400_000))?;
        let Some(row) = rows.next()? else {return Ok(None)};
        ensure!(row.get::<_,String>(2)? == turn.actor && row.get::<_,Vec<u8>>(3)? == digest, "operation conflict");
        Ok(Some(Receipt {id:row.get(0)?,revision:row.get(1)?,replay:true}))
    })
}
