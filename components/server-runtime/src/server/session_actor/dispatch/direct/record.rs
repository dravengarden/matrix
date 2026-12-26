//! A send is a permanent witness, including after a return and another move.
//! An uncertain row has no programmatic transition back to sendable.
use super::super::{EffectOutcome, LocalCas, NoticeState, inbox};
use super::{Connection, EffectReply, EffectRequest, Expected, Prompt, Stage, Text, binding, rows};
use crate::remote_runtime::handoff::ID_PREFIX;
use crate::session_binding::workers::Fit;
use anyhow::{Context as _, Result, ensure};
use serde_json::Value;

pub(super) struct Flight {
    pub request: EffectRequest,
    pub prompt: Prompt,
    pub expected: Expected,
    pub command_id: String,
}

pub(super) enum Prepared {
    Known(EffectReply),
    New(Box<Flight>, Text),
}

impl Flight {
    pub fn load(
        db: &Connection,
        cas: &LocalCas,
        request: EffectRequest,
        prompt: Prompt,
    ) -> Result<Prepared> {
        let p = &prompt;
        let mut previous = db.prepare(
            "SELECT outcome,result,part FROM core_delivery_sends
             WHERE effect=? AND session=? AND owner=? AND epoch=? AND item=? AND cmid IS ?",
        )?;
        let mut found = previous.query((
            &request.effect_id,
            &p.session,
            p.generation,
            p.epoch,
            &p.item,
            &p.cmid,
        ))?;
        if let Some(row) = found.next()? {
            check_owner(db, p, row.get(2)?)?;
            let outcome: String = row.get(0)?;
            ensure!(outcome != "unknown", "only a person may resolve this send");
            let result: String = row.get(1)?;
            return Ok(Prepared::Known(EffectReply {
                outcome: if outcome == "delivered" {
                    EffectOutcome::Applied
                } else {
                    EffectOutcome::NotApplied
                },
                actual_minor: 0,
                result: serde_json::from_str(&result)?,
            }));
        }
        let part = binding::part(db, &p.session)?;
        let (stored, _) = binding::read(db, &p.session)?.context("no binding")?;
        let workers = binding::workers(db, &p.session)?;
        let expected = Expected {
            session: p.session.clone(),
            owner: p.generation,
            part: part.generation,
            binding: stored.revision,
            worker: workers.current().unwrap_or_default().to_owned(),
            prompt: p.epoch,
        };
        let command_id = format!("{ID_PREFIX}{}", request.effect_id);
        let flight = Self {
            request,
            prompt,
            expected,
            command_id,
        };
        if let Some(reason) = flight.before_mark(db)? {
            return Ok(Prepared::Known(super::unstarted(reason)));
        }
        let p = &flight.prompt;
        let body = rows::item(db, cas, &p.session, &p.item)?.context("missing prompt body")?;
        Ok(Prepared::New(
            Box::new(flight),
            serde_json::from_str(&body)?,
        ))
    }

