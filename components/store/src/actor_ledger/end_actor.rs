//! The end of one actor, in the commit that removes what it was for.
use anyhow::{Result, bail, ensure};
use rusqlite::params;

use serde::Serialize;
use serde_json::Value;

use super::{CoreTables, CoreTx, effects, ledger::now_ms};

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

/// Something that waited for an actor when it ended.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Waited {
    /// The other actor of a message, or the ID of the effect.
    of: String,
    payload: Value,
}

fn waited(row: &rusqlite::Row<'_>) -> rusqlite::Result<Waited> {
    let payload: Vec<u8> = row.get(1)?;
    let payload = serde_json::from_slice(&payload)
        .unwrap_or_else(|_| String::from_utf8_lossy(&payload).into());
    let of = row.get(0)?;
    Ok(Waited { of, payload })
}

/// What an actor of an older ledger had not done.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Unfinished {
    pub messages: Vec<Waited>,
    /// Its own messages that nobody has taken. The clean-up drops them.
    pub sent: Vec<Waited>,
    /// Each may have been sent since, and nobody will know.
    pub effects: Vec<Waited>,
}

impl<D: CoreTables> CoreTx<'_, D> {
    /// End `actor` in a ledger that is older than its end. What is open here says nothing
    /// of what became of it, so none of it is sent, and every effect closes as unknown.
    /// The caller keeps what is returned for a person. An actor that has sent a message
    /// hears that nobody took it, as from every deleted actor.
    ///
    /// # Errors
    /// When there is no such actor, or it has ended.
    pub(crate) fn end_stale_actor(&self, actor: &str) -> Result<Unfinished> {
        let list = |query: &str| -> Result<Vec<Waited>> {
            let mut query = self.prepare(query)?;
            let rows = query.query_map([actor], waited)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        };
        // What came back to it are its own words.
        let messages = list(
            "SELECT l.actor, d.payload FROM deliveries d JOIN log l USING(receipt)
             WHERE d.recipient=?1 AND l.actor<>?1 AND d.kind='message' AND d.undelivered=0
             ORDER BY d.id",
        )?;
        let sent = list(
            "SELECT d.recipient, d.payload FROM deliveries d JOIN log l USING(receipt)
             WHERE l.actor=?1 AND d.recipient<>?1 AND d.kind='message' ORDER BY d.id",
        )?;
        let effects = list(
            "SELECT effect_id, payload FROM effects JOIN log USING(receipt)
             WHERE actor=? AND charged IS NULL ORDER BY receipt, effect_id",
        )?;
        effects::give_up(self, actor)?;
        let query = "SELECT revision FROM actors WHERE actor=?";
        let revision = self.query_row(query, [actor], |row| row.get(0))?;
        self.close_actor(actor, revision)?;
        Ok(Unfinished {
            messages,
            sent,
            effects,
        })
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
