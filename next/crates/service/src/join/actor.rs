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
}

impl TurnHost for Host {
    fn set_aside(&mut self, snapshot: &Snapshot, reason: &str) -> Result<()> {
        let input: a::ActorInput = a::decode(&snapshot.input)?;
        ensure!(
            snapshot.expected_rev == self.revision && self.input == input.input_id,
            "stale failure"
        );
        let mut p = proposal(input.state);
        p.log.push(format!(
            "Pack unavailable: {}",
            reason.chars().take(256).collect::<String>()
        ));
        let turn = a::Turn {
            actor: key(&self.session),
            expected_rev: self.revision,
            input_id: self.input.clone(),
            source_pos: snapshot.source_pos,
            proposal: p,
        };
        ensure!(
            self.service.db.commit(turn)? == a::Commit::Committed,
            "stale failure"
        );
        Ok(())
    }

    fn prepare(&mut self, actor: &str, digest: &str) -> Result<Option<Snapshot>> {
        ensure!(
            actor == key(&self.session) && digest == self.pin.digest(),
            "plugin changed"
        );
        let db = &self.service.db;
        ensure!(!db.needs_review(), "review required");
        let (id, input) = if let Some(pos) = &self.event {
            (
                format!("event:{}", pos.sequence),
                a::Input::WorkerEvent(a::WorkerEvent {
                    tag: a::WorkerEventTag::WorkerEvent,
                    payload: pos.payload.to_string(),
                }),
            )
        } else if let Some(next) = db.next(actor, self.now)? {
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
            self.service.validate_effect(&self.session, &turn)?;
        }
        let Some(pos) = &self.event else {
            return self.service.db.commit(turn);
        };
        let session = &self.session;
        self.service.db.commit_with(turn,|tx|{
            transcript::Stream::new(session,&pos.worker)?.advance(tx,&pos.event)?;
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
        self.run_input(session, now, None).await
    }
    pub(super) async fn run_input(
        &self,
        session: &str,
        now: u64,
        event: Option<events::Position>,
    ) -> Result<a::Commit> {
        let registration = self.registration(session)?;
        let _provider = self.provider(&registration)?;
        let host = Host {
            service: self.clone(),
            session: session.into(),
            now,
            revision: 0,
            input: String::new(),
            pin: self.catalog.pin("session")?,
            event,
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
        self.register()?
            .1
            .remove(session)
            .context("missing session")
    }
}
