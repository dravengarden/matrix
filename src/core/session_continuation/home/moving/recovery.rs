//! Called with the session lane closed. Only a durable purge authorizes
//! deletion. A restore requires a separate, explicit operator decision.
use super::*;
use crate::{
    actor_ledger::HomeWriter,
    file_origin::{DataFile, Origins},
    session_rows::SessionTables,
};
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
    tx.execute("DELETE FROM session_context_restores WHERE session=?", [id])?;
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Epochs {
    pub main: Option<i64>,
    pub ledger: Option<i64>,
}

impl Epochs {
    fn observed(origins: &Origins) -> Result<Self> {
        let epoch = |file| {
            origins
                .last_restore(file)
                .context("unobserved session database")
        };
        Ok(Self {
            main: epoch(DataFile::Main)?,
            ledger: epoch(DataFile::Ledger)?,
        })
    }

    fn check(self, db: &Connection, id: &str) -> Result<()> {
        let known = db
            .query_row(
                "SELECT main_epoch,ledger_epoch FROM session_context_restores WHERE session=?",
                [id],
                |row| {
                    Ok(Self {
                        main: row.get(0)?,
                        ledger: row.get(1)?,
                    })
                },
            )
            .optional()?;
        ensure!(
            known.unwrap_or(Self {
                main: None,
                ledger: None
            }) == self,
            "session context restore needs review"
        );
        Ok(())
    }
}

/// Recover one of the IDs from sessions_to_check. None denotes a completed
/// purge. A missing row without proof must never be treated as a purge.
pub fn recover(
    writer: &mut HomeWriter,
    main: &mut Connection,
    origins: &Origins,
    id: &str,
) -> Result<Option<Place>> {
    let epochs = Epochs::observed(origins)?;
    if purged(main, id)? {
        purge(writer, main, id)?;
        return Ok(None);
    }
    let tx = main.transaction_with_behavior(TransactionBehavior::Immediate)?;
    install(&tx)?;
    epochs.check(&tx, id)?;
    writer.core::<SessionTables, _>(|home| recover_home(home, &tx, id))?;
    let place = writer.core::<SessionTables, _>(|home| recover_main(&tx, home, id))?;
    tx.commit()?;
    Ok(Some(place))
}

/// Never settle a delivery by selecting an older copy without it. A preparing
/// operation whose worker history may have gone must first be reconciled.
fn keep_uncertain(selected: &Rows, other: &Rows) -> Result<()> {
    let chosen = selected.context()?;
    let delivery = chosen.delivery.as_ref();
    ensure!(
        !delivery.is_some_and(|d| d.state == "preparing"),
        "delivery needs inspection"
    );
    if let Some(old) = other.context()?.delivery
        && matches!(old.state.as_str(), "preparing" | "unknown")
    {
        ensure!(
            delivery.is_some_and(|d| d.state == "unknown"
                && d.operation == old.operation
                && d.fingerprint == old.fingerprint
                && d.session_id == old.session_id),
            "cannot discard an uncertain delivery"
        );
    }
    Ok(())
}

/// An operator names the reviewed file epochs, the authoritative side and
/// its exact session and generation. Admission remains closed throughout.
/// A crash before the main commit still requires the explicit decision.
/// Repeating it with the same evidence is safe.
pub fn acknowledge_restore(
    writer: &mut HomeWriter,
    main: &mut Connection,
    origins: &Origins,
    reviewed: Epochs,
    source: Place,
    at: At<'_>,
    floor: &std::path::Path,
) -> Result<()> {
    decide(writer, main, origins, reviewed, source, at, |home| {
        ledger_format::mark_in_use(home, floor, ledger_format::SESSION_CONTEXT)
    })
}

pub(in super::super) fn decide(
    writer: &mut HomeWriter,
    main: &mut Connection,
    origins: &Origins,
    reviewed: Epochs,
    source: Place,
    at: At<'_>,
    authorize: impl FnOnce(&Connection) -> Result<()>,
) -> Result<()> {
    let tx = main.transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure!(
        reviewed.main.is_some() || reviewed.ledger.is_some(),
        "no restore to acknowledge"
    );
    ensure!(
        Epochs::observed(origins)? == reviewed,
        "restore epochs changed"
    );
    ensure!(!purged(&tx, at.session)?, "session was purged");
    install(&tx)?;
    let side = match source {
        Place::Main => "main",
        Place::Actor => "actor",
    };
    let previous = tx
        .query_row(
            "SELECT source,generation,owner FROM session_context_restores
         WHERE session=? AND main_epoch IS ? AND ledger_epoch IS ?",
            params![at.session, reviewed.main, reviewed.ledger],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, u64>(2)?,
                ))
            },
        )
        .optional()?;
    if let Some((chosen, generation, owner)) = previous {
        ensure!(
            chosen == side && owner == at.owner && generation == at.generation,
            "this restore already has a different decision"
        );
        return Ok(());
    }
    let stored = main_rows(&tx, at.session)?;
    writer.core::<SessionTables,_>(|home|{
        at.check(home)?;
        match source {
            Place::Actor=>{
                let leaving:bool=home.query_row(
                    "SELECT place='leaving' FROM core_session_context_rows
                     WHERE session=? AND generation=? AND owner=?",
                    params![at.session,at.generation,at.owner],|row|row.get(0))?;
                if leaving {switch(home,at,"leaving","actor",at.generation,None)?;}
                keep_uncertain(&at.read(home)?,&stored)?;
            }
            Place::Main=>{
                // The main mark must identify the reviewed copy, even when
                // the restored ledger predates the session context table.
                mark(&tx,at)?;
                stored.fork()?;
                let old=home.query_row(
                    "SELECT fork,context FROM core_session_context_rows WHERE session=?",
                    [at.session],|row|Ok(Rows{fork:row.get(0)?,context:row.get(1)?})
                ).optional()?.unwrap_or_default();
                keep_uncertain(&stored,&old)?;
                authorize(home)?;
                home.execute(
                    "INSERT INTO core_session_context_rows VALUES(?,?,?,'main',NULL,NULL,0,?)
                     ON CONFLICT(session) DO UPDATE SET owner=excluded.owner,generation=excluded.generation,
                     place='main',fork=NULL,context=NULL,initial=0,returned=excluded.returned",
                    params![at.session,at.owner,at.generation,returned_digest(&tx,at.session)?])?;
            }
        }
        Ok(())
    })?;
    tx.execute(
        "INSERT INTO session_context_moves VALUES(?,?,?,NULL,?)
         ON CONFLICT(session) DO UPDATE SET owner=excluded.owner,generation=excluded.generation,
         other=NULL,place=excluded.place",
        params![at.session, at.owner, at.generation, side],
    )?;
    tx.execute(
        "INSERT INTO session_context_restores VALUES(?,?,?,?,?,?)
         ON CONFLICT(session) DO UPDATE SET main_epoch=excluded.main_epoch,ledger_epoch=excluded.ledger_epoch,
         source=excluded.source,generation=excluded.generation,owner=excluded.owner",
        params![at.session,reviewed.main,reviewed.ledger,side,at.generation,at.owner])?;
    tx.commit()?;
    Ok(())
}
