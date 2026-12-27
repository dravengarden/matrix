//! Adapted from actor_ledger/effects.rs at 68e580ad7ad79c634f211474a3e522253b27a265.
//! All classes use one reservation. Only native reconciliation can resolve it.
use crate::{Journal, MAX, decode, encode, id};
use actor_contract::{Attempt, AttemptRef, Effect, Input, Outcome};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Waiting,
    Held,
    Possible(Attempt),
    Recorded(Attempt, Outcome),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub input: Input,
    pub status: Status,
}

fn lookup(db: &Connection, key: &str) -> Result<Option<(String, Attempt, Option<Outcome>)>> {
    let row = db
        .query_row(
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
    pub fn item(&self, actor: &str, input_id: &str) -> Result<Option<Item>> {
        let db = self.lock()?;
        let row = db
            .db
            .query_row(
                "SELECT payload,attempt_id FROM deliveries d LEFT JOIN attempts a ON a.item=d.id
            WHERE recipient=? AND input_id=?",
                [actor, input_id],
                |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .optional()?;
        row.map(|(bytes, key)| {
            let status = match key {
                Some(key) => {
                    let (_, a, outcome) = lookup(&db.db, &key)?
                        .ok_or_else(|| anyhow::anyhow!("missing reservation"))?;
                    match outcome {
                        None => Status::Possible(a),
                        Some(result) => Status::Recorded(a, result),
                    }
                }
                None if db.blocked => Status::Held,
                None => Status::Waiting,
            };
            Ok(Item {
                input: decode(&bytes)?,
                status,
            })
        })
        .transpose()
    }

    /// The lookup path never grants another write.
    pub fn attempt(&self, key: &str) -> Result<Option<(String, Attempt, Option<Outcome>)>> {
        lookup(&self.lock()?.db, key)
    }

    /// Called by the native dispatcher, with the authenticated scope and
    /// destination. The originating item can have been accepted in an earlier turn.
    /// Only the first successful caller receives the bytes and a new number.
    pub fn claim(
        &self,
        scope: &str,
        actor: &str,
        item: Option<&str>,
        reference: &AttemptRef,
    ) -> Result<(Attempt, Effect)> {
        id(scope)?;
        encode(reference)?;
        self.lock()?
            .write(|tx| reserve(tx, scope, actor, item, reference))
    }

    /// Only matching evidence can turn an unknown result into a final result.
    pub fn settle(&self, scope: &str, attempt: &Attempt, outcome: &Outcome) -> Result<()> {
        let bytes = encode(outcome)?;
        self.lock()?.write(|tx| {
            let (owner, stored, prior) = lookup(tx, &attempt.attempt_id)?
                .ok_or_else(|| anyhow::anyhow!("unknown attempt"))?;
            ensure!(owner == scope && stored == *attempt, "attempt mismatch");
            if prior.as_ref() == Some(outcome) {
                return Ok(());
            }
            ensure!(
                matches!(prior, None | Some(Outcome::Unknown(_))),
                "already settled"
            );
            tx.execute(
                "UPDATE attempts SET outcome=? WHERE attempt_id=?",
                params![bytes, attempt.attempt_id],
            )?;
            Ok(())
        })
    }
}

fn reserve(
    tx: &rusqlite::Transaction<'_>,
    scope: &str,
    actor: &str,
    item: Option<&str>,
    reference: &AttemptRef,
) -> Result<(Attempt, Effect)> {
    let key = &reference.attempt_id;
    let payload: Vec<u8> = tx.query_row(
        "SELECT payload FROM effects JOIN log USING(receipt)
                WHERE effect_id=? AND actor=?",
        [key.as_str(), actor],
        |r| r.get(0),
    )?;
    let effect: Effect = decode(&payload)?;
    ensure!(effect.effect_id == *key, "invalid effect");
    let item = item
        .map(|input| {
            tx.query_row(
                "SELECT id FROM deliveries
                WHERE recipient=? AND input_id=? AND consumed IS NOT NULL",
                [actor, input],
                |r| r.get::<_, i64>(0),
            )
        })
        .transpose()?;
    ensure!(
        !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM attempts WHERE destination=? AND scope<>?)",
            params![reference.session, scope],
            |r| r.get::<_, bool>(0)
        )?,
        "scope changed"
    );
    let last: u64 = tx.query_row(
        "SELECT coalesce(max(number),0) FROM attempts WHERE scope=?",
        [scope],
        |r| r.get(0),
    )?;
    ensure!(last < MAX, "sequence exhausted");
    let attempt = Attempt {
        attempt_id: key.clone(),
        session: reference.session.clone(),
        epoch: reference.epoch,
        number: last + 1,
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
