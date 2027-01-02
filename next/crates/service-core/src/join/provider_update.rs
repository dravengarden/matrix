//! A person may adopt the installed release of this exact placement. A
//! scheduled update never stops work. It enters the normal idle reload path
//! only after the session, owner, release and worker have been checked again.
use super::*;
use rusqlite::{OptionalExtension, Transaction};

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch("CREATE TABLE IF NOT EXISTS service_provider_updates(
        session TEXT PRIMARY KEY,epoch INTEGER NOT NULL,operation TEXT NOT NULL,caller BLOB NOT NULL,
        source TEXT NOT NULL,target TEXT NOT NULL,started INTEGER NOT NULL) STRICT;")?;
    Ok(())
}

fn newer(current: &str, target: &str) -> bool {
    fn parts(s: &str) -> Option<[u64; 3]> {
        let mut v = [0; 3];
        for (i, n) in s.split('.').enumerate() {
            if n.is_empty()
                || !n.bytes().all(|c| c.is_ascii_digit())
                || (n.starts_with('0') && n.len() > 1)
            {
                return None;
            }
            *v.get_mut(i)? = n.parse().ok()?;
        }
        Some(v)
    }
    matches!((parts(current),parts(target)),(Some(a),Some(b)) if a<b)
}

/// One stored wish for the installed release.
struct Wanted {
    epoch: u64,
    op: String,
    by: Vec<u8>,
    source: String,
    target: String,
    started: bool,
}

impl Joined {
    pub(super) fn update_plan(
        &self,
        tx: &Transaction<'_>,
        s: &str,
        reg: &Registration,
    ) -> Result<Option<UpdatePlan>> {
        let Some((version, digest)) = &self.installed_update else {
            return Ok(None);
        };
        if !self.offers.session_reload
            || !self.host_idle(reg)
            || !reg.owner.signed_in()
            || reg.account().unwrap_or(&self.original) != self.scope
            || manage::resting(tx, s)?
            || manage::leaving(tx, s)?
        {
            return Ok(None);
        }
        let Some(view) = machine::view(tx, s)?
            .filter(|v| !v.exited && v.binding.worker.is_some() && v.ready.is_some())
        else {
            return Ok(None);
        };
        let launch = &view.binding.launch;
        if launch.provider != reg.provider
            || launch.provider_generation_digest == *digest
            || !newer(&launch.provider_version, version)
            || self
                .catalog
                .pin(&reg.provider)
                .ok()
                .is_none_or(|p| p.manifest().version != *version)
        {
            return Ok(None);
        }
        let scheduled=tx.kept_row("SELECT EXISTS(SELECT 1 FROM service_provider_updates WHERE session=? AND epoch=? AND source=? AND target=? AND started=0)",
            (s,view.binding.epoch,&launch.provider_generation_digest,digest),|r|r.get(0))?;
        Ok(Some(UpdatePlan {
            current: launch.provider_version.clone(),
            source: launch.provider_generation_digest.clone(),
            target: digest.clone(),
            version: version.clone(),
            epoch: view.binding.epoch,
            scheduled,
        }))
    }

    pub(super) fn request_update(
        &self,
        caller: &Principal,
        q: &Hibernate,
        wish: &UpdateWish,
        order: Option<&control::Order>,
    ) -> Result<Response> {
        let s = &q.session;
        let reg = self.registration(s)?;
        ensure!(
            q.reload == Some(true) && &reg.owner == caller && caller.signed_in(),
            "person required"
        );
        let (revision, state) = self.latest(s)?;
        let open = matches!((self.gate)(s), StartGate::Open);
        let sender = order.map(control::Order::by);
        let sender = sender.as_ref().unwrap_or(caller);
        let mut mark = None;
        let stored = self.store_once(sender, ("hibernate", &q.operation, s), q, |tx| {
            Self::check_revision(tx, s, revision)?;
            let plan = self.update_plan(tx, s, &reg)?.context(CHANGED)?;
            ensure!(
                plan.epoch == wish.epoch
                    && plan.source == wish.source
                    && plan.target == wish.target,
                CHANGED
            );
            if wish.when_idle == Some(false) {
                ensure!(plan.scheduled, CHANGED);
                tx.execute(
                    "DELETE FROM service_provider_updates WHERE session=? AND started=0",
                    [s],
                )?;
                return control::Order::also(order, tx, self, s);
            }
            ensure!(!plan.scheduled && open, "not accepted: update unavailable");
            let by = serde_json::to_vec(caller)?;
            let immediate = wish.when_idle.is_none();
            tx.execute(
                "INSERT INTO service_provider_updates VALUES(?,?,?,?,?,?,?)",
                (
                    s,
                    plan.epoch,
                    &q.operation,
                    &by,
                    &plan.source,
                    &plan.target,
                    immediate,
                ),
            )?;
            if immediate {
                mark = Some(self.begin_update(tx, s, &state, &plan, (&q.operation, &by), false)?);
            }
            control::Order::also(order, tx, self, s)
        })?;
        self.show_update(s, mark);
        Ok(stored)
    }

