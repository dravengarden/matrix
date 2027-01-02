//! The Reload dialog opts one session into future compatible releases.
//! Reserve the Machine/release pair before ending a worker. A missing proof
//! of successful restart blocks another unattended attempt for a full day.
//! As in the old service, a switch of the Machine or the everyday file may also
//! name every session that had no event for a while.
use super::*;
use matrix_config::schema as keys;
use rusqlite::{OptionalExtension, Transaction};

/// The quiet times, in milliseconds, in which everyone is moved to a release.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Quiet {
    after: u64,
    /// Nobody uses it any more. Its next start takes the release anyway.
    limit: u64,
}

impl Quiet {
    /// What the provider still remembers is worth more than a new release.
    fn read(config: &matrix_config::Config, provider: &str) -> Self {
        let warm = match provider {
            "codex" => 240,
            _ => 60,
        } * 60_000;
        let ms = |key: &matrix_config::Key<std::time::Duration>| {
            u64::try_from(config.get(key).as_millis()).unwrap_or(u64::MAX)
        };
        let after = ms(&keys::PLUGIN_AUTO_UPDATE_IDLE_AFTER).max(warm);
        let limit = ms(&keys::PLUGIN_AUTO_UPDATE_IDLE_LIMIT).max(after);
        Self { after, limit }
    }

    /// Not a call's own session: it ends after its one answer.
    fn names(self, tx: &Transaction<'_>, s: &str, now: u64) -> Result<bool> {
        Ok(tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM service_activity WHERE session=?1 AND changed<=?2 AND changed>?3)
             AND NOT EXISTS(SELECT 1 FROM agent_calls WHERE child=?1)",
            (s, now.saturating_sub(self.after), now.saturating_sub(self.limit)),
            |r| r.get(0),
        )?)
    }
}

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_auto_policy(
      session TEXT PRIMARY KEY,enabled INTEGER NOT NULL,revision INTEGER NOT NULL) STRICT;
      CREATE TABLE IF NOT EXISTS service_auto_hold(
      machine TEXT NOT NULL,target TEXT NOT NULL,session TEXT NOT NULL,epoch INTEGER NOT NULL,
      until_ms INTEGER NOT NULL, PRIMARY KEY(machine,target)) STRICT;
      CREATE INDEX IF NOT EXISTS service_runs_live ON service_runs(session)
       WHERE exited=0 AND worker IS NOT NULL;",
    )?;
    Ok(())
}

impl Joined {
    pub(super) fn auto_policy(
        &self,
        tx: &Transaction<'_>,
        s: &str,
        reg: &Registration,
    ) -> Result<Option<AutoPolicy>> {
        if self.auto_machine.is_none()
            || self.installed_update.is_none()
            || !reg.owner.signed_in()
            || reg.account().unwrap_or(&self.original) != self.scope
            || !self.host_idle(reg)
            || manage::resting(tx, s)?
        {
            return Ok(None);
        }
        Ok(Some(
            tx.query_row(
                "SELECT enabled,revision FROM service_auto_policy WHERE session=?",
                [s],
                |r| {
                    Ok(AutoPolicy {
                        enabled: r.get(0)?,
                        revision: r.get(1)?,
                    })
                },
            )
            .optional()?
            .unwrap_or(AutoPolicy {
                enabled: false,
                revision: 0,
            }),
        ))
    }

    pub(super) fn set_auto(
        &self,
        caller: &Principal,
        q: &Hibernate,
        policy: &AutoPolicy,
    ) -> Result<Response> {
        let s = &q.session;
        let reg = self.registration(s)?;
        ensure!(
            &reg.owner == caller && caller.signed_in() && q.reload.is_none() && q.update.is_none(),
            "person required"
        );
        self.store_once(caller,("hibernate",&q.operation,s),q,|tx|{
            let prior=self.auto_policy(tx,s,&reg)?.context(CHANGED)?;
            ensure!(prior.revision==policy.revision && prior.revision<9007199254740991,CHANGED);
            tx.execute("INSERT INTO service_auto_policy VALUES(?,?,?) ON CONFLICT(session) DO UPDATE SET enabled=excluded.enabled,revision=excluded.revision",
                (s,policy.enabled,policy.revision+1))?;
            Ok(())
        })
    }

    fn updates_everyone(&self, tx: &Transaction<'_>) -> Result<bool> {
        match (&self.auto_machine, &self.machine) {
            (None, _) => Ok(false),
            (Some(_), Some(machine)) => Ok(self.machine_switches(tx, machine)?.auto_update),
            // Without the switches nobody sees or ends a choice from before.
            (Some(_), None) => {
                let file = self.everyday.current();
                Ok(file.get(&keys::PLUGIN_AUTO_UPDATE_IDLE_SESSIONS))
            }
        }
    }

