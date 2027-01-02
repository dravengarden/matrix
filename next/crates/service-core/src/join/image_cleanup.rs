//! The Machine may have accepted a preparation even if the reply never
//! arrived. Remember its exact location before asking, through permanent
//! deletion and until this same Machine confirms CloseManagedChild.
use super::*;
use rusqlite::Transaction;

fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(include_str!("image_cleanup.sql"))?;
    Ok(())
}

pub(super) fn remember(
    tx: &Transaction<'_>,
    parent: &str,
    child: &str,
    machine: &str,
) -> Result<()> {
    install(tx)?;
    ensure!(
        !purge::deleted(tx, child)?
            && !tx
                .prepare("SELECT 1 FROM service_sessions WHERE session=?")?
                .exists([child])?,
        "child unavailable"
    );
    tx.execute(
        "INSERT OR IGNORE INTO service_image_cleanup VALUES(?,?,?,0)",
        (child, machine, parent),
    )?;
    ensure!(tx.prepare("SELECT 1 FROM service_image_cleanup WHERE child=? AND machine=? AND parent=? AND retired=0")?.exists((child,machine,parent))?,"image placement changed");
    Ok(())
}

/// For a child whose session exists: the Machine of its caller makes its files.
pub(super) fn place(tx: &Transaction<'_>, parent: &str, child: &str) -> Result<()> {
    install(tx)?;
    ensure!(
        tx.execute(
            "INSERT INTO service_image_cleanup
             SELECT ?1,machine,?2,0 FROM service_projects WHERE session=?2",
            (child, parent),
        )? == 1,
        "no place for the files of the child"
    );
    Ok(())
}

/// A round of these calls, its child and where its picture is made.
type Round = (String, String, calls::images::Pin);

fn rounds(tx: &Transaction<'_>, which: &str, of: &str) -> Result<Vec<Round>> {
    if !tx.table_exists(None, "agent_image_rounds")? {
        return Ok(vec![]);
    }
    let mut query = tx.prepare(&format!(
        "SELECT child,caller,binding FROM agent_image_rounds JOIN agent_calls USING(call) WHERE {which}"
    ))?;
    let mut rows = query.query([of])?;
    let mut found = Vec::new();
    while let Some(r) = rows.next()? {
        found.push((
            r.get(0)?,
            r.get(1)?,
            serde_json::from_slice(r.get_ref(2)?.as_blob()?)?,
        ));
    }
    Ok(found)
}

/// Before a deletion is decided: `owe` can do its part afterwards.
pub(super) fn check(tx: &Transaction<'_>, s: &str) -> Result<()> {
    for (child, parent, pin) in rounds(tx, "caller=?1 OR child=?1", s)? {
        let b = pin.binding;
        ensure!(
            b.parent_session_id == parent && b.accepts(&child, &b.machine_id, &b.cwd),
            "invalid managed location"
        );
        ensure!(
            !tx.table_exists(None, "service_image_cleanup")?
                || !tx
                    .prepare("SELECT 1 FROM service_image_cleanup WHERE child=? AND machine<>?")?
                    .exists((&child, &b.machine_id))?,
            "image placement changed"
        );
    }
    Ok(())
}

/// A round admitted before this cleanup reader can still have its pin. It is
/// noted in the commit that takes its call.
pub(super) fn owe(tx: &Transaction<'_>, calls: &[String]) -> Result<()> {
    for call in calls {
        for (child, parent, pin) in rounds(tx, "call=?1", call)? {
            install(tx)?;
            tx.execute(
                "INSERT OR IGNORE INTO service_image_cleanup VALUES(?,?,?,0)",
                (child, pin.binding.machine_id, parent),
            )?;
        }
    }
    Ok(())
}

/// A piece of the cleanups that no longer wait for this session, once its calls
/// are gone. False when nothing was left.
pub(super) fn retire(tx: &Transaction<'_>, s: &str) -> Result<bool> {
    Ok(tx.table_exists(None, "service_image_cleanup")?
        && tx.execute(
            "UPDATE service_image_cleanup SET retired=1,parent=NULL WHERE rowid IN
             (SELECT rowid FROM service_image_cleanup WHERE parent=?1 OR (child=?1 AND retired=0) LIMIT 256)",
            [s],
        )? > 0)
}

// A purge on the reader release leaves the original parent ID behind.
// Trash keeps its session row. Check both placement guards again at acknowledgement.
// A child that read its last stays, with its files gone.
const READY: &str = "((c.retired=1 OR NOT EXISTS(
    SELECT 1 FROM service_sessions WHERE session=c.parent))
    AND NOT EXISTS(SELECT 1 FROM service_sessions WHERE session=c.child)
    AND NOT EXISTS(SELECT 1 FROM service_deletions WHERE session=c.child AND cleaned<>1)
    OR EXISTS(SELECT 1 FROM agent_operations e WHERE e.caller=c.child
        AND e.operation='reads/ended' AND json_extract(e.receipt,'$.removed')=0))";

impl Joined {
    pub(crate) fn image_debts(&self) -> Result<Vec<(String, String)>> {
        self.db.read_with(|tx| {
            if !tx.table_exists(None, "service_image_cleanup")? {
                return Ok(vec![]);
            }
            let mut query = tx.prepare(&format!(
                "SELECT child,machine FROM service_image_cleanup c WHERE {READY} ORDER BY child"
            ))?;
            Ok(query
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }
    pub(crate) fn image_closed(&self, child: &str, machine: &str) -> Result<()> {
        self.db.write_with(|tx| {
            tx.execute(
                &format!(
                    "DELETE FROM service_image_cleanup AS c WHERE child=? AND machine=? AND {READY}"
                ),
                (child, machine),
            )?;
            calls::rounds::removed(tx, child)
        })
    }
}
