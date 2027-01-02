//! Adapted from actor_ledger/ledger.rs and delivery.rs at 68e580ad7ad79c634f211474a3e522253b27a265.
use crate::Kept;
use crate::{Journal, MAX, decode, encode, id};
use actor_contract::{Commit, Input, Ledger, Turn};
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension, params};
use std::panic::Location;

const PENDING: i64 = 1024;

impl Journal {
    /// Retain the input before evaluating it. An exact duplicate returns false.
    #[track_caller]
    pub fn accept(&self, actor: &str, input_id: &str, input: &Input) -> Result<bool> {
        id(actor)?;
        id(input_id)?;
        let bytes = encode(input)?;
        self.turn(Location::caller(), |db| {
            db.write(|tx| {
                let prior = tx
                    .query_row(
                        "SELECT payload FROM deliveries WHERE recipient=? AND input_id=?",
                        [actor, input_id],
                        |r| r.get::<_, Vec<u8>>(0),
                    )
                    .optional()?;
                if let Some(prior) = prior {
                    ensure!(prior == bytes, "input conflict");
                    return Ok(false);
                }
                ensure!(
                    !matches!(input, Input::EffectResult(_)),
                    "outcomes require settlement"
                );
                enqueue(tx, actor, input_id, &bytes, 0, None, false)?;
                Ok(true)
            })
        })
    }

    /// Next due input for this recipient. Only commit consumes it.
    #[track_caller]
    pub fn next(&self, actor: &str, now_ms: u64) -> Result<Option<(String, Input)>> {
        self.look(Location::caller(), |db, _| {
            let row = db
                .kept_row(
                    "SELECT input_id,payload FROM deliveries
             WHERE recipient=?1 AND consumed IS NULL AND parked=0 AND due_at_ms<=?2
             AND NOT EXISTS(SELECT 1 FROM deliveries WHERE recipient=?1 AND parked=1 AND critical=1)
             ORDER BY due_at_ms,id LIMIT 1",
                    params![actor, now_ms],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)),
                )
                .optional()?;
            row.map(|(key, bytes)| {
                id(&key)?;
                Ok((key, decode(&bytes)?))
            })
            .transpose()
        })
    }

    /// The latest revision and turn, or a particular revision for replay.
    #[track_caller]
    pub fn read(&self, actor: &str, revision: Option<u64>) -> Result<Option<Turn>> {
        self.look(Location::caller(), |db, _| {
            Self::read_in(db, actor, revision)
        })
    }

    /// Read the same validated receipt inside a larger atomic change.
    pub fn read_in(
        db: &rusqlite::Connection,
        actor: &str,
        revision: Option<u64>,
    ) -> Result<Option<Turn>> {
        let row = db
            .kept_row(
                "SELECT body,revision,input_id,source_pos FROM log WHERE actor=?1
             AND (?2 IS NULL OR revision=?2) ORDER BY revision DESC LIMIT 1",
                params![actor, revision],
                |r| {
                    Ok((
                        r.get::<_, Vec<u8>>(0)?,
                        r.get::<_, u64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, u64>(3)?,
                    ))
                },
            )
            .optional()?;
        row.map(|(bytes, rev, key, pos)| {
            let t: Turn = decode(&bytes)?;
            ensure!(
                t.actor == actor
                    && t.expected_rev + 1 == rev
                    && t.input_id == key
                    && t.source_pos == pos,
                "invalid receipt"
            );
            Ok(t)
        })
        .transpose()
    }
}

fn enqueue(
    tx: &rusqlite::Transaction<'_>,
    actor: &str,
    key: &str,
    payload: &[u8],
    due: u64,
    origin: Option<i64>,
    interrupt: bool,
) -> Result<()> {
    ensure!(
        !key.starts_with("result:") && !key.starts_with("outcome:"),
        "reserved key"
    );
    let count: i64 = tx.query_row(
        "SELECT count(*) FROM deliveries WHERE recipient=? AND consumed IS NULL",
        [actor],
        |r| r.get(0),
    )?;
    // One interruption and its matching timer have reserved capacity.
    ensure!(interrupt || count < PENDING, "inbox full");
    ensure!(
        !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM log WHERE actor=? AND input_id=?)",
            [actor, key],
            |r| r.get::<_, bool>(0)
        )?,
        "input already consumed"
    );
    tx.execute(
        "INSERT INTO deliveries(recipient,input_id,payload,due_at_ms,origin) VALUES(?,?,?,?,?)",
        params![actor, key, payload, due, origin],
    )?;
    Ok(())
}

impl Ledger for Journal {
    type Error = anyhow::Error;

    fn commit(&mut self, turn: Turn) -> Result<Commit> {
        self.commit_with(turn, |_| Ok(()))
    }
}

