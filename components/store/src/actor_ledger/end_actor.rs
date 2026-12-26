//! The end of one actor, in the commit that removes what it was for.
use anyhow::{Result, bail, ensure};
use rusqlite::params;

use super::{CoreTables, CoreTx, ledger::now_ms};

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

impl<D: CoreTables> CoreTx<'_, D> {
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
