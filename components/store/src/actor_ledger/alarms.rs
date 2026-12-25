//! What the owner is still to be told about work that was stopped
//! (`chg-tfmpjh-actor-storm-guard`). The guard writes an alarm with the hold itself;
//! only the task that hands alarms over reads and ends one.
use anyhow::Result;
use rusqlite::{Connection, params};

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
    /// The messages of another actor. Only they wait for the owner at the limit of a
    /// lane; everything else goes on slowly.
    pub from_actor: bool,
}

/// The alarms that nobody has accepted, first those about the whole Home, then what
/// was really stopped, the oldest first.
///
/// # Errors
/// When the ledger cannot be read.
pub fn owed_alarms(db: &Connection, limit: usize) -> Result<Vec<OwedAlarm>> {
    let rows = db
        .prepare_cached(
            "SELECT id,reason,operation,session_id,count,pending,held_at_ms,enforced,
                substr(lane,1,6)='actor:'
             FROM guard_alarms WHERE told_at_ms IS NULL
             ORDER BY enforced AND reason='home' DESC,enforced DESC,id LIMIT ?",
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
                from_actor: row.get(8)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

impl HomeWriter {
    /// Somebody outside has accepted each of `ids`.
    ///
    /// # Errors
    /// When the ledger cannot be written.
    pub fn alarms_told(&mut self, ids: &[i64], now_ms: i64) -> Result<()> {
        let tx = self.immediate()?;
        for id in ids {
            tx.prepare_cached(
                "UPDATE guard_alarms SET told_at_ms=? WHERE id=? AND told_at_ms IS NULL",
            )?
            .execute(params![now_ms, id])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Remove alarms that were told before `before_ms`, and say how many. One that
    /// nobody has accepted stays, however old it is.
    ///
    /// # Errors
    /// When the ledger cannot be written.
    pub fn prune_alarms(&mut self, before_ms: i64) -> Result<usize> {
        let tx = self.immediate()?;
        let gone = tx.execute(
            "DELETE FROM guard_alarms WHERE id IN
                (SELECT id FROM guard_alarms WHERE told_at_ms<? ORDER BY id LIMIT ?)",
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
        tx.execute("UPDATE guard_alarms SET told_at_ms=NULL", [])?;
        tx.commit()?;
        Ok(())
    }

    /// An alarm as the guard writes it, for the tests of whoever hands it over.
    ///
    /// # Errors
    /// When the ledger cannot be written.
    #[cfg(any(test, feature = "test-support"))]
    pub fn raise_alarm(&mut self, alarm: &OwedAlarm) -> Result<i64> {
        let session = alarm.session_id.as_deref().unwrap_or_default();
        let from = if alarm.from_actor {
            format!("actor:notices:{session}")
        } else {
            "wakes".into()
        };
        let tx = self.immediate()?;
        tx.execute(
            "INSERT INTO guard_alarms(lane,reason,operation,session_id,count,pending,held_at_ms,
                enforced) VALUES(?,?,?,?,?,?,?,?)",
            params![
                format!("{from}>session:{session}"),
                alarm.reason,
                alarm.operation,
                alarm.session_id,
                alarm.count,
                alarm.pending,
                alarm.held_at_ms,
                alarm.enforced
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(id)
    }
}
