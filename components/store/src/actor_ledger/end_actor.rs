//! The end of one actor, in the commit that removes what it was for.
use anyhow::{Result, bail, ensure};
use rusqlite::params;

use serde::Serialize;
use serde_json::Value;

use super::{Connection, CoreTables, CoreTx, effects, ledger::now_ms};

/// What an actor may not leave behind, and how it is called.
const OPEN: [(&str, &str); 3] = [
    // One that is set aside is still something that nobody has decided.
    (
        "a delivery to it",
        "SELECT EXISTS(SELECT 1 FROM deliveries WHERE recipient=? AND kind<>'wake')",
    ),
    // The clean-up would drop it, and nobody would hear of it.
    (
        "a message from it that nobody has taken",
        "SELECT EXISTS(SELECT 1 FROM deliveries JOIN log USING(receipt)
         WHERE actor=? AND kind='message')",
    ),
    // One that was given up and reported never gets a result.
    (
        "an effect without a result",
        "SELECT EXISTS(SELECT 1 FROM effects JOIN log USING(receipt)
         LEFT JOIN effect_schedule USING(effect_id)
         WHERE actor=? AND charged IS NULL
            AND NOT (execution='Abandoned' AND coalesce(reported,0)=1))",
    ),
];

/// A message that nobody has taken.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Waiting {
    from: String,
    to: String,
    payload: Value,
}

/// An effect without a result.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Unsettled {
    id: String,
    payload: Value,
}

/// What an actor of an older ledger had not done.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Unfinished {
    /// To it and from it.
    pub messages: Vec<Waiting>,
    /// Each may have been sent since, and nobody will know.
    pub effects: Vec<Unsettled>,
}

fn readable(payload: &[u8]) -> Value {
    serde_json::from_slice(payload).unwrap_or_else(|_| String::from_utf8_lossy(payload).into())
}

/// Everything of `actor` that [`CoreTx::end_stale_actor`] would end.
///
/// # Errors
/// When the ledger cannot be read.
pub(crate) fn unfinished(db: &Connection, actor: &str) -> Result<Unfinished> {
    // What came back to it are its own words.
    let mut messages = db.prepare(
        "SELECT l.actor, d.recipient, d.payload FROM deliveries d JOIN log l USING(receipt)
         WHERE d.kind='message' AND ((d.recipient=?1 AND l.actor<>?1 AND d.undelivered=0)
            OR (l.actor=?1 AND d.recipient<>?1)) ORDER BY d.id",
    )?;
    let messages = messages.query_map([actor], |row| {
        Ok(Waiting {
            from: row.get(0)?,
            to: row.get(1)?,
            payload: readable(&row.get::<_, Vec<u8>>(2)?),
        })
    })?;
    let mut effects = db.prepare(
        "SELECT effect_id, payload FROM effects JOIN log USING(receipt)
         WHERE actor=? AND charged IS NULL ORDER BY receipt, effect_id",
    )?;
    let effects = effects.query_map([actor], |row| {
        Ok(Unsettled {
            id: row.get(0)?,
            payload: readable(&row.get::<_, Vec<u8>>(1)?),
        })
    })?;
    Ok(Unfinished {
        messages: messages.collect::<rusqlite::Result<_>>()?,
        effects: effects.collect::<rusqlite::Result<_>>()?,
    })
}

impl<D: CoreTables> CoreTx<'_, D> {
    /// End `actor` in a ledger that is older than its end. What is open here says nothing
    /// of what became of it, so none of it is sent, and every effect closes as unknown.
    /// The caller has kept what is [`unfinished`] for a person. An actor that has sent a message
    /// hears that nobody took it, as from every deleted actor.
    ///
    /// # Errors
    /// When there is no such actor, or it has ended.
    pub(crate) fn end_stale_actor(&self, actor: &str) -> Result<()> {
        effects::give_up(self, actor)?;
        let query = "SELECT revision FROM actors WHERE actor=?";
        let revision = self.query_row(query, [actor], |row| row.get(0))?;
        self.close_actor(actor, revision)?;
        Ok(())
    }

    /// End `actor` for good, without a last turn. The caller has read its state at
    /// `revision` and found nothing in it that must still happen. Its wakes, its history
    /// and its settled effects may go; anything else that is open refuses.
    ///
    /// The row of the actor stays, without a state, and nobody can create it again. The
    /// rest is cleared with that of other deleted actors.
    ///
    /// # Errors
    /// When the actor has done something since, or something of it is open.
    pub(crate) fn end_actor(&self, actor: &str, revision: i64) -> Result<()> {
        for (name, query) in OPEN {
            let open: bool = self.query_row(query, [actor], |row| row.get(0))?;
            ensure!(!open, "the actor cannot end: there is {name}");
        }
        self.close_actor(actor, revision)
    }

    fn close_actor(&self, actor: &str, revision: i64) -> Result<()> {
        let ended = self.execute(
            "UPDATE actors SET state=CAST('{\"state\":null}' AS BLOB) WHERE actor=? AND revision=?
             AND actor NOT IN (SELECT actor FROM deleted)",
            params![actor, revision],
        )?;
        if ended != 1 {
            bail!("the actor cannot end: it is not the one that was looked at");
        }
        self.execute("INSERT INTO deleted VALUES(?)", [actor])?;
        self.execute(
            "UPDATE bindings SET expires_at_ms=min(expires_at_ms,?) WHERE owner_actor=?",
            params![now_ms(), actor],
        )?;
        // The clean-up never takes the row of one that was given up.
        self.execute(
            "UPDATE effects SET payload=x'' WHERE receipt IN
             (SELECT receipt FROM log WHERE actor=?)",
            [actor],
        )?;
        Ok(())
    }
}
