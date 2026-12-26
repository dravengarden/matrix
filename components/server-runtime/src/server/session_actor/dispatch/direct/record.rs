//! A send is a permanent witness, including after a return and another move.
//! An uncertain row has no programmatic transition back to sendable.
use super::super::{
    ACCOUNT_REFUSED, EffectOutcome, FROM_SEQ, LocalCas, NoticeState, PASSES, inbox, not_applied,
};
use super::{
    Command, Connection, CoreTables, EffectReply, EffectRequest, Frame, Prompt, Stage, binding,
    rows,
};
use anyhow::{Context as _, Result, ensure};
use serde_json::{Value, json};

pub(super) struct Sends;
impl CoreTables for Sends {
    const NAME: &'static str = "delivery";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_delivery_sends(
            effect TEXT PRIMARY KEY,
            session TEXT NOT NULL,
            owner INTEGER NOT NULL,
            epoch INTEGER NOT NULL,
            item TEXT NOT NULL,
            cmid TEXT,
            part INTEGER NOT NULL,
            revision INTEGER NOT NULL,
            worker TEXT NOT NULL,
            outcome TEXT NOT NULL CHECK(outcome IN ('unknown','refused','delivered')),
            from_seq INTEGER,
            CHECK((outcome='delivered')=(from_seq IS NOT NULL)),
            UNIQUE(session,owner,epoch)
        ) STRICT;
        CREATE UNIQUE INDEX core_delivery_item ON core_delivery_sends(session,item)
            WHERE outcome!='refused';
        CREATE UNIQUE INDEX core_delivery_message ON core_delivery_sends(session,cmid)
            WHERE outcome!='refused' AND cmid IS NOT NULL;
    "];
}

pub(super) struct Flight {
    pub request: EffectRequest,
    pub prompt: Prompt,
    pub command: Command,
}

pub(super) enum Prepared {
    Known(EffectReply),
    New(Box<Frame>),
}

pub(super) fn reply(seq: Option<u64>) -> EffectReply {
    match seq {
        Some(seq) => EffectReply {
            outcome: EffectOutcome::Applied,
            actual_minor: 0,
            result: json!({FROM_SEQ:seq}),
        },
        None => not_applied(
            json!({ "reason":"direct admission refused", PASSES:true, ACCOUNT_REFUSED:true }),
        ),
    }
}

impl Flight {
    pub fn prepare(&self, db: &Connection, cas: &LocalCas) -> Result<Prepared> {
        let p = &self.prompt;
        let mut previous = db.prepare(
            "SELECT outcome,from_seq FROM core_delivery_sends
             WHERE effect=? AND session=? AND owner=? AND epoch=? AND item=? AND cmid IS ?",
        )?;
        let mut found = previous.query((
            &self.command.effect,
            &p.session,
            p.generation,
            p.epoch,
            &p.item,
            &p.cmid,
        ))?;
        if let Some(row) = found.next()? {
            let outcome: String = row.get(0)?;
            ensure!(outcome != "unknown", "only a person may resolve this send");
            return Ok(Prepared::Known(reply(row.get(1)?)));
        }
        self.check(db)?;
        let json = rows::item(db, cas, &p.session, &p.item)?.context("missing prompt body")?;
        Ok(Prepared::New(Box::new(Frame {
            command: self.command.clone(),
            body: serde_json::from_str(&json)?,
            cmid: p.cmid.clone(),
            requested: p.requested,
            origin: p.origin.clone(),
            by: p.by.clone(),
        })))
    }

    pub fn check(&self, db: &Connection) -> Result<()> {
        let p = &self.prompt;
        let target = &self.command.target;
        binding::check(db, &p.session, target.part)?;
        ensure!(
            rows::generation(db, &p.session)? == Some(p.generation),
            "session changed owner"
        );
        let mut workers = binding::workers(db, &p.session)?;
        // Observing a connection here can never install or replace a worker.
        let seen = workers.connected(&target.worker, false);
        ensure!(
            seen.takes_prompts() && workers.current() == Some(target.worker.as_str()),
            "worker is not current"
        );
        let (stored, _) = binding::read(db, &p.session)?.context("missing binding")?;
        ensure!(stored.revision == target.revision, "worker binding changed");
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
            sent.stage == Stage::Leaving
                && sent.epoch == p.epoch
                && sent.item.id == p.item
                && sent.item.cmid == p.cmid
                && !sent.cancelled
                && !sent.over
                && sent.requested == p.requested,
            "prompt no longer leaving"
        );
        ensure!(
            (!state.is_paused() || (sent.requested && p.by.is_owner()))
                && state.delivery_hold.is_none()
                && !state.moving
                && !state.fork_staging
                && state.clear.is_none()
                && state.reserved_by.is_none()
                && !state.stop_asked
                && state.unresolved.is_none()
                && !state.trash.moving
                && !state.trash.closing
                && state.trash.trashed.is_none(),
            "session held"
        );
        if let Some(id) = p
            .cmid
            .as_deref()
            .filter(|id| crate::agent_model::is_reserved_call_notice_cmid(id))
        {
            let notice = inbox::notice(db, &p.session, id)?.context("no notice")?;
            ensure!(
                notice.state == NoticeState::Sending && !notice.untold,
                "notice taken back"
            );
        }
        Ok(())
    }

    pub fn insert(&self, tx: &Connection) -> Result<()> {
        let p = &self.prompt;
        let t = &self.command.target;
        tx.execute(
            "INSERT INTO core_delivery_sends VALUES(?,?,?,?,?,?,?,?,?,'unknown',NULL)",
            (
                &self.command.effect,
                &p.session,
                p.generation,
                p.epoch,
                &p.item,
                &p.cmid,
                t.part,
                t.revision,
                &t.worker,
            ),
        )?;
        Ok(())
    }

    pub fn settle(&self, tx: &Connection, seq: Option<u64>) -> Result<()> {
        let t = &self.command.target;
        let outcome = if seq.is_some() {
            "delivered"
        } else {
            "refused"
        };
        ensure!(
            tx.execute(
                "UPDATE core_delivery_sends SET outcome=?,from_seq=?
            WHERE effect=? AND part=? AND revision=? AND worker=? AND outcome='unknown'",
                (
                    outcome,
                    seq,
                    &self.command.effect,
                    t.part,
                    t.revision,
                    &t.worker
                )
            )? == 1,
            "send already settled"
        );
        Ok(())
    }
}
