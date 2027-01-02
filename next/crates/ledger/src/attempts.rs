//! Adapted from actor_ledger/effects.rs at 68e580ad7ad79c634f211474a3e522253b27a265.
//! All classes use one reservation. Only native reconciliation can resolve it.
use crate::Kept;
use crate::{Journal, decode, encode, id};
use actor_contract::{
    Attempt, AttemptRef, CommandAnswer, Effect, EffectResult, EffectResultTag, Input, Outcome,
    Unknown, UnknownTag,
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use std::panic::Location;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Waiting,
    Evaluated(Option<CommandAnswer>),
    Held(String),
    Possible(Attempt),
    Recorded(Attempt, Outcome),
}

/// Someone else has this claim. Found before the first write of this one, so
/// this caller committed nothing and may send nothing.
#[derive(Debug)]
pub struct Claimed {}

impl std::fmt::Display for Claimed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("already claimed")
    }
}

impl std::error::Error for Claimed {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub input: Input,
    pub status: Status,
}

pub(crate) fn lookup(
    db: &Connection,
    key: &str,
) -> Result<Option<(String, Attempt, Option<Outcome>)>> {
    let row = db
        .kept_row(
            "SELECT scope,destination,epoch,number,outcome FROM attempts WHERE attempt_id=?",
            [key],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    Attempt {
                        attempt_id: key.to_owned(),
                        session: r.get(1)?,
                        epoch: r.get(2)?,
                        number: r.get(3)?,
                    },
                    r.get::<_, Option<Vec<u8>>>(4)?,
                ))
            },
        )
        .optional()?;
    row.map(|(scope, a, bytes)| {
        id(&scope)?;
        encode(&a)?;
        Ok((scope, a, bytes.as_deref().map(decode).transpose()?))
    })
    .transpose()
}

impl Journal {
    /// An accepted item's text and one native disposition, independent of state.
    #[track_caller]
    pub fn item(&self, actor: &str, input_id: &str) -> Result<Option<Item>> {
        self.look(Location::caller(), |db, _| {
            item(db, self.needs_review(), actor, input_id)
        })
    }

    /// The lookup path never grants another write.
    #[track_caller]
    pub fn attempt(&self, key: &str) -> Result<Option<(String, Attempt, Option<Outcome>)>> {
        self.look(Location::caller(), |db, _| lookup(db, key))
    }

    /// Called by the native dispatcher, with the authenticated scope and
    /// destination. The originating item can have been accepted in an earlier turn.
    /// Only the first successful caller receives the bytes and a new number.
    #[track_caller]
    pub fn claim(
        &self,
        scope: &str,
        actor: &str,
        item: Option<&str>,
        reference: &AttemptRef,
    ) -> Result<(Attempt, Effect)> {
        self.claim_with(scope, actor, item, reference, |_, _| Ok(()))
    }

    /// SQL only. Never call an authority or re-enter the journal.
    /// Attach native target metadata to a fresh claim. Any error rolls back both.
    #[track_caller]
    pub fn claim_with(
        &self,
        scope: &str,
        actor: &str,
        item: Option<&str>,
        reference: &AttemptRef,
        apply: impl FnOnce(&rusqlite::Transaction, &Attempt) -> Result<()>,
    ) -> Result<(Attempt, Effect)> {
        id(scope)?;
        encode(reference)?;
        self.turn(Location::caller(), |db| {
            let access = db.access.clone();
            db.write(|tx| {
                let number = self.next_number(tx, scope)?;
                let (attempt, effect) = reserve(tx, scope, actor, item, reference, number)?;
                access.extension(|| apply(tx, &attempt))?;
                Ok((attempt, effect))
            })
        })
    }

    /// Only matching evidence can turn an unknown result into a final result.
    #[track_caller]
    pub fn settle(&self, scope: &str, attempt: &Attempt, outcome: &Outcome) -> Result<()> {
        self.settle_with(scope, attempt, outcome, |_, _| Ok(()))
    }

    /// SQL only. Queue reports here and apply them outside the transaction.
    /// Attach matching evidence in the same transaction as the inbox result.
    /// The callback also runs for an identical outcome and must be repeatable.
    #[track_caller]
    pub fn settle_with(
        &self,
        scope: &str,
        attempt: &Attempt,
        outcome: &Outcome,
        apply: impl FnOnce(&rusqlite::Transaction, &Attempt) -> Result<()>,
    ) -> Result<()> {
        let bytes = encode(outcome)?;
        self.turn(Location::caller(), |db| {
            let access = db.access.clone();
            db.write(|tx| {
                let (owner, stored, prior) = lookup(tx, &attempt.attempt_id)?
                    .ok_or_else(|| anyhow::anyhow!("unknown attempt"))?;
                ensure!(owner == scope && stored == *attempt, "attempt mismatch");
                if prior.as_ref() == Some(outcome) {
                    return access.extension(|| apply(tx, attempt));
                }
                ensure!(
                    matches!(prior, None | Some(Outcome::Unknown(_))),
                    "already settled"
                );
                report(tx, &attempt.attempt_id, outcome, &bytes)?;
                access.extension(|| apply(tx, attempt))
            })
        })
    }
}

