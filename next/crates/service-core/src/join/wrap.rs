//! Optional, payload-free steering for a worker that cannot accept native
//! steering. Only a committed front prompt may cause a hint. The queue owns
//! the text. A lost hint is never retried, nor described as injected.
use super::*;
use machine_link::View;
use rusqlite::{OptionalExtension, Transaction};

pub(super) const CHANGED: &str =
    "not accepted: The active turn changed. Review this message before sending.";

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch("CREATE TABLE IF NOT EXISTS service_wrap_live(session TEXT PRIMARY KEY,scope TEXT NOT NULL,worker TEXT NOT NULL,turn TEXT NOT NULL) STRICT;
      CREATE TABLE IF NOT EXISTS service_wrap_pending(effect TEXT PRIMARY KEY,session TEXT NOT NULL,revision INTEGER NOT NULL) STRICT;
      DELETE FROM service_wrap_live; DELETE FROM service_wrap_pending;")?;
    Ok(())
}

pub(super) fn offline(tx: &Transaction<'_>, scope: Option<&str>) -> Result<()> {
    tx.execute("DELETE FROM service_wrap_pending WHERE effect IN (SELECT effect FROM service_steers WHERE scope=?)",[scope])?;
    tx.execute("DELETE FROM service_wrap_live WHERE scope=?", [scope])?;
    Ok(())
}

pub(super) fn observe(tx: &Transaction<'_>, v: &View) -> Result<()> {
    let s = &v.binding.launch.session_id;
    tx.execute("DELETE FROM service_wrap_live WHERE session=?", [s])?;
    if v.wrap_turn.as_deref() == v.turn()
        && v.ready.is_some()
        && !v.held
        && !v.crashed
        && !v.unreachable
        && !v.worker_fault
        && !v.uncertain_effect
        && !v.exited
        && let (Some(worker), Some(turn)) = (&v.binding.worker, v.turn())
    {
        tx.execute(
            "INSERT INTO service_wrap_live VALUES(?,?,?,?)",
            (s, &v.binding.account, worker, turn),
        )?;
    }
    Ok(())
}

fn current(tx: &Transaction<'_>, s: &str) -> Result<Option<(DeliveryTarget, u64)>> {
    if manage::resting(tx, s)?
        || pausing::mark(tx, s)?.is_some()
        || modes::changed(tx, s)?
        || machine::pending_review(tx, s)?.is_some()
    {
        return Ok(None);
    }
    Ok(tx.query_row("SELECT w.worker,w.turn,r.epoch FROM service_wrap_live w JOIN service_runs r USING(session,worker) JOIN service_cursor c USING(session)
    WHERE w.session=? AND r.exited=0 AND c.active=w.turn AND NOT EXISTS (SELECT 1 FROM service_ends e WHERE e.session=r.session AND e.epoch=r.epoch)",[s],
    |r|Ok((DeliveryTarget{worker_epoch:r.get(0)?,turn_id:r.get(1)?},r.get(2)?))).optional()?)
}

/// The check before this command waited for its place. A Stop and the end of its
/// turn can come in between, so the same is asked once more inside the write:
/// the text stays where it is and never starts a turn after that Stop.
pub(super) fn still_runs(tx: &Transaction<'_>, s: &str, target: &DeliveryTarget) -> Result<()> {
    ensure!(
        current(tx, s)?.is_some_and(|(now, _)| now == *target),
        CHANGED
    );
    Ok(())
}

fn author(tx: &Transaction<'_>, s: &str, prompt: &str) -> Result<Option<Principal>> {
    let found: Option<Vec<u8>> = tx
        .query_row(
            "SELECT principal FROM service_ops WHERE session=? AND id=?",
            (s, command(prompt)),
            |r| r.get(0),
        )
        .optional()?;
    Ok(found.map(|by| serde_json::from_slice(&by)).transpose()?)
}

