//! Adapted from actor_ledger/ledger.rs and delivery.rs at 68e580ad7ad79c634f211474a3e522253b27a265.
use crate::{Journal, MAX, decode, encode, id};
use actor_contract::{Commit, Input, Ledger, Turn};
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension, params};

const PENDING: i64 = 1024;

impl Journal {
    /// Retain the input before evaluating it. An exact duplicate returns false.
    pub fn accept(&self, actor: &str, input_id: &str, input: &Input) -> Result<bool> {
        id(actor)?;
        id(input_id)?;
        let bytes = encode(input)?;
        self.lock()?.write(|tx| {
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
            enqueue(tx, actor, input_id, &bytes, 0, None)?;
            Ok(true)
        })
    }

    /// Next due input for this recipient. Only commit consumes it.
    pub fn next(&self, actor: &str, now_ms: u64) -> Result<Option<(String, Input)>> {
        let db = self.lock()?;
        let row = db
            .db
            .query_row(
                "SELECT input_id,payload FROM deliveries
             WHERE recipient=? AND consumed IS NULL AND due_at_ms<=?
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
    }

    /// The latest revision and turn, or a particular revision for replay.
    pub fn read(&self, actor: &str, revision: Option<u64>) -> Result<Option<Turn>> {
        let row = self
            .lock()?
            .db
            .query_row(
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
) -> Result<()> {
    let count: i64 = tx.query_row(
        "SELECT count(*) FROM deliveries WHERE recipient=? AND consumed IS NULL",
        [actor],
        |r| r.get(0),
    )?;
    ensure!(count < PENDING, "inbox full");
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
) -> Result<Commit> {
    let actor = &turn.actor;
    let key = &turn.input_id;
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
    if let Some(input) = input {
        enqueue(tx, actor, key, input, 0, None)?;
    }
    let receipt: i64 = tx.query_row(
        "INSERT INTO log(actor,revision,input_id,source_pos,body)
         VALUES(?,?,?,?,?) RETURNING receipt",
        params![actor, current + 1, key, turn.source_pos, bytes],
        |r| r.get(0),
    )?;
    tx.execute(
        "UPDATE deliveries SET consumed=? WHERE recipient=? AND input_id=? AND consumed IS NULL",
        params![receipt, actor, key],
    )?;
    for m in &turn.proposal.messages {
        enqueue(
            tx,
            &m.actor,
            &m.input_id,
            &encode(&Input::Message(m.input.clone()))?,
            0,
            Some(receipt),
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
        )?;
    }
    for effect in &turn.proposal.effects {
        tx.execute(
            "INSERT INTO effects VALUES(?,?,?)",
            params![effect.effect_id, receipt, encode(effect)?],
        )?;
    }
    Ok(Commit::Committed)
}