fn reserve(
    tx: &rusqlite::Transaction<'_>,
    scope: &str,
    actor: &str,
    item: Option<&str>,
    reference: &AttemptRef,
    number: u64,
) -> Result<(Attempt, Effect)> {
    let key = &reference.attempt_id;
    // Before the effect: one that is claimed and finished is no longer there.
    ensure!(
        !tx.prepare_cached("SELECT 1 FROM attempts WHERE attempt_id=?")?
            .exists([key])?,
        Claimed {}
    );
    let (payload, bound, item_id): (Vec<u8>, i64, String) = tx.query_row(
        "SELECT e.payload,e.item,d.input_id FROM dispatchable e JOIN log l USING(receipt)
         JOIN deliveries d ON d.id=e.item WHERE e.effect_id=?1 AND l.actor=?2",
        [key.as_str(), actor],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    ensure!(item.is_none_or(|s| s == item_id), "wrong item");
    let effect: Effect = decode(&payload)?;
    ensure!(effect.effect_id == *key, "invalid effect");
    let item = bound;
    ensure!(
        !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM attempts WHERE destination=?1 AND scope<?2)
             OR EXISTS(SELECT 1 FROM attempts WHERE destination=?1 AND scope>?2)",
            params![reference.session, scope],
            |r| r.get::<_, bool>(0)
        )?,
        "scope changed"
    );
    let attempt = Attempt {
        attempt_id: key.clone(),
        session: reference.session.clone(),
        epoch: reference.epoch,
        number,
    };
    tx.execute(
        "INSERT INTO attempts(attempt_id,scope,number,destination,epoch,item) VALUES(?,?,?,?,?,?)",
        params![
            key,
            scope,
            attempt.number,
            attempt.session,
            attempt.epoch,
            item
        ],
    )?;
    Ok((attempt, effect))
}

fn report(
    tx: &rusqlite::Transaction<'_>,
    key: &str,
    outcome: &Outcome,
    bytes: &[u8],
) -> Result<()> {
    let tag = match outcome {
        Outcome::Unknown(_) => "unknown",
        Outcome::Written(_) => "written",
        Outcome::NotWritten(_) => "refused",
    };
    let (actor, row): (String, i64) = tx.query_row(
        "SELECT actor,e.rowid FROM effects e JOIN log USING(receipt) WHERE effect_id=?",
        [key],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let mut input_id = format!("result:{tag}:{key}");
    if input_id.len() > 256 {
        input_id = format!("outcome:{tag}:{row}");
    }
    let input = Input::EffectResult(EffectResult {
        tag: EffectResultTag::EffectResult,
        attempt_id: key.into(),
        outcome: outcome.clone(),
    });
    tx.execute(
        "UPDATE attempts SET outcome=? WHERE attempt_id=?",
        params![bytes, key],
    )?;
    #[cfg(test)]
    crate::tests::cut("result");
    // A result already has reserved work. Never discard it on inbox saturation.
    tx.execute(
        "INSERT INTO deliveries(recipient,input_id,payload,due_at_ms) VALUES(?,?,?,0)",
        params![actor, input_id, encode(&input)?],
    )?;
    Ok(())
}

pub(crate) fn recover(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    let outcome = Outcome::Unknown(Unknown {
        tag: UnknownTag::Unknown,
    });
    let bytes = encode(&outcome)?;
    while let Some(key) = tx
        .query_row(
            "SELECT attempt_id FROM attempts WHERE outcome IS NULL LIMIT 1",
            [],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    {
        report(tx, &key, &outcome, &bytes)?;
    }
    Ok(())
}

pub(crate) fn item(
    db: &Connection,
    blocked: bool,
    actor: &str,
    input_id: &str,
) -> Result<Option<Item>> {
    let row = db
        .query_row(
            "SELECT d.payload,attempt_id,consumed,answer,parked,
             EXISTS(SELECT 1 FROM effects WHERE item=d.id AND held=1),d.reason
             FROM deliveries d LEFT JOIN attempts a ON a.item=d.id
            WHERE recipient=? AND input_id=?",
            [actor, input_id],
            |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                    r.get::<_, Option<Vec<u8>>>(3)?,
                    r.get::<_, bool>(4)? || r.get::<_, bool>(5)?,
                    r.get::<_, Option<String>>(6)?,
                ))
            },
        )
        .optional()?;
    row.map(|(bytes, key, consumed, answer, held, reason)| {
        let status = match key {
            Some(key) => {
                let (_, a, outcome) =
                    lookup(db, &key)?.ok_or_else(|| anyhow::anyhow!("missing reservation"))?;
                match outcome {
                    None => Status::Possible(a),
                    Some(result) => Status::Recorded(a, result),
                }
            }
            None if blocked || held => Status::Held(
                reason
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or_else(|| "review required".into()),
            ),
            None if consumed.is_some() => {
                Status::Evaluated(answer.as_deref().map(decode).transpose()?)
            }
            None => Status::Waiting,
        };
        Ok(Item {
            input: decode(&bytes)?,
            status,
        })
    })
    .transpose()
}

pub(crate) fn unknown() -> Result<Vec<u8>> {
    encode(&Outcome::Unknown(Unknown {
        tag: UnknownTag::Unknown,
    }))
}
