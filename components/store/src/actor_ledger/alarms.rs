//! What the owner is still to be told about work that was stopped
//! (`chg-tfmpjh-actor-storm-guard`). The guard writes an alarm with the hold itself;
//! only the task that hands alarms over reads and ends one.
use anyhow::Result;
use rusqlite::Connection;

use super::HomeWriter;

/// Rows that one commit removes.
const PRUNED: i64 = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwedAlarm {
    /// Never issued again, so a late mark cannot end a later alarm.
    pub id: i64,
    pub reason: String,
    /// The kinds of both sides, such as `notices>session`. No names.
    pub operation: String,
    pub session_id: Option<String>,
    pub count: i64,
    pub pending: i64,
    pub held_at_ms: i64,
    /// False: it went on, and would have been stopped.
    pub enforced: bool,
    /// Only the owner lets it go on. Otherwise it does so by itself, slowly.
    pub waits: bool,
    /// Its hold is gone. The beginning was told, and this is still to be told.
    pub ended_at_ms: Option<i64>,
}

/// What somebody has accepted: the ID of an alarm, and whether it was its end.
pub type ToldAlarm = (i64, bool);

impl OwedAlarm {
    #[must_use]
    pub const fn told(&self) -> ToldAlarm {
        (self.id, self.ended_at_ms.is_some())
    }
}

/// The alarms that nobody has accepted, first those about the whole Home, then what
/// was really stopped, the oldest first. Ends come last, and only after somebody has
/// accepted the beginning.
///
/// # Errors
/// When the ledger cannot be read.
pub fn owed_alarms(db: &Connection, limit: usize) -> Result<Vec<OwedAlarm>> {
    let rows = db
        .prepare_cached(
            "SELECT id,reason,operation,session_id,count,pending,held_at_ms,enforced,
                waits,CASE WHEN told_at_ms IS NOT NULL THEN ended_at_ms END AS ended
             FROM guard_alarms
             WHERE told_at_ms IS NULL OR (ended_at_ms IS NOT NULL AND end_told_at_ms IS NULL)
             ORDER BY ended IS NOT NULL,enforced AND reason='home' DESC,enforced DESC,id
             LIMIT ?",
        )?
        .query_map([i64::try_from(limit)?], |row| {
            Ok(OwedAlarm {
                id: row.get(0)?,
                reason: row.get(1)?,
                operation: row.get(2)?,
                session_id: row.get(3)?,
                count: row.get(4)?,
                pending: row.get(5)?,
                held_at_ms: row.get(6)?,
                enforced: row.get(7)?,
                waits: row.get(8)?,
                ended_at_ms: row.get(9)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

impl HomeWriter {
    /// Somebody outside has accepted each of `told`. It ends no hold.
    ///
    /// # Errors
    /// When the ledger cannot be written.
    pub fn alarms_told(&mut self, told: &[ToldAlarm], now_ms: i64) -> Result<()> {
        let tx = self.immediate()?;
        for (id, ended) in told {
            let update = if *ended {
                "UPDATE guard_alarms SET end_told_at_ms=?
                 WHERE id=? AND ended_at_ms IS NOT NULL AND end_told_at_ms IS NULL"
            } else {
                "UPDATE guard_alarms SET told_at_ms=? WHERE id=? AND told_at_ms IS NULL"
            };
            tx.prepare_cached(update)?.execute([now_ms, *id])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Remove alarms that were told before `before_ms`, and say how many. One that
    /// nobody has accepted stays, however old it is, and so does one whose end is still
    /// to come.
    ///
    /// # Errors
    /// When the ledger cannot be written.
    pub fn prune_alarms(&mut self, before_ms: i64) -> Result<usize> {
        let tx = self.immediate()?;
        let gone = tx.execute(
            "DELETE FROM guard_alarms WHERE id IN
                (SELECT id FROM guard_alarms a
                 WHERE CASE WHEN ended_at_ms IS NOT NULL THEN end_told_at_ms<?1
                    ELSE told_at_ms<?1 AND NOT EXISTS
                        (SELECT 1 FROM guard_holds WHERE id=a.hold) END
                 ORDER BY id LIMIT ?2)",
            [before_ms, PRUNED],
        )?;
        tx.commit()?;
        Ok(gone)
    }

    /// As if a crash had come before any mark.
    ///
    /// # Errors
    /// When the ledger cannot be written.
    #[cfg(any(test, feature = "test-support"))]
    pub fn forget_alarms_told(&mut self) -> Result<()> {
        let tx = self.immediate()?;
        tx.execute(
            "UPDATE guard_alarms SET told_at_ms=NULL,end_told_at_ms=NULL",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// An alarm as the guard writes it, for the tests of whoever hands it over.
    ///
    /// # Errors
    /// When the ledger cannot be written.
    #[cfg(any(test, feature = "test-support"))]
    pub fn raise_alarm(&mut self, alarm: &OwedAlarm) -> Result<i64> {
        let tx = self.immediate()?;
        tx.execute(
            "INSERT INTO guard_alarms(lane,reason,operation,session_id,count,pending,held_at_ms,
                enforced,waits,ended_at_ms) VALUES('',?,?,?,?,?,?,?,?,?)",
            rusqlite::params![
                alarm.reason,
                alarm.operation,
                alarm.session_id,
                alarm.count,
                alarm.pending,
                alarm.held_at_ms,
                alarm.enforced,
                alarm.waits,
                alarm.ended_at_ms
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(id)
    }
}
