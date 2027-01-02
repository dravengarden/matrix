//! A worker's ordinary status text is never evidence of planned shutdown.
use super::*;
use rusqlite::{OptionalExtension, Transaction};
use transcript::Stream;

pub(super) fn permits_idle(id: &str) -> bool {
    // Only a provider already admitted to the host catalog can be selected.
    matches!(id, "codex" | "antigravity" | "claude-code")
}

pub(super) fn provider_data(reg: &Registration) -> Value {
    let mut provider = json!({"id":reg.provider,"enabled":true,"digest":reg.digest});
    if reg.idle_restart && permits_idle(&reg.provider) {
        provider["idle_restart"] = json!(true)
    }
    provider
}

impl Joined {
    /// Supply the digests whose trusted provider data opts into idle restart.
    /// A newly admitted version needs its own grant.
    pub fn with_idle_plugins(mut self, digests: impl IntoIterator<Item = String>) -> Self {
        self.idle_plugins = digests.into_iter().collect();
        self
    }

    pub(super) fn admission(&self, session: &str, first: bool) -> Value {
        let gate = (self.gate)(session);
        // Only create can leave its first start pending for login or account release.
        // reserve() still requires an open gate, even after a restart.
        let held = matches!(gate, StartGate::Held)
            || (!first
                && matches!(
                    gate,
                    StartGate::AccountHold | StartGate::LoginPending | StartGate::LoginLost
                ));
        json!({"held":held,"spaced":!matches!(gate,StartGate::Spacing),"brake":matches!(gate,StartGate::Brake)})
    }

    /// Called only by the authenticated adapter with positive confirmation
    /// of an idle shutdown for this exact worker and start epoch.
    pub fn receive_idle_exit(
        db: &Journal,
        source: &machine_link::Source<'_>,
        epoch: u64,
    ) -> Result<()> {
        let stream = Stream::new(source.session, source.epoch)?;
        let event = stream.decode(source.raw.to_owned())?;
        let body = body::Body::decode(event.raw())?;
        ensure!(
            event.sequence() == source.position
                && !event.is_opaque()
                && matches!(body, body::Body::Exit(machine_wire::WorkerState::Exited)),
            "expected worker exit"
        );
        db.write_with(|tx|{
            let pos=stream.position(tx)?;
            ensure!(pos.received+1==source.position && pos.observed<=source.position,"stale idle report");
            ensure!(tx.execute("UPDATE service_runs SET idle_position=? WHERE session=? AND worker=? AND epoch=? AND exited=0 AND idle_position IS NULL",
                (source.position,source.session,source.epoch,epoch))?==1,"wrong idle worker");
            stream.receive(tx,source.raw.into())?;
            Ok(())
        })
    }

