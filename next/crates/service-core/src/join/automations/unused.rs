use super::*;
use machine_link::{Action, Session};

// A terminal run may still occupy its first worker. Reconstruct the decision
// from the journal on every sweep, including after a crash before enqueue.
// A prompt claim is disqualifying even if its reply or outcome was lost.
pub(in crate::join) const UNUSED: &str = "end:idle:unused:";

fn eligible(tx: &Transaction<'_>, reg: &Registration, b: &Session) -> Result<String> {
    let s = &b.launch.session_id;
    ensure!(
        b.epoch == 1
            && b.worker.is_some()
            && matches!(&reg.owner,Principal::Automation{run,..} if run==s),
        "not the original run"
    );
    // A held Ready event can leave the follower worker NULL. The authenticated
    // link binding pins the worker even then. A conflicting follower never qualifies.
    let start = machine::start_id(tx, b)?.context("no worker start")?;
    ensure!(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM automation_runs r JOIN service_runs u USING(session)
         WHERE r.session=?1 AND r.owner=?2 AND r.account=?3
         AND r.state IN ('failed','cancelled','skipped','blocked','launch_unknown')
         AND u.epoch=1 AND u.exited=0 AND (u.worker IS NULL OR u.worker=?4))
         AND NOT EXISTS(SELECT 1 FROM service_ops WHERE session=?1
             AND json_extract(CAST(principal AS TEXT),'$.Automation.run') IS NOT ?1)
         AND NOT EXISTS(SELECT 1 FROM service_cursor WHERE session=?1 AND active IS NOT NULL)
         AND NOT EXISTS(SELECT 1 FROM service_begin WHERE session=?1)
         AND NOT EXISTS(SELECT 1 FROM service_ops o JOIN attempts a ON a.attempt_id=o.attempt WHERE o.session=?1)
         AND NOT EXISTS(SELECT 1 FROM link_targets JOIN attempts ON attempt_id=id WHERE destination=?1 AND id<>?5 AND action<>?6)",
         (s,reg.owner.manager(),&b.account,&b.worker,&start,serde_json::to_vec(&Action::Hibernate)?),
         |r|r.get::<_,bool>(0))?,"worker in use");
    Ok(start)
}

pub(super) fn claim(tx: &Transaction<'_>, reg: &Registration, b: &Session, id: &str) -> Result<()> {
    let target = eligible(tx, reg, b)?;
    ensure!(tx.query_row("SELECT EXISTS(SELECT 1 FROM service_ends WHERE session=? AND epoch=1 AND worker=? AND target=? AND effect=?)",
        (&b.launch.session_id,&b.worker,target,id),|r|r.get::<_,bool>(0))?,"worker changed");
    Ok(())
}

impl Joined {
    // Filing only changes presentation. Withdraw on actual session use,
    // including a person command that has not reached the Machine yet.
    pub(in crate::join) fn withdraw_unused(&self, s: &str, id: &str) -> Result<bool> {
        if !id.starts_with(UNUSED) {
            return Ok(false);
        }
        let taken = |tx: &Transaction<'_>| -> Result<bool> {
            Ok(!self.offers.automations
                || tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM service_ops WHERE session=?1
                     AND json_extract(CAST(principal AS TEXT),'$.Automation.run') IS NOT ?1)",
                    [s],
                    |r| r.get::<_, bool>(0),
                )?)
        };
        if !self.db.read_with(taken)? {
            return Ok(false);
        }
        self.withdraw_end(s, id, |tx| {
            ensure!(taken(tx)?, "ownership changed");
            Ok(())
        })?;
        Ok(true)
    }

    pub(in crate::join) fn end_unused(&self, s: &str, w: &str) -> Result<bool> {
        let Some(v) = self.db.read_with(|tx| {
            let terminal = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM automation_runs WHERE session=? AND account=?
                 AND (state IN ('cancelled','skipped','blocked','launch_unknown') OR state='failed'
                 AND NOT EXISTS(SELECT 1 FROM service_ops o JOIN attempts a ON a.attempt_id=o.attempt WHERE o.session=automation_runs.session)))",
                (s, &self.scope),
                |r| r.get::<_, bool>(0),
            )?;
            if !terminal {
                return Ok(None);
            }
            machine::view(tx, s)
        })?
        else {
            return Ok(false);
        };
        let b = &v.binding;
        ensure!(
            b.account == self.scope
                && b.launch.session_id == s
                && b.worker.as_deref() == Some(w)
                && v.turn.is_none()
                && v.permissions.is_empty()
                && !v.exited
                && !v.crashed
                && !v.worker_fault
                && !v.unreachable
                && !v.uncertain_effect
                && v.ready.is_some()
                && v.end_refusal.is_none(),
            "worker unavailable"
        );
        if self.runtime.lock().unwrap().retry_idle.contains_key(s) {
            return Ok(true);
        }
        let target = self.db.read_with(|tx| {
            let reg = Self::registration_in(tx, s)?.context("no registration")?;
            eligible(tx, &reg, b)
        })?;
        let operation = format!("idle:unused:{s}");
        let q = EndWorker {
            tag: EndWorkerTag::EndWorker,
            operation: operation.clone(),
            session: s.into(),
            attempt_id: target,
        };
        self.enqueue_end(&q, &v, operation, |tx| {
            let reg = Self::registration_in(tx, s)?.context("no registration")?;
            ensure!(
                eligible(tx, &reg, b)? == q.attempt_id
                    && !tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM service_ends WHERE session=? AND epoch=1)",
                        [s],
                        |r| r.get::<_, bool>(0)
                    )?,
                "already ending"
            );
            crate::execution::wish(tx, s)
        })?;
        Ok(true)
    }
}