pub(super) fn valid(tx: &Transaction<'_>, s: &str, id: &str) -> Result<bool> {
    let Some((t, e)) = current(tx, s)? else {
        return Ok(false);
    };
    Ok(tx.query_row("SELECT EXISTS(SELECT 1 FROM service_wrap_pending p JOIN service_steers a USING(effect,session)
        WHERE session=? AND effect=? AND worker=? AND turn=? AND epoch=? AND stopped=0 AND state='waiting'
        AND revision=(SELECT max(revision) FROM log WHERE actor=?))",(s,id,t.worker_epoch,t.turn_id,e,key(s)),|r|r.get(0))?)
}

pub(super) fn claim(
    tx: &Transaction<'_>,
    a: &a::Attempt,
    worker: &str,
    turn: &str,
    v: &View,
) -> Result<()> {
    ensure!(
        v.turn() == Some(turn)
            && v.binding.worker.as_deref() == Some(worker)
            && valid(tx, &a.session, &a.attempt_id)?,
        machine::Changed("wrap changed")
    );
    ensure!(tx.execute("UPDATE service_steers SET state='sending' WHERE effect=? AND state='waiting' AND worker=? AND turn=? AND epoch=? AND operation GLOB 'wrap/*'",
        (&a.attempt_id,worker,turn,a.epoch))?==1,machine::Changed("wrap changed"));
    tx.execute(
        "DELETE FROM service_wrap_pending WHERE effect=?",
        [&a.attempt_id],
    )?;
    Ok(())
}

impl Joined {
    pub(super) fn wrap_target(
        &self,
        s: &str,
        reg: &Registration,
    ) -> Result<Option<DeliveryTarget>> {
        if !self.offers.delivery_steer
            || !self.offers.send_first
            || self.provider_kinds.get(&reg.digest) != Some(&ProviderKind::Antigravity)
            || !self.steer_allowed(s, reg)?
        {
            return Ok(None);
        }
        self.db
            .read_with(|tx| Ok(current(tx, s)?.map(|(target, _)| target)))
    }

    /// A text which waits already goes first only in a queue that runs, and a
    /// queued one only if a person wrote it.
    pub(super) fn wraps_waiting(&self, s: &str, queued: Option<&Id>) -> Result<()> {
        ensure!(
            self.latest(s)?.1["paused_by_stop"] != true,
            "not accepted: Queue is paused"
        );
        let Some(prompt) = queued else { return Ok(()) };
        let by = self.db.read_with(|tx| author(tx, s, prompt))?;
        ensure!(
            by.is_some_and(|by| by.signed_in()),
            "not accepted: Only your own messages can request wrap-up"
        );
        Ok(())
    }

    pub(super) fn wrap_up(
        &self,
        s: &str,
        prompt: &Id,
        target: &DeliveryTarget,
        reg: &Registration,
    ) -> Result<()> {
        let (revision, state) = self.latest(s)?;
        ensure!(
            state["cursor"]["queue"][0] == *prompt
                && self.wrap_target(s, reg)?.as_ref() == Some(target),
            "front changed"
        );
        let actor = format!("steer:{s}");
        let rev = self
            .db
            .read(&actor, None)?
            .map_or(0, |t| t.expected_rev + 1);
        let effect = format!("steer:{s}:{}", rev + 1);
        let operation = format!("wrap/{}", prompt);
        let input = serde_json::to_string(&Steer {
            tag: SteerTag::Steer,
            consume_source: None,
            session: s.into(),
            operation: prompt.clone(),
            prompt: prompt.clone(),
            target: Some(target.clone()),
            checkpoint: None,
            text: String::new(),
        })?;
        let turn = serde_json::from_value(
            json!({"actor":actor,"expected_rev":rev,"source_pos":rev+1,
            "input_id":command(&operation),"proposal":{"state":"{}","log":[],"messages":[],"timers":[],
            "answer":{"tag":"accepted"},"effects":[{"effect_id":effect,"kind":"steer","class":"never_repeat","payload":input}]}}),
        )?;
        self.db.clone().command_with(turn,&a::Input::Message(a::Message{tag:a::MessageTag::Message,payload:input}),|tx|{
            Self::check_revision(tx,s,revision)?;
            let (now,epoch)=current(tx,s)?.context("turn changed")?;
            ensure!(now==*target,"turn changed");
            let person=author(tx,s,prompt)?.filter(Principal::signed_in).context("person required")?;
            let person=serde_json::to_vec(&person)?;
            tx.execute("INSERT INTO service_steers(session,operation,scope,person,prompt,epoch,worker,turn,effect,text,google,state)
              VALUES(?,?,?,?,?,?,?,?,?,'',1,'waiting')",rusqlite::params![s,operation,self.scope,person,prompt,epoch,target.worker_epoch,target.turn_id,effect])?;
            tx.execute("INSERT INTO service_wrap_pending VALUES(?,?,?)",(&effect,s,revision))?;
            Ok(())
        })?;
        self.wake_dispatch();
        Ok(())
    }
}
