//! Called with the session lane closed. Only a durable purge authorizes
//! deletion. A restore requires a separate, explicit operator decision.
use super::*;
use crate::{actor_ledger::HomeWriter, session_rows::SessionTables};
use rusqlite::TransactionBehavior;

fn purged(db: &Connection, id: &str) -> Result<bool> {
    let (gone, proof): (bool, bool) = db.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM sessions WHERE id=?1),
                EXISTS(SELECT 1 FROM session_purges WHERE session_id=?1)",
        [id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    ensure!(
        gone == proof,
        "missing or contradictory session purge evidence"
    );
    Ok(proof)
}

/// With a kill after the first commit, the ledger row still names the
/// session for startup. After the second commit there is nothing to find.
pub fn purge(writer: &mut HomeWriter, main: &mut Connection, id: &str) -> Result<()> {
    let tx = main.transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure!(purged(&tx, id)?, "the session was not purged");
    install(&tx)?;
    tx.execute("DELETE FROM session_context_moves WHERE session=?", [id])?;
    for prefix in KEYS {
        tx.execute(
            "DELETE FROM settings WHERE key=?",
            [format!("{prefix}{id}")],
        )?;
    }
    #[cfg(test)]
    crate::store::preferences::faults::hit("inside context purge main")?;
    tx.commit()?;
    #[cfg(test)]
    crate::store::preferences::faults::hit("after context purge main")?;
    writer.core::<SessionTables, _>(|tx| {
        tx.execute(
            "DELETE FROM core_session_context_rows WHERE session=?",
            [id],
        )?;
        #[cfg(test)]
        crate::store::preferences::faults::hit("inside context purge ledger")?;
        Ok(())
    })?;
    #[cfg(test)]
    crate::store::preferences::faults::hit("after context purge ledger")?;
    Ok(())
}

/// Recover one of the IDs from sessions_to_check. None denotes a completed
/// purge. A missing row without proof must never be treated as a purge.
pub fn recover(
    writer: &mut HomeWriter,
    main: &mut Connection,
    origins: &Origins,
    id: &str,
) -> Result<Option<Place>> {
    if purged(main, id)? {
        purge(writer, main, id)?;
        return Ok(None);
    }
    let observed = Epochs::observed(origins)?;
    let tx = main.transaction_with_behavior(TransactionBehavior::Immediate)?;
    install(&tx)?;
    // A first witness can precede the main mark. Once present, neither
    // file may silently adopt an epoch from a later restore.
    let mark = tx
        .query_row(
            "SELECT main_epoch,ledger_epoch FROM session_context_moves WHERE session=?",
            [id],
            Epochs::read,
        )
        .optional()?;
    writer.core::<SessionTables, _>(|home| {
        let witness = home.query_row(
            "SELECT main_epoch,ledger_epoch FROM core_session_context_rows WHERE session=?",
            [id],
            Epochs::read,
        )?;
        ensure!(
            observed == witness && mark.is_none_or(|epochs| epochs == observed),
            "session context restore needs review"
        );
        recover_home(home, &tx, id)
    })?;
    let place = writer.core::<SessionTables, _>(|home| recover_main(&tx, home, id))?;
    tx.commit()?;
    Ok(Some(place))
}