pub(crate) fn record(
    tx: &rusqlite::Transaction<'_>,
    turn: &Turn,
    bytes: &[u8],
    input: Option<&[u8]>,
    bindings: &[(&str, &str)],
) -> Result<Commit> {
    let actor = &turn.actor;
    let key = &turn.input_id;
    let mut bound = std::collections::BTreeMap::new();
    for &(effect, item) in bindings {
        ensure!(
            turn.proposal.effects.iter().any(|e| e.effect_id == effect)
                && bound.insert(effect, item).is_none(),
            "invalid binding"
        );
    }
    let previous = tx
        .query_row(
            "SELECT body FROM log WHERE actor=? AND input_id=?",
            [actor, key],
            |r| r.get::<_, Vec<u8>>(0),
        )
        .optional()?;
    if let Some(previous) = previous {
        ensure!(previous == bytes, "input conflict");
        if let Some(input) = input {
            let same: bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM deliveries
                WHERE recipient=? AND input_id=? AND payload=? AND origin IS NULL AND consumed IS NOT NULL)",
                params![actor,key,input], |r|r.get(0))?;
            ensure!(same, "input conflict");
        }
        for e in &turn.proposal.effects {
            let item:String=tx.query_row("SELECT d.input_id FROM effects e JOIN deliveries d ON d.id=e.item WHERE e.effect_id=?",
                [&e.effect_id],|r|r.get(0))?;
            ensure!(
                item == bound.get(e.effect_id.as_str()).copied().unwrap_or(key),
                "binding conflict"
            );
        }
        return Ok(Commit::AlreadyApplied);
    }
    let (current, position) = tx
        .query_row(
            "SELECT revision,source_pos FROM log WHERE actor=? ORDER BY revision DESC LIMIT 1",
            [actor],
            |r| Ok((r.get::<_, u64>(0)?, r.get::<_, u64>(1)?)),
        )
        .optional()?
        .unwrap_or((0, 0));
    if current != turn.expected_rev || turn.source_pos != position + 1 {
        return Ok(Commit::Stale);
    }
    ensure!(current < MAX, "revision exhausted");
    let interrupt = crate::hold::check(tx, turn, input)?;
    if let Some(input) = input {
        enqueue(tx, actor, key, input, 0, None, interrupt)?;
    }
    let receipt = consume(tx, turn, bytes, false)?;
    for m in &turn.proposal.messages {
        enqueue(
            tx,
            &m.actor,
            &m.input_id,
            &encode(&Input::Message(m.input.clone()))?,
            0,
            Some(receipt),
            false,
        )?;
    }
    for wake in &turn.proposal.timers {
        enqueue(
            tx,
            actor,
            &wake.timer.timer_id,
            &encode(&Input::Timer(wake.timer.clone()))?,
            wake.due_ms,
            Some(receipt),
            interrupt,
        )?;
    }
    for effect in &turn.proposal.effects {
        let item = bound.get(effect.effect_id.as_str()).copied().unwrap_or(key);
        let prior: Option<Vec<u8>> = tx.query_row(
            "SELECT answer FROM deliveries WHERE recipient=? AND input_id=?",
            [actor.as_str(), item],
            |r| r.get(0),
        )?;
        if let Some(prior) = prior {
            ensure!(
                matches!(
                    decode::<actor_contract::CommandAnswer>(&prior)?,
                    actor_contract::CommandAnswer::Accepted(_)
                ),
                "refused item"
            );
        }
        let changed = tx.execute(
            "INSERT INTO effects(effect_id,receipt,payload,item) SELECT ?1,?2,?3,id FROM deliveries
             WHERE recipient=?4 AND input_id=?5 AND consumed IS NOT NULL AND parked=0",
            params![effect.effect_id, receipt, encode(effect)?, actor, item],
        )?;
        ensure!(changed == 1, "missing effect binding");
    }
    if interrupt {
        crate::hold::bind(tx, turn)?;
    }
    Ok(Commit::Committed)
}

pub(crate) fn consume(
    tx: &rusqlite::Transaction<'_>,
    turn: &Turn,
    bytes: &[u8],
    dismiss: bool,
) -> Result<i64> {
    let actor = &turn.actor;
    let key = &turn.input_id;
    let current = turn.expected_rev;
    let receipt: i64 = tx.query_row(
        "INSERT INTO log(actor,revision,input_id,source_pos,body)
         VALUES(?,?,?,?,?) RETURNING receipt",
        params![actor, current + 1, key, turn.source_pos, bytes],
        |r| r.get(0),
    )?;
    let answer = turn.proposal.answer.as_ref().map(encode).transpose()?;
    let consumed = tx.execute(
        "UPDATE deliveries SET consumed=?1,answer=?2,parked=0 WHERE recipient=?3 AND input_id=?4
          AND consumed IS NULL AND parked=?5",
        params![receipt, answer, actor, key, dismiss],
    )?;
    ensure!(consumed == 1, "missing or held input");
    Ok(receipt)
}
