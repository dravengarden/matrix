//! A display preference only. A detached session retains its parent and rights.
use super::*;
use rusqlite::Transaction;

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_detached(session TEXT PRIMARY KEY) STRICT;",
    )?;
    Ok(())
}

pub(super) fn list(tx: &Transaction<'_>) -> Result<Vec<Id>> {
    Ok(tx
        .prepare("SELECT session FROM service_detached ORDER BY session")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

pub(super) fn detach(tx: &Transaction<'_>, q: &SidebarDetach) -> Result<()> {
    ensure!(
        tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM service_sessions WHERE session=?)",
            [&q.session],
            |r| r.get::<_, bool>(0)
        )?,
        "not accepted: this session does not exist here"
    );
    if q.detached {
        tx.execute(
            "INSERT OR IGNORE INTO service_detached VALUES(?)",
            [&q.session],
        )?;
        ensure!(
            tx.query_row("SELECT count(*) FROM service_detached", [], |r| r
                .get::<_, usize>(0))?
                <= 4096,
            "not accepted: too many detached sessions"
        );
    } else {
        tx.execute("DELETE FROM service_detached WHERE session=?", [&q.session])?;
    }
    Ok(())
}
