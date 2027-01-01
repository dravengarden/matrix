//! A reload is an idle exit followed by one ordinary personal Resume. Bind
//! that second step to the exact generation and cancel it on newer input.
use super::*;
use rusqlite::Transaction;

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch("CREATE TABLE IF NOT EXISTS service_reloads(session TEXT PRIMARY KEY,epoch INTEGER NOT NULL,operation TEXT NOT NULL,caller BLOB NOT NULL) STRICT;")?;
    super::provider_update::install(tx)?;
    super::automatic::install(tx)?;
    Ok(())
}

pub(super) fn guard(tx: &Transaction<'_>, session: &str, id: &str) -> Result<()> {
    if let Some(op) = id.strip_prefix("command:reload/") {
        ensure!(Joined::confirmed_idle(tx,session)? && !manage::resting(tx,session)?
        && tx.query_row("SELECT EXISTS(SELECT 1 FROM service_reloads JOIN service_runs USING(session,epoch) WHERE session=? AND operation=?)",
            (session,op), |r| r.get::<_,bool>(0))?, CHANGED);
    }
    Ok(())
}

impl Joined {
    pub(super) async fn reload_ready(&self) -> Result<()> {
        self.whole("automatic", &self.auto_ready());
        self.whole("update", &self.updates_ready());
        let wishes = self.db.read_with(|tx| {
            let mut q = tx.prepare("SELECT session,operation,caller FROM service_reloads")?;
            Ok(q.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        for (s, op, raw) in wishes {
            let done = self.reload_one(&s, &op, &raw).await;
            self.apart(&s, "reload", done);
        }
        Ok(())
    }

    async fn reload_one(&self, s: &str, op: &str, raw: &[u8]) -> Result<()> {
        if !self.owns(s)? {
            return Ok(());
        }
        let gate = (self.gate)(s);
        if self.offers.session_reload
            && !matches!(
                gate,
                StartGate::AccountHold | StartGate::LoginPending | StartGate::LoginLost
            )
            && !self.blocked(s)?
            && self.db.read_with(|tx| manage::leaving(tx, s))?
        {
            if !matches!(gate, StartGate::Open)
                || !self.db.read_with(|tx| Self::confirmed_idle(tx, s))?
                || self.finishing_end(s)?
            {
                return Ok(());
            }
            // A session asked for it, for the owner of both. It can have been
            // deleted meanwhile, and then nobody waits for this any more.
            let asked = match apart::read_principal(raw)? {
                Principal::Agent(from) => self.find_registration(&from)?.map(|reg| {
                    let order = control::Order::helping(from, op);
                    (reg.owner, Some(order))
                }),
                person => Some((person, None)),
            };
            if let Some((caller, order)) = asked
                && self.latest(s)?.1["cursor"]["queue"] == json!([])
                && self.check_person(&caller, s).is_ok()
            {
                let request = Request::Resume(Resume {
                    tag: ResumeTag::Resume,
                    pause_mark: None,
                    session: s.into(),
                    operation: format!("reload/{op}"),
                });
                // The wish leaves the ledger with this start.
                self.mark_update(s)?;
                match self
                    .accept_all(caller, &request, None, None, None, order)
                    .await
                {
                    Ok(_) => return Ok(()),
                    Err(e) if matches!(e.to_string().as_str(), BUSY | CHANGED) => return Ok(()),
                    Err(_) => {}
                }
            }
        }
        self.db.write_with(|tx| {
            tx.execute("DELETE FROM service_provider_updates WHERE session=? AND operation=? AND started=1",(s,op))?;
            tx.execute(
                "DELETE FROM service_reloads WHERE session=? AND operation=?",
                (s, op),
            )?;
            Ok(())
        })?;
        self.changed(s);
        Ok(())
    }
}
