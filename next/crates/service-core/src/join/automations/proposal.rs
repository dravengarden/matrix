//! A replacement is never schedulable until a person accepts it. Keep the
//! current row, its running revision, due cursor and failure count untouched.
use super::*;

impl Joined {
    // An owner edit on the reader release can supersede an outstanding
    // proposal without updating its pointer. Keep the original history, but
    // never ask for approval of that older plan over the newer owner edit.
    pub(crate) fn pending_automation_revision(
        tx: &Transaction<'_>,
        owner: &str,
        id: &str,
    ) -> rusqlite::Result<Option<u64>> {
        if !tx.table_exists(None, "automation_proposals")? {
            return Ok(None);
        }
        tx.query_row(
            "SELECT p.revision FROM automation_proposals p
             JOIN automations a USING(owner,id)
             WHERE p.owner=?1 AND p.id=?2 AND a.state IN ('active','paused')
             AND NOT EXISTS(SELECT 1 FROM automation_revisions r
                            WHERE r.owner=?1 AND r.id=?2 AND r.revision>p.revision)",
            (owner, id),
            |r| r.get(0),
        )
        .optional()
    }
}

pub(super) fn stage(
    tx: &Transaction<'_>,
    owner: &str,
    id: &str,
    current: u64,
    plan: &AutomationPlan,
    pin: &str,
) -> Result<()> {
    let revision = next_revision(tx, owner, id, current)?;
    tx.execute_batch(include_str!("proposals.sql"))?;
    tx.execute(
        "INSERT INTO automation_revisions VALUES(?,?,?,?,?)",
        (
            owner,
            id,
            revision,
            timing::stored(plan, String::new())?.0,
            pin,
        ),
    )?;
    tx.execute("INSERT INTO automation_proposals VALUES(?,?,?) ON CONFLICT(owner,id) DO UPDATE SET revision=excluded.revision",(owner,id,revision))?;
    tx.execute(
        "UPDATE automations SET challenge=NULL WHERE owner=? AND id=?",
        (owner, id),
    )?;
    Ok(())
}

pub(super) fn load(
    tx: &Transaction<'_>,
    owner: &str,
    id: &str,
) -> Result<Option<(u64, Vec<u8>, String)>> {
    Ok(tx.query_row("SELECT revision,plan,binding FROM automation_proposals JOIN automation_revisions USING(owner,id,revision) WHERE owner=? AND id=?",(owner,id),|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?)
}

pub(super) fn decide(
    tx: &Transaction<'_>,
    owner: &str,
    id: &str,
    q: &AutomationCommand,
    now: u64,
    revision: u64,
    token: &str,
) -> Result<()> {
    let (pending, bytes, binding) = load(tx, owner, id)?.context("missing proposal")?;
    ensure!(q.expected == Some(pending), "stale revision");
    ensure!(tx.execute("UPDATE automations SET challenge=NULL WHERE owner=? AND id=? AND challenge=? AND operation=? AND expires>? AND expires<=?",(owner,id,token,&q.operation,now,now+120000))?==1,"expired challenge");
    if q.action == A::Approve {
        let p: AutomationPlan = serde_json::from_slice(&bytes)?;
        let binding = timing::approve(&timing::plan(&bytes, &binding)?, &binding)?;
        let due = timing::first(p.every_ms, &binding, now)?;
        ensure!(tx.execute("UPDATE automations SET title=?,revision=?,account=?,plan=?,every_ms=?,window_ms=?,binding=?,
            due=CASE WHEN state='active' THEN ? ELSE NULL END WHERE owner=? AND id=? AND state IN ('active','paused')",
            (&p.title,revision.max(pending)+1,&p.account,bytes,p.every_ms,p.window_ms,binding,due,owner,id))?==1,"not active");
    }
    tx.execute(
        "DELETE FROM automation_proposals WHERE owner=? AND id=?",
        (owner, id),
    )?;
    Ok(())
}