    /// Only a verified, still-leaving effect can be returned as unstarted.
    fn check(&self, db: &Connection) -> Result<Option<&'static str>> {
        let p = &self.prompt;
        let target = &self.expected;
        check_owner(db, p, target.part)?;
        let mut workers = binding::workers(db, &p.session)?;
        // Observing a connection here can never install or replace a worker.
        let current = workers.current() == Some(target.worker.as_str())
            && workers
                .connected(&target.worker, Fit::Untold)
                .takes_prompts();
        let (stored, _) = binding::read(db, &p.session)?.context("missing binding")?;
        ensure!(stored.revision == target.binding, "worker binding changed");
        let r = &self.request;
        let (payload,state): (Vec<u8>,Vec<u8>) = db.query_row(
            "SELECT e.payload,a.state FROM effects e JOIN log l USING(receipt)
             JOIN actors a ON a.actor=l.actor JOIN core_session_prompts p ON p.effect_id=e.effect_id
             WHERE e.effect_id=? AND e.class=3 AND e.attempt_generation=? AND e.execution='Running'
             AND e.sent_generation=e.attempt_generation AND e.may_have_sent=1 AND e.charged IS NULL
             AND a.actor=? AND a.owner_scope=? AND NOT EXISTS(SELECT 1 FROM deleted d WHERE d.actor=a.actor)
             AND p.session_id=? AND p.generation=? AND p.epoch=? AND p.item_id=? AND p.cmid IS ?
             AND p.origin=? AND p.sender=? AND p.stage='leaving'",
            (&r.effect_id,r.attempt_generation,&r.actor,&r.owner_scope,&p.session,p.generation,p.epoch,
                &p.item,&p.cmid,serde_json::to_string(&p.origin)?,serde_json::to_string(&p.by)?),
            |row| Ok((row.get(0)?,row.get(1)?)))?;
        ensure!(
            serde_json::from_slice::<Value>(&payload)? == r.payload,
            "different effect"
        );
        let mut envelope: Value = serde_json::from_slice(&state)?;
        let state = super::super::super::load(envelope.get_mut("state").map(Value::take))?;
        let sent = state.sent.as_ref().context("no prompt leaving")?;
        ensure!(
            sent.epoch == p.epoch
                && sent.item.id == p.item
                && sent.item.cmid == p.cmid
                && sent.requested == p.requested,
            "different prompt"
        );
        // The SQL row above says leaving. Contradictory delivery evidence
        // cannot authorize a return to the queue.
        ensure!(sent.stage == Stage::Leaving, "conflicting prompt stages");
        if sent.cancelled || sent.over {
            return Ok(Some("prompt no longer leaving"));
        }
        if !current {
            return Ok(Some("worker is not current"));
        }
        if state.is_paused() && !(sent.requested && p.by.is_owner()) {
            return Ok(Some("session paused"));
        }
        if state.delivery_hold.is_some()
            || state.moving
            || state.fork_staging
            || state.clear.is_some()
            || state.reserved_by.is_some()
            || state.stop_asked
            || state.unresolved.is_some()
            || state.trash.moving
            || state.trash.closing
            || state.trash.trashed.is_some()
        {
            return Ok(Some("session held"));
        }
        if let Some(id) = p
            .cmid
            .as_deref()
            .filter(|id| crate::agent_model::is_reserved_call_notice_cmid(id))
        {
            let notice = inbox::notice(db, &p.session, id)?.context("no notice")?;
            if notice.state != NoticeState::Sending || notice.untold {
                return Ok(Some("notice taken back"));
            }
        }
        Ok(None)
    }

    pub fn before_mark(&self, db: &Connection) -> Result<Option<&'static str>> {
        let p = &self.prompt;
        ensure!(
            super::Sends::available(
                db,
                &p.session,
                &p.item,
                p.cmid.as_deref(),
                &self.request.effect_id,
                p.requested && p.by.is_owner()
            )?,
            "session has an unresolved send or this prompt already left"
        );
        self.check(db)
    }

    pub fn insert(&self, tx: &Connection) -> Result<()> {
        let p = &self.prompt;
        let t = &self.expected;
        tx.execute(
            "INSERT INTO core_delivery_sends VALUES(?,?,?,?,?,?,?,?,?,?,'unknown',NULL)",
            (
                &self.request.effect_id,
                &self.command_id,
                &p.session,
                p.generation,
                p.epoch,
                &p.item,
                &p.cmid,
                t.part,
                t.binding,
                &t.worker,
            ),
        )?;
        Ok(())
    }

    pub fn pending(&self, db: &Connection) -> Result<()> {
        if let Some(reason) = self.check(db)? {
            anyhow::bail!(reason);
        }
        let t = &self.expected;
        let pending: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM core_delivery_sends WHERE effect=? AND command_id=?
             AND part=? AND revision=? AND worker=? AND outcome='unknown')",
            (
                &self.request.effect_id,
                &self.command_id,
                t.part,
                t.binding,
                &t.worker,
            ),
            |r| r.get(0),
        )?;
        ensure!(pending, "direct command no longer pending");
        Ok(())
    }

    /// A Stop committed between the last read and the write belongs only
    /// to this prompt. It does not change the outcome of its delivery.
    pub fn stopped(&self, db: &Connection) -> Result<bool> {
        check_owner(db, &self.prompt, self.expected.part)?;
        let bytes: Vec<u8> = db.query_row(
            "SELECT state FROM actors WHERE actor=? AND owner_scope=?",
            (&self.request.actor, &self.request.owner_scope),
            |row| row.get(0),
        )?;
        let mut envelope: Value = serde_json::from_slice(&bytes)?;
        let state = super::super::super::load(envelope.get_mut("state").map(Value::take))?;
        Ok(state.sent.is_some_and(|sent| {
            sent.epoch == self.prompt.epoch
                && sent.item.id == self.prompt.item
                && sent.item.cmid == self.prompt.cmid
                && !sent.over
                && (state.stop_asked || sent.cancelled)
        }))
    }

    pub fn settle(&self, tx: &Connection, reply: &EffectReply) -> Result<()> {
        check_owner(tx, &self.prompt, self.expected.part)?;
        let outcome = match reply.outcome {
            EffectOutcome::Applied => "delivered",
            EffectOutcome::NotApplied => "refused",
            _ => anyhow::bail!("uncertain outcome"),
        };
        ensure!(tx.execute("UPDATE core_delivery_sends SET outcome=?,result=? WHERE command_id=? AND effect=? AND outcome='unknown'",
            (outcome,serde_json::to_string(&reply.result)?,&self.command_id,&self.request.effect_id))?==1,"send already settled");
        Ok(())
    }
}

fn check_owner(db: &Connection, p: &Prompt, part: u64) -> Result<()> {
    binding::check(db, &p.session, part)?;
    ensure!(
        rows::generation(db, &p.session)? == Some(p.generation),
        "session changed owner"
    );
    Ok(())
}
