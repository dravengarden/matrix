//! The stored wishes to start a session again. Only this file touches their
//! table. An accepted End or Stop drops the wish in its own commit, and the
//! start takes it in its own commit. So no start can follow a decision against
//! it, whichever of the two comes first.
use super::*;

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_again(session TEXT PRIMARY KEY,epoch INTEGER NOT NULL,operation TEXT NOT NULL,caller BLOB NOT NULL) STRICT;",
    )?;
    Ok(())
}

pub(in crate::join) fn store(
    tx: &Transaction<'_>,
    s: &str,
    epoch: u64,
    op: &str,
    caller: &[u8],
) -> Result<()> {
    tx.execute(
        "INSERT OR REPLACE INTO service_again VALUES(?,?,?,?)",
        (s, epoch, op, caller),
    )?;
    Ok(())
}

pub(in crate::join) fn stored(tx: &Transaction<'_>, s: &str) -> Result<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT operation FROM service_again WHERE session=?",
            [s],
            |r| r.get(0),
        )
        .optional()?)
}

/// Whatever was wished, a newer decision stands against it.
pub(in crate::join) fn drop(tx: &Transaction<'_>, s: &str) -> Result<()> {
    tx.execute("DELETE FROM service_again WHERE session=?", [s])?;
    Ok(())
}

/// This one is over. A newer one stays.
pub(super) fn finish(tx: &Transaction<'_>, s: &str, op: &str) -> Result<bool> {
    Ok(tx.execute(
        "DELETE FROM service_again WHERE session=? AND operation=?",
        (s, op),
    )? == 1)
}

pub(super) struct Wish {
    pub session: String,
    pub epoch: u64,
    pub operation: String,
    pub caller: Vec<u8>,
}

/// At most one short row for each session.
pub(super) fn all(tx: &Transaction<'_>) -> Result<Vec<Wish>> {
    let mut q = tx.prepare("SELECT session,epoch,operation,caller FROM service_again")?;
    Ok(q.query_map([], |r| {
        Ok(Wish {
            session: r.get(0)?,
            epoch: r.get(1)?,
            operation: r.get(2)?,
            caller: r.get(3)?,
        })
    })?
    .collect::<rusqlite::Result<_>>()?)
}

/// Why a worker is told to end.
pub(in crate::join) enum Ending<'a> {
    /// For itself. Nothing that was wished before may start the session then.
    Decided,
    /// To make room for the start of this wish.
    Wished(&'a str),
}

impl Ending<'_> {
    /// Of one commit with the End.
    pub(in crate::join) fn settle(&self, tx: &Transaction<'_>, s: &str) -> Result<()> {
        match self {
            Self::Decided => drop(tx, s),
            Self::Wished(op) => {
                ensure!(stored(tx, s)?.as_deref() == Some(*op), CHANGED);
                Ok(())
            }
        }
    }
}