    /// An own choice does not wait. Otherwise the Machine decides.
    fn wants_auto(
        &self,
        tx: &Transaction<'_>,
        s: &str,
        reg: &Registration,
        now: u64,
    ) -> Result<Option<AutoPolicy>> {
        let Some(policy) = self.auto_policy(tx, s, reg)? else {
            return Ok(None);
        };
        let wanted = policy.enabled
            || (self.updates_everyone(tx)?
                && !machine::view(tx, s)?.is_some_and(|v| v.binding.launch.system)
                && Quiet::read(&self.everyday.current(), &reg.provider).names(tx, s, now)?);
        Ok(wanted.then_some(policy))
    }

    pub(super) fn auto_ready(&self) -> Result<()> {
        let (Some(machine), Some((_, target))) = (&self.auto_machine, &self.installed_update)
        else {
            return Ok(());
        };
        let now = (self.now)();
        let hold=self.db.read_with(|tx|Ok(tx.query_row("SELECT session,epoch FROM service_auto_hold WHERE machine=? AND target=? AND until_ms>?",
            (machine,target,now),|r|Ok((r.get::<_,String>(0)?,r.get::<_,u64>(1)?))).optional()?))?;
        if let Some((s, epoch)) = hold {
            if self.db.read_with(|tx| {
                Ok(machine::view(tx, &s)?.is_some_and(|v| {
                    v.binding.epoch > epoch
                        && !v.exited
                        && v.ready.is_some()
                        && v.binding.launch.provider_generation_digest == *target
                }))
            })? {
                self.db.write_with(|tx|{
                    tx.execute("DELETE FROM service_auto_hold WHERE machine=? AND target=? AND session=? AND epoch=?",(machine,target,s,epoch))?;
                    Ok(())
                })?;
            }
            return Ok(());
        }
        let sessions=self.db.read_with(|tx|{
            // Only sessions with a worker, never all there ever were.
            let mut q=tx.prepare(if self.updates_everyone(tx)? {
                "SELECT r.session FROM service_runs r INDEXED BY service_runs_live
                  WHERE r.exited=0 AND r.worker IS NOT NULL
                  AND NOT EXISTS(SELECT 1 FROM service_provider_updates u WHERE u.session=r.session) ORDER BY r.session"
            } else {
                "SELECT p.session FROM service_auto_policy p JOIN service_runs r USING(session)
                  WHERE enabled=1 AND r.exited=0 AND r.worker IS NOT NULL
                  AND NOT EXISTS(SELECT 1 FROM service_provider_updates u WHERE u.session=p.session) ORDER BY p.session"
            })?;
            Ok(q.query_map([],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        for s in sessions {
            let done = self.start_auto(&s, machine, target, now);
            if self.apart(&s, "automatic", done) == Some(true) {
                self.changed(&s);
                break;
            }
        }
        Ok(())
    }

    /// Whether it took the one place of this Machine and release.
    fn start_auto(&self, s: &str, machine: &str, target: &str, now: u64) -> Result<bool> {
        if !self.owns(s)? || !matches!((self.gate)(s), StartGate::Open) || self.blocked(s)? {
            return Ok(false);
        }
        let reg = self.registration(s)?;
        if !self.db.read_with(|tx| {
            Ok(self.wants_auto(tx, s, &reg, now)?.is_some()
                && self.update_plan(tx, s, &reg)?.is_some())
        })? {
            return Ok(false);
        }
        let (rev, state) = self.latest(s)?;
        if state["cursor"]["phase"] != "ready" || state["cursor"]["queue"] != json!([]) {
            return Ok(false);
        }
        self.db.write_with(|tx|{
                let Some(policy)=self.wants_auto(tx,s,&reg,now)? else{return Ok(false)};
                let Some(plan)=self.update_plan(tx,s,&reg)?.filter(|p|!p.scheduled) else{return Ok(false)};
                if Self::check_revision(tx,s,rev).is_err() || self.check_rest(tx,s,&state["cursor"]).is_err(){return Ok(false)}
                let op=format!("auto-{}-{}-{now}",plan.epoch,policy.revision);
                let by=serde_json::to_vec(&reg.owner)?;
                if tx.execute("INSERT INTO service_auto_hold VALUES(?,?,?,?,?) ON CONFLICT(machine,target)
                  DO UPDATE SET session=excluded.session,epoch=excluded.epoch,until_ms=excluded.until_ms WHERE until_ms<=?",
                  (machine,target,s,plan.epoch,now.saturating_add(86400000),now))?==0{return Ok(false)}
                tx.execute("INSERT INTO service_provider_updates VALUES(?,?,?,?,?,?,1)",(s,plan.epoch,&op,&by,&plan.source,target))?;
                self.begin_update(tx,s,&state,&plan,(&op,&by),true)?;
                Ok(true)
            })
    }
}
