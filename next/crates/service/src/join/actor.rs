use super::*;
use pack_host::{Priority, Snapshot, TurnHost};

struct Host {
    service: Joined,
    session: String,
    now: u64,
    revision: u64,
    input: String,
    pin: Pinned,
    event: Option<events::Position>,
    intake: Option<Intake>,
}

impl TurnHost for Host {
    fn set_aside(
        &mut self,
        snapshot: &Snapshot,
        cause: pack_host::Cause,
        reason: &str,
        answer: Option<&[u8]>,
    ) -> Result<()> {
        ensure!(snapshot.expected_rev == self.revision, "stale failure");
        if self.intake.is_none() {
            self.service.db.set_aside(
                &key(&self.session),
                &self.input,
                self.revision,
                match cause {
                    pack_host::Cause::Failed => ledger::Cause::Failed,
                    pack_host::Cause::NotEvaluated => ledger::Cause::NotEvaluated,
                    pack_host::Cause::AnswerRefused => ledger::Cause::AnswerRefused,
                },
                reason,
                answer,
            )?;
        }
        Ok(())
    }

    fn prepare(&mut self, actor: &str, digest: &str) -> Result<Option<Snapshot>> {
        ensure!(
            actor == key(&self.session) && digest == self.pin.digest(),
            "plugin changed"
        );
        let db = &self.service.db;
        ensure!(!db.needs_review(), "review required");
        let (id, input) = if let Some(command) = &self.intake {
            ensure!(db.next(actor, self.now)?.is_none(), "pending actor input");
            (command.id.clone(), command.input.clone())
        } else if let Some(pos) = &self.event {
            let id = format!("event:{}", pos.sequence);
            let input = a::Input::WorkerEvent(a::WorkerEvent {
                tag: a::WorkerEventTag::WorkerEvent,
                payload: pos.payload.to_string(),
            });
            db.accept(actor, &id, &input)?;
            ensure!(
                db.next(actor, self.now)? == Some((id.clone(), input.clone())),
                "pending input"
            );
            (id, input)
        } else if let Some(next) = db.next(actor, self.now)? {
            ensure!(
                !matches!(next.1, a::Input::WorkerEvent(_)),
                "resume via transcript"
            );
            next
        } else {
            return Ok(None);
        };
        self.input = id.clone();
        let state = match db.read(actor, None)? {
            None => String::new(),
            Some(t) => {
                self.revision = t.expected_rev + 1;
                t.proposal.state
            }
        };
        let body = a::ActorInput {
            state,
            input_id: id,
            input,
            now_ms: self.now,
        };
        Ok(Some(Snapshot {
            input: serde_json::to_vec(&body)?,
            source_pos: self.revision + 1,
            expected_rev: self.revision,
        }))
    }
}

impl Ledger for Host {
    type Error = anyhow::Error;
    fn commit(&mut self, turn: a::Turn) -> Result<a::Commit> {
        ensure!(
            turn.actor == key(&self.session)
                && turn.expected_rev == self.revision
                && turn.input_id == self.input,
            "stale turn"
        );
        let p = &turn.proposal;
        ensure!(
            self.intake.is_none() || p.answer.is_some(),
            "not accepted: missing command answer"
        );
        ensure!(
            p.messages.is_empty() && p.effects.len() <= 1 && p.timers.len() == p.effects.len(),
            "unexpected outputs"
        );
        if let Some(effect) = p.effects.first() {
            let wake = &p.timers[0];
            ensure!(
                wake.timer.timer_id == effect.effect_id
                    && wake.timer.payload == effect.kind
                    && wake.due_ms == self.now + 30000,
                "invalid timer"
            );
        }
        let session = &self.session;
        let reg = self
            .intake
            .as_ref()
            .map(|i| i.registration.clone())
            .map_or_else(|| self.service.registration(session), Ok)?;
        if let Some(a::CommandAnswer::NotAccepted(n)) = &p.answer {
            bail!("not accepted: {}", n.reason)
        }
        let binding = if p.effects.is_empty() {
            None
        } else {
            self.service
                .validate_effect(session, &turn, &reg, self.intake.as_ref())?
        };
        let link = binding
            .as_ref()
            .map(|id| (id.clone(), p.effects[0].effect_id.clone()));
        let save = |tx: &rusqlite::Transaction<'_>| -> Result<()> {
            if let Some((ref id, ref attempt)) = link {
                ensure!(tx.execute("UPDATE service_ops SET attempt=?1 WHERE session=?2 AND id=?3 AND attempt IS NULL",(attempt,session,id))?==1,"prompt already bound");
            }
            Ok(())
        };
        if let Some(i) = &self.intake {
            return self.service.db.command_with(turn, &i.input, |tx| {
                if i.create {
                    ensure!(
                        tx.query_row("SELECT count(*) FROM service_sessions", [], |r| r
                            .get::<_, u64>(0))?
                            < 64,
                        "full"
                    );
                    tx.execute(
                        "INSERT INTO service_sessions VALUES(?,?)",
                        (session, serde_json::to_vec(&i.registration)?),
                    )?;
                }
                tx.execute(
                    "INSERT INTO service_ops(session,id,principal) VALUES(?,?,?)",
                    (session, &i.id, serde_json::to_vec(&i.caller)?),
                )?;
                save(tx)
            });
        }
        let binds = link
            .as_ref()
            .filter(|(id, _)| *id != command(&reg.creation))
            .map(|(id, effect)| (effect.as_str(), id.as_str()))
            .into_iter()
            .collect::<Vec<_>>();
        self.service.db.commit_for(turn,&binds,|tx|{
            save(tx)?;
            let Some(pos)=&self.event else{return Ok(())};
            transcript::Stream::new(session,&pos.worker)?.advance_accepted(tx,&pos.event,pos.sequence)?;
            let updated=tx.execute("UPDATE service_cursor SET seq=?1,active=CASE WHEN ?2 THEN NULL ELSE active END WHERE session=?3 AND seq=?4",
                (pos.sequence,pos.ended.is_some(),session,pos.sequence-1))?;
            ensure!(updated==1,"stale worker position");
            if let Some(id)=&pos.ended {
                tx.execute("INSERT INTO service_end VALUES(?,?,?,?)",(id,session,&pos.worker,pos.event.sequence()))?;
            }
            Ok(())
        })
    }
}

impl Joined {
    /// One input per call. No automatic resend or replay of a failed Pack call.
    pub async fn step(&self, session: &str, now: u64) -> Result<a::Commit> {
        self.run_input(session, now, None, None).await
    }
    pub(super) async fn run_input(
        &self,
        session: &str,
        now: u64,
        event: Option<events::Position>,
        intake: Option<Intake>,
    ) -> Result<a::Commit> {
        let registration = intake
            .as_ref()
            .map(|i| i.registration.clone())
            .map_or_else(|| self.registration(session), Ok)?;
        let _provider = self.provider(&registration)?;
        let host = Host {
            service: self.clone(),
            session: session.into(),
            now,
            revision: 0,
            input: String::new(),
            pin: self.catalog.pin("session")?,
            event,
            intake,
        };
        self.catalog
            .run(
                "session",
                "session",
                &key(session),
                Priority::Foreground,
                host,
            )
            .await
    }

    pub(super) fn registration(&self, session: &str) -> Result<Registration> {
        self.register()?.remove(session).context("missing session")
    }
}