    // A terminal event can precede the broker snapshot. A planned exit
    // alone cannot authorize a new process. Check the exact control again
    // when committing the proposed start.
    pub(super) fn confirmed_idle(tx: &Transaction<'_>, s: &str) -> Result<bool> {
        Ok(tx.query_row(
          "SELECT EXISTS(SELECT 1 FROM service_runs r WHERE r.session=? AND restart=1 AND exited=1
           AND (idle_position IS NOT NULL OR EXISTS(
             SELECT 1 FROM service_ends e JOIN service_hibernated h USING(session,worker,effect)
             WHERE e.session=r.session AND e.epoch=r.epoch AND e.worker=r.worker
             AND e.effect GLOB 'end:idle:*')))",[s],|r|r.get(0))?)
    }

    pub(super) fn restart_gate(
        &self,
        session: &str,
        reg: &mut Registration,
    ) -> Result<Option<Value>> {
        if !permits_idle(&reg.provider)
            || !self.db.read_with(|tx| Self::confirmed_idle(tx, session))?
        {
            return Ok(None);
        }
        self.next_start(session, reg)
    }

    /// The gate of an automatic start with the present agent package.
    pub(super) fn next_start(
        &self,
        session: &str,
        reg: &mut Registration,
    ) -> Result<Option<Value>> {
        if !reg.idle_restart {
            if !self.host_idle(reg) {
                return Ok(None);
            }
            reg.idle_restart = true;
        }
        let Ok(pin) = self.catalog.pin(&reg.provider) else {
            return Ok(None);
        };
        if pin.manifest().machine_program.is_none() || !self.idle_plugins.contains(pin.digest()) {
            return Ok(None);
        }
        reg.digest = pin.digest().into();
        Ok(Some(
            json!({"provider":provider_data(reg),"admission":self.admission(session,false)}),
        ))
    }

    pub(super) fn run_revision(&self, session: &str) -> Result<u64> {
        self.db.read_with(|tx| {
            Ok(tx
                .query_row(
                    "SELECT revision FROM service_runs WHERE session=?",
                    [session],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or(1))
        })
    }

    pub(super) fn record_start(
        tx: &Transaction<'_>,
        session: &str,
        i: &Intake,
        revision: u64,
        epoch: Option<u64>,
    ) -> Result<()> {
        if let Some(epoch) = epoch {
            if !i.create {
                let explicit = i.restart.is_some() && matches!(i.caller, Principal::Person(_));
                let old = tx
                    .query_row(
                        "SELECT epoch,worker,exited,restart FROM service_runs WHERE session=?",
                        [session],
                        |r| {
                            Ok((
                                r.get::<_, u64>(0)?,
                                r.get::<_, Option<String>>(1)?,
                                r.get::<_, bool>(2)?,
                                r.get::<_, bool>(3)?,
                            ))
                        },
                    )
                    .optional()?;
                match old {
                    Some((prior, Some(worker), true, auto))
                        if explicit || (auto && Self::confirmed_idle(tx, session)?) =>
                    {
                        ensure!(
                            !machine::view(tx, session)?.is_some_and(|v| v.missing_conversation()),
                            "not accepted: the previous provider conversation cannot be resumed"
                        );
                        tx.execute(
                            "INSERT OR IGNORE INTO service_exits VALUES(?,?)",
                            (session, prior),
                        )?;
                        let pos = Stream::new(session, &worker)?.position(tx)?;
                        ensure!(
                            prior + 1 == epoch
                                && pos.through == pos.received
                                && (pos.received == pos.observed
                                    || tx.query_row(
                                        "SELECT EXISTS(SELECT 1 FROM service_missing_output
                                     WHERE session=? AND worker=? AND first=? AND last=?)",
                                        (session, &worker, pos.received, pos.observed),
                                        |r| r.get::<_, bool>(0),
                                    )?),
                            "old worker not drained"
                        );
                        // A startup crash can precede the broker's refusal.
                        // Until the reply the broker may ignore another Ensure.
                        // Only the person's Resume may retire the old guard.
                        if let Some(start)=tx.query_row(
                            "SELECT id FROM link_targets JOIN attempts ON attempt_id=id
                            WHERE destination=?1 AND epoch=?2 AND reviewed=0 AND action=?3
                            AND (outcome IS NULL OR outcome=?4)
                            AND NOT EXISTS(SELECT 1 FROM service_ends WHERE session=?1 AND epoch=?2 AND target=id)",
                            (session,prior,serde_json::to_vec(&machine_link::Action::Start)?,serde_json::to_vec(&a::Outcome::Unknown(a::Unknown{tag:a::UnknownTag::Unknown}))?),
                            |r|r.get::<_,String>(0)).optional()? {
                            let v=machine::view(tx,session)?.context("missing start")?;
                            ensure!(explicit && v.exited && v.binding.epoch==prior &&
                                v.start_failure.is_some_and(|(id,_)|id==start),
                                "not accepted: waiting for the Machine start reply");
                            tx.execute("UPDATE link_targets SET reviewed=1 WHERE id=?",[start])?;
                        }
                        // Review can release a write guard only after processing
                        // every old frame, including any late proof of delivery.
                        tx.execute("UPDATE link_targets SET reviewed=1 WHERE id IN
                          (SELECT target FROM service_ends WHERE session=? AND epoch=? AND worker=?)",
                          (session,prior,worker))?;
                    }
                    // Without a person only the wake of a waiting notice.
                    Some((prior, None, false, _))
                        if (explicit || i.id.starts_with("command:idle-wake/"))
                            && prior + 1 == epoch =>
                    {
                        let result:Vec<u8>=tx.query_row("SELECT outcome FROM attempts WHERE destination=? AND epoch=? ORDER BY number LIMIT 1",(session,prior),|r|r.get(0))?;
                        ensure!(
                            matches!(a::decode::<a::Outcome>(&result)?, a::Outcome::NotWritten(_)),
                            "worker not resolved"
                        );
                    }
                    None if explicit && epoch == 1 => {}
                    _ => bail!("worker not resolved"),
                }
                tx.execute(
                    "UPDATE service_sessions SET registration=? WHERE session=?",
                    (serde_json::to_vec(&i.registration)?, session),
                )?;
            } else {
                ensure!(epoch == 1, "wrong initial epoch");
            }
            clearing::forget(tx, session)?;
            tx.execute("INSERT INTO service_runs(session,revision,epoch) VALUES(?,?,?) ON CONFLICT(session) DO UPDATE SET revision=excluded.revision,epoch=excluded.epoch,worker=NULL,exited=0,idle_position=NULL,restart=0",(session,revision,epoch))?;
        } else if let a::Input::Message(m) = &i.input {
            let body: Value = serde_json::from_str(&m.payload)?;
            if body["tag"] == "submit" {
                if let Some(epoch) = body["defer"].as_u64() {
                    ensure!(tx.execute("INSERT OR REPLACE INTO service_idle_queue SELECT session,epoch FROM service_runs WHERE session=? AND epoch=?", (session,epoch))?==1,CHANGED);
                    return Ok(());
                }
                ensure!(waking::pending(tx, session)?.is_none(), BUSY);
            }
            if body["tag"] == "submit" || body["tag"] == "resume" {
                tx.execute(
                    "UPDATE service_runs SET restart=0 WHERE session=?",
                    [session],
                )?;
            }
        }
        Ok(())
    }
}

impl Joined {
    pub(super) async fn idle_event(
        &self,
        session: &str,
        worker: &str,
        event: transcript::Event,
        now: u64,
    ) -> Result<()> {
        let stream = Stream::new(session, worker)?;
        let binding=self.db.read_with(|tx|Ok(tx.query_row(
            "SELECT epoch,revision,idle_position FROM service_runs WHERE session=? AND worker=? AND exited=0",
            (session,worker),|r|Ok((r.get::<_,u64>(0)?,r.get::<_,u64>(1)?,r.get::<_,Option<u64>>(2)?))
        ).optional()?))?;
        let Some((epoch, revision, planned)) = binding else {
            return self
                .db
                .write_with(|tx| reads::advance(tx, session, worker, &event, now));
        };
        let start = self
            .db
            .read(&key(session), Some(revision))?
            .context("missing start")?;
        let effect = start
            .proposal
            .effects
            .first()
            .context("missing start effect")?;
        let proven = self
            .db
            .attempt(&effect.effect_id)?
            .is_some_and(|(scope, a, result)| {
                scope == self.scope
                    && a.epoch == epoch
                    && a.session == session
                    && matches!(result, Some(a::Outcome::Written(_)))
            });
        let normal = proven && (planned==Some(event.sequence()) ||
            (matches!(body::Body::decode(event.raw())?,body::Body::Exit(machine_wire::WorkerState::Exited))
            && self.db.read_with(|tx| Ok(tx.query_row(
              "SELECT EXISTS(SELECT 1 FROM service_ends e JOIN link_targets t ON t.id=e.effect
               WHERE e.session=? AND e.worker=? AND e.epoch=? AND e.effect GLOB 'end:idle:*'
               AND t.worker=e.worker AND t.action=?)",
              (session,worker,epoch,serde_json::to_vec(&machine_link::Action::Hibernate)?),|r|r.get::<_,bool>(0))?))?));
        let sequence = self.db.read_with(|tx| Ok(stream.candidate(tx)?))?;
        let payload = json!({"tag":"exit","source":{"session":session,"epoch":epoch,"sequence":sequence},"normal_idle":normal});
        let pos = events::Position {
            input_id: self
                .db
                .read_with(|tx| events::event_id(tx, session, sequence))?,
            worker: worker.into(),
            event,
            payload,
            sequence,
            ended: None,
        };
        ensure!(
            self.run_input(session, now, Some(pos), None).await? == a::Commit::Committed,
            "uncommitted idle exit"
        );
        Ok(())
    }
}