    pub(super) fn begin_update(
        &self,
        tx: &Transaction<'_>,
        s: &str,
        state: &Value,
        plan: &UpdatePlan,
        (op, caller): (&str, &[u8]),
        automatic: bool,
    ) -> Result<Updating> {
        let cursor = &state["cursor"];
        self.check_rest(tx, s, cursor)?;
        ensure!(
            cursor["phase"] == "ready" && cursor["queue"] == json!([]),
            BUSY
        );
        tx.execute(
            "INSERT INTO service_reloads VALUES(?,?,?,?)",
            (s, plan.epoch, op, caller),
        )?;
        tx.execute("INSERT INTO service_rest VALUES(?,?)", (s, plan.epoch))?;
        Ok(Updating {
            source: plan.current.clone(),
            target: plan.version.clone(),
            automatic,
            since: (self.now)(),
        })
    }

    /// Once the start of the update is stored. Until then `mark_update` tells it
    /// from the ledger.
    pub(super) fn show_update(&self, s: &str, mark: Option<Updating>) {
        if let Some(mark) = mark {
            let mut rt = self.runtime.lock().unwrap();
            rt.updating.insert(s.into(), mark);
        }
    }

    // Never adopt a different release after an interrupted reload. Destructive
    // work (ending the idle worker) stays behind the existing rest checks.
    pub(super) fn updates_ready(&self) -> Result<()> {
        let rows=self.db.read_with(|tx|{
            let mut q=tx.prepare("SELECT session,epoch,operation,caller,source,target,started FROM service_provider_updates")?;
            Ok(q.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,u64>(1)?,r.get::<_,String>(2)?,
                r.get::<_,Vec<u8>>(3)?,r.get::<_,String>(4)?,r.get::<_,String>(5)?,r.get::<_,bool>(6)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        for (s, epoch, op, by, source, target, started) in rows {
            let wish = Wanted {
                epoch,
                op,
                by,
                source,
                target,
                started,
            };
            let done = self.update_ready(&s, &wish);
            if self.apart(&s, "update", done) == Some(true) {
                self.changed(&s);
            }
        }
        Ok(())
    }

    fn update_ready(&self, s: &str, wish: &Wanted) -> Result<bool> {
        let Wanted {
            epoch,
            op,
            by,
            source,
            target,
            started,
        } = wish;
        let (epoch, started) = (*epoch, *started);
        if !self.owns(s)? {
            return Ok(false);
        }
        let current = self
            .installed_update
            .as_ref()
            .is_some_and(|(_, digest)| digest == target);
        if started && current {
            return Ok(false);
        }
        let reg = self.registration(s)?;
        let (rev, state) = self.latest(s)?;
        let open = matches!((self.gate)(s), StartGate::Open);
        if current
            && (state["cursor"]["phase"] == "running" || state["cursor"]["phase"] == "writing")
        {
            return Ok(false);
        }
        let mut mark = None;
        let done = self.db.write_with(|tx|{
                if !tx.query_row("SELECT EXISTS(SELECT 1 FROM service_provider_updates WHERE session=? AND operation=? AND started=?)",
                   (s,op,started),|r|r.get::<_,bool>(0))? {return Ok(false)}
                if !started && current && reg.owner==serde_json::from_slice::<Principal>(by)?
                    && let Some(plan)=self.update_plan(tx,s,&reg)?
                    && plan.scheduled && plan.epoch==epoch && plan.source==*source {
                    if !open || state["cursor"]["phase"]!="ready" || state["cursor"]["queue"]!=json!([])
                        || Self::check_revision(tx,s,rev).is_err() || self.check_rest(tx,s,&state["cursor"]).is_err(){
                        return Ok(false)
                    }
                    mark = Some(self.begin_update(tx,s,&state,&plan,(op,by),true)?);
                    tx.execute("UPDATE service_provider_updates SET started=1 WHERE session=?",[s])?;
                }else{
                    if started && tx.execute("DELETE FROM service_reloads WHERE session=? AND operation=?",(s,op))?==1{
                        tx.execute("DELETE FROM service_rest WHERE session=? AND epoch=?",(s,epoch))?;
                    }
                    tx.execute("DELETE FROM service_provider_updates WHERE session=?",[s])?;
                }
                Ok(true)
            })?;
        self.show_update(s, mark);
        Ok(done)
    }

    pub(super) fn guard_update(&self, tx: &Transaction<'_>, s: &str, id: &str) -> Result<()> {
        if let Some(op)=id.strip_prefix("command:reload/") &&
            let Some(target)=tx.query_row("SELECT target FROM service_provider_updates WHERE session=? AND operation=? AND started=1",
                (s,op),|r|r.get::<_,String>(0)).optional()?{
            ensure!(self.installed_update.as_ref().is_some_and(|(_,digest)|digest==&target),CHANGED);
        }
        Ok(())
    }
}

#[test]
fn only_newer_numeric_releases() {
    assert!(newer("1.9.9", "1.10.0"));
    assert!(!newer("2.0", "1.9.1"));
    assert!(!newer("2", "2.0.0"));
    assert!(!newer("1", "2-unknown"));
}
