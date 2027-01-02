//! Native, single-use writes to a pinned running turn. The admission ACK
//! does not prove that the additional text reached the provider.
use super::*;
use account_authority::{Report, Reported};
use machine_link::{Action, Source, View};
use machine_wire::RuntimeEvent;
use rusqlite::{OptionalExtension, Transaction};

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    wrap::install(tx)?;
    steer_source::install(tx)?;
    tx.execute_batch("CREATE TABLE IF NOT EXISTS service_steers(
        session TEXT NOT NULL,operation TEXT NOT NULL,scope TEXT NOT NULL,person BLOB NOT NULL,
        prompt TEXT NOT NULL,epoch INTEGER NOT NULL,worker TEXT NOT NULL,turn TEXT NOT NULL,
        effect TEXT UNIQUE NOT NULL,text TEXT NOT NULL,google INTEGER NOT NULL,
        stopped INTEGER NOT NULL DEFAULT 0,ended INTEGER, negative INTEGER NOT NULL DEFAULT 0,
        state TEXT NOT NULL CHECK(state IN ('waiting','sending','taken','not_delivered','unclear')),
        PRIMARY KEY(session,operation)) STRICT;
        CREATE UNIQUE INDEX IF NOT EXISTS steer_active ON service_steers(session) WHERE state IN ('waiting','sending');
        CREATE INDEX IF NOT EXISTS steer_history ON service_steers(session,prompt);
        CREATE INDEX IF NOT EXISTS steer_turn ON service_steers(session,turn);
        CREATE TABLE IF NOT EXISTS steer_live(session TEXT PRIMARY KEY,scope TEXT NOT NULL,turn TEXT NOT NULL) STRICT;
        CREATE TABLE IF NOT EXISTS service_checkpoints(effect TEXT PRIMARY KEY) STRICT;
        CREATE TABLE IF NOT EXISTS checkpoint_live(session TEXT PRIMARY KEY) STRICT;
        DELETE FROM checkpoint_live;
        DELETE FROM steer_live;")?;
    offline(tx, None)
}

fn offline(tx: &Transaction<'_>, scope: Option<&str>) -> Result<()> {
    wrap::offline(tx, scope)?;
    tx.execute("DELETE FROM checkpoint_live WHERE session IN (SELECT session FROM steer_live WHERE scope=?)", [scope])?;
    tx.execute("DELETE FROM steer_live WHERE scope=?", [scope])?;
    let mut stmt = tx.prepare(
        "SELECT effect FROM service_steers WHERE state='sending' AND (?1 IS NULL OR scope=?1)",
    )?;
    let ids = stmt
        .query_map([scope], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for id in ids {
        finish(tx, &id, "unclear", false)?;
    }
    Ok(())
}

/// In a copy of a lost service. An addition that nobody sent goes back to the
/// draft or the place in the queue it came from.
pub(super) fn withdraw(tx: &Transaction<'_>) -> Result<()> {
    let waiting = tx
        .prepare("SELECT effect FROM service_steers WHERE state='waiting'")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    for id in waiting {
        tx.execute(
            "UPDATE service_steers SET state='not_delivered' WHERE effect=?",
            [&id],
        )?;
        steer_source::settle(tx, &id)?;
    }
    Ok(())
}

pub(super) fn observe(tx: &Transaction<'_>, v: &View) -> Result<()> {
    wrap::observe(tx, v)?;
    let s = &v.binding.launch.session_id;
    tx.execute("DELETE FROM checkpoint_live WHERE session=?", [s])?;
    if let Some(turn) = v.turn().filter(|t| {
        Some(*t) == v.steer_turn.as_deref()
            && v.ready.is_some()
            && !v.held
            && !v.crashed
            && !v.unreachable
            && !v.worker_fault
            && !v.uncertain_effect
            && !v.exited
    }) {
        tx.execute(
            "INSERT OR REPLACE INTO steer_live VALUES(?,?,?)",
            (s, &v.binding.account, turn),
        )?;
        if v.checkpoint {
            tx.execute("INSERT INTO checkpoint_live VALUES(?)", [s])?;
        }
    } else {
        tx.execute("DELETE FROM steer_live WHERE session=?", [s])?;
    }
    if v.exited || v.crashed || v.unreachable {
        let id: Option<String> = tx
            .query_row(
                "SELECT effect FROM service_steers WHERE session=? AND state='sending'",
                [s],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = id {
            finish(tx, &id, "unclear", false)?;
        }
    }
    Ok(())
}

fn checkpoint_live(tx: &Transaction<'_>, s: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM checkpoint_live WHERE session=?)",
        [s],
        |r| r.get(0),
    )?)
}

// Require both the committed session cursor and current authenticated line.
fn target(tx: &Transaction<'_>, s: &str) -> Result<Option<(String, String, u64, String)>> {
    if modes::changed(tx, s)? {
        return Ok(None);
    }
    Ok(tx.query_row("SELECT substr(o.id,9),l.turn,r.epoch,r.worker FROM steer_live l
        JOIN service_cursor c USING(session) JOIN service_runs r USING(session) JOIN service_ops o USING(session)
        WHERE l.session=? AND c.active=l.turn AND o.attempt=l.turn AND r.exited=0 AND r.worker IS NOT NULL
        AND NOT EXISTS(SELECT 1 FROM service_ends WHERE session=l.session AND epoch=r.epoch)
        AND NOT EXISTS(SELECT 1 FROM link_targets t JOIN attempts a ON t.id=a.attempt_id WHERE a.destination=l.session AND t.turn=l.turn AND t.action=?)",
        (s,serde_json::to_vec(&Action::Cancel)?),|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?)
}

// A single prompt and all its additions must fit on one history page.
// Leave headroom for the last 8192 characters, JSON wrappers and prompt.
fn room(tx: &Transaction<'_>, s: &str, prompt: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT count(*)<128
        AND coalesce(sum(length(cast(json_quote(text) AS BLOB))),0)<1900000
        AND count(*) FILTER (WHERE state IN ('waiting','sending'))=0
        FROM service_steers WHERE session=? AND prompt=?",
        (s, prompt),
        |r| r.get(0),
    )?)
}

impl Joined {
    /// Front-of-queue steering still requires the account's steering switch.
    pub fn with_front_steering(mut self, enabled: bool) -> Self {
        self.offers.delivery_steer = enabled && self.steering;
        self.offers.send_first = enabled;
        self
    }

    pub fn with_queue_control(mut self, enabled: bool) -> Self {
        self.offers.queue_control = enabled;
        self
    }

    pub fn with_steer_source(mut self, enabled: bool, drafts: bool) -> Self {
        self.offers.steer_source = enabled && self.offers.delivery_steer;
        self.offers.drafts = drafts;
        self
    }

    pub fn with_steer(mut self, enabled: bool) -> Self {
        self.steering = enabled;
        self
    }

    pub(super) fn steer_allowed(&self, s: &str, reg: &Registration) -> Result<bool> {
        Ok(!reg.owner.automated()
            && self.steering
            && !self.db.needs_review()
            && self.check_provider(reg).is_ok()
            && self.db.read(&key(s), None)?.is_some_and(|turn| {
                serde_json::from_str::<Value>(&turn.proposal.state).is_ok_and(|v| {
                    v["cursor"]["phase"] == "running" && !v["cursor"]["stop_id"].is_string()
                })
            })
            && matches!(
                self.provider_kinds.get(&reg.digest),
                Some(ProviderKind::Codex | ProviderKind::Antigravity)
            )
            && matches!((self.gate)(s), StartGate::Open)
            && self.login_block(s, reg)?.is_none()
            && !self.blocked(s)?
            && self.pending_end(s)?.is_none())
    }

    pub(super) fn steer_target(&self, s: &str, reg: &Registration) -> Result<Option<SteerTarget>> {
        if !self.steer_allowed(s, reg)? {
            return Ok(None);
        }
        self.db.read_with(|tx| {
            let Some((prompt, turn_id, _, worker_epoch)) = target(tx, s)? else {
                return Ok(None);
            };
            Ok(room(tx, s, &prompt)?.then_some(SteerTarget {
                prompt,
                checkpoint: (self.offers.checkpoint && checkpoint_live(tx, s)?).then_some(true),
                target: self.offers.delivery_steer.then_some(DeliveryTarget {
                    turn_id,
                    worker_epoch,
                }),
            }))
        })
    }

    pub(super) fn steer(&self, owner: &Principal, q: &Steer) -> Result<Response> {
        self.steer_with(owner, q, None)
    }

    pub(super) fn steer_by(&self, effect: &str) -> Result<account_authority::By> {
        let who: Vec<u8> = self.db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT person FROM service_steers WHERE effect=?",
                [effect],
                |r| r.get(0),
            )?)
        })?;
        Ok(serde_json::from_slice::<Principal>(&who)?.by())
    }

    /// With an order it is the message of another session.
    pub(super) fn steer_with(
        &self,
        owner: &Principal,
        q: &Steer,
        order: Option<&control::Order>,
    ) -> Result<Response> {
        ensure!(owner.signed_in() || order.is_some(), "person required");
        let s = &q.session;
        let person = serde_json::to_vec(owner)?;
        let receipt = Response::Accepted(Accepted {
            tag: AcceptedTag::Accepted,
            stopping: None,
            session: s.clone(),
            operation: q.operation.clone(),
            start: None,
        });
        if let Some(same)=self.db.read_with(|tx| Ok(tx.query_row(
            "SELECT person=? AND prompt=? AND text=? AND (?4 IS NULL OR (worker=?4 AND turn=?5)) AND EXISTS(SELECT 1 FROM service_checkpoints c WHERE c.effect=service_steers.effect)=?8 FROM service_steers WHERE session=?6 AND operation=?7",
            (&person,&q.prompt,&q.text,q.target.as_ref().map(|t| &t.worker_epoch),q.target.as_ref().map(|t| &t.turn_id),s,&q.operation,q.checkpoint==Some(true)),|r|r.get::<_,bool>(0)).optional()?))?{
            ensure!(same && self.db.read_with(|tx|steer_source::matches(tx,q))?,"operation conflict");return Ok(receipt)
        }
        self.db.read_with(|tx| shelved::open(tx, s))?;
        let reg = self.registration(s)?;
        self.check_text(&reg, &q.text)?;
        ensure!(
            !q.text.trim_start().starts_with('/')
                && self
                    .steer_target(s, &reg)?
                    .is_some_and(|t| t.prompt == q.prompt),
            "not accepted: Steer is unavailable for this turn or text."
        );
        let google = self.provider_kinds.get(&reg.digest) == Some(&ProviderKind::Antigravity);
        let actor = format!("steer:{s}");
        let rev = self
            .db
            .read(&actor, None)?
            .map_or(0, |t| t.expected_rev + 1);
        let effect = format!("steer:{s}:{}", rev + 1);
        let input = serde_json::to_string(q)?;
        let turn = serde_json::from_value(
            json!({"actor":actor,"expected_rev":rev,"source_pos":rev+1,
            "input_id":command(&q.operation),"proposal":{"state":"{}","log":[],"messages":[],"timers":[],
            "answer":{"tag":"accepted"},"effects":[{"effect_id":effect,"kind":"steer","class":"never_repeat","payload":input}]}}),
        )?;
        let removal = self.prepare_source(owner, q)?;
        let message = a::Input::Message(a::Message {
            tag: a::MessageTag::Message,
            payload: input,
        });
        let save = |tx: &Transaction<'_>| {
            shelved::open(tx, s)?;
            steer_source::take(tx, q)?;
            let (prompt, turn, epoch, worker) =
                target(tx, s)?.context("not accepted: the turn changed")?;
            if q.checkpoint == Some(true) {
                ensure!(
                    q.target.is_some() && self.offers.checkpoint && checkpoint_live(tx, s)?,
                    "not accepted: checkpoint unavailable"
                );
                tx.execute("INSERT INTO service_checkpoints VALUES(?)", [&effect])?;
            }
            if let Some(named) = &q.target {
                ensure!(
                    self.offers.delivery_steer
                        && named.turn_id == turn
                        && named.worker_epoch == worker,
                    "not accepted: turn unavailable"
                );
            }
            ensure!(
                prompt == q.prompt && machine::pending_review(tx, s)?.is_none(),
                "not accepted: the turn changed"
            );
            ensure!(
                room(tx, s, &prompt)?,
                "not accepted: Steer is unavailable for this turn or text."
            );
            ensure!(
                !tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM service_ops WHERE session=? AND id=?)",
                    (s, command(&q.operation)),
                    |r| r.get::<_, bool>(0)
                )?,
                "operation conflict"
            );
            tx.execute(
                "INSERT INTO service_reviews VALUES(?,?,?,?)",
                (
                    s,
                    &q.operation,
                    &effect,
                    receipt::Control::Steer.encode(owner)?,
                ),
            )?;
            delivery::bind(tx, s, &q.operation, &delivery::digest(q)?, owner)?;
            if let Some(order) = order {
                order.save(tx, self, s, &q.operation, (self.now)())?;
            }
            tx.execute("INSERT INTO service_steers(session,operation,scope,person,prompt,epoch,worker,turn,effect,text,google,state)
               VALUES(?,?,?,?,?,?,?,?,?,?,?,'waiting')",rusqlite::params![s,q.operation,self.scope,person,prompt,epoch,worker,turn,effect,q.text,google])?;
            Ok(())
        };
        let result = if let Some((edit, body)) = removal {
            self.db
                .clone()
                .command_pair_with((turn, &message), (edit, &body), save)?
        } else {
            self.db.clone().command_with(turn, &message, save)?
        };
        ensure!(result == a::Commit::Committed, "concurrent operation");
        self.changed(s);
        self.wake_dispatch();
        Ok(receipt)
    }

    pub(super) fn steer_prompt(&self, s: &str, op: &str) -> Result<Option<String>> {
        self.db.read_with(|tx| {
            Ok(tx
                .query_row(
                    "SELECT prompt FROM service_steers WHERE session=? AND operation=?",
                    (s, op),
                    |r| r.get(0),
                )
                .optional()?)
        })
    }
    pub(super) fn steers(&self, s: &str, prompt: &str) -> Result<Option<Vec<SteerView>>> {
        self.db.read_with(|tx|{
            let mut stmt=tx.prepare("SELECT operation,text,state,person FROM service_steers WHERE session=? AND prompt=? AND operation NOT GLOB 'wrap/*' ORDER BY rowid")?;
            let mut items=vec![];
            let mut rows=stmt.query((s,prompt))?;
            while let Some(r)=rows.next()?{
                let from_session=match serde_json::from_slice(&r.get::<_,Vec<u8>>(3)?)? {
                    Principal::Agent(from)=>Some(from),
                    _=>None,
                };
                items.push(SteerView{operation:r.get(0)?,text:r.get(1)?,state:serde_json::from_value(Value::String(r.get(2)?))?,reason:None,from_session});
            }
            Ok((!items.is_empty()).then_some(items))
        })
    }

    pub(super) fn pending_steer(&self, id: &str) -> Result<Option<(a::AttemptRef, Action)>> {
        self.db.read_with(|tx|Ok(tx.query_row("SELECT session,epoch,worker,turn,text,operation GLOB 'wrap/*',EXISTS(SELECT 1 FROM service_checkpoints WHERE effect=?1) FROM service_steers WHERE effect=?1 AND scope=?2 AND state='waiting'",
            (id,&self.scope),|r| Ok((a::AttemptRef{session:r.get(0)?,epoch:r.get(1)?,attempt_id:id.into()},if r.get::<_,bool>(5)? {Action::Wrap{worker:r.get(2)?,turn:r.get(3)?}}else{Action::Steer{checkpoint:r.get(6)?,worker:r.get(2)?,turn:r.get(3)?,text:r.get(4)?}}))).optional()?))
    }

    pub(super) fn steer_offline(&self) -> Result<()> {
        if !self.db.needs_review() {
            self.db.write_with(|tx| offline(tx, Some(&self.scope)))?;
        }
        Ok(())
    }
}

pub(super) fn claim(tx: &Transaction<'_>, request: &machine_link::Request, v: &View) -> Result<()> {
    let a = &request.attempt;
    if let Action::Wrap { worker, turn } = &request.action {
        wrap::claim(tx, a, worker, turn, v)?;
    } else if let Action::Steer {
        worker,
        turn,
        text,
        checkpoint,
    } = &request.action
    {
        ensure!(
            fits(tx, a, worker, turn, *checkpoint, v)?,
            machine::Changed("turn changed")
        );
        ensure!(tx.execute("UPDATE service_steers SET state='sending' WHERE effect=? AND state='waiting' AND worker=? AND turn=? AND text=?",
            (&a.attempt_id,worker,turn,text))?==1,machine::Changed("steer changed"));
    } else if request.action == Action::Cancel
        && let Some(turn) = v.turn()
    {
        stop(tx, &a.session, turn)?;
    }
    Ok(())
}

/// The worker still runs this turn, and no End was accepted for it.
fn fits(
    tx: &Transaction<'_>,
    a: &a::Attempt,
    worker: &str,
    turn: &str,
    checkpoint: bool,
    v: &View,
) -> Result<bool> {
    Ok((!checkpoint || checkpoint_live(tx, &a.session)?)
        && target(tx, &a.session)?
            .is_some_and(|(_, t, e, w)| t == turn && e == a.epoch && w == worker)
        && v.turn() == Some(turn)
        && v.binding.worker.as_deref() == Some(worker))
}

/// Claimed text for a turn may still leave. An accepted Stop counts from its
/// commit, before its own command is claimed.
pub(super) fn stands(
    tx: &Transaction<'_>,
    request: &machine_link::Request,
    v: &View,
) -> Result<bool> {
    let Action::Steer {
        worker,
        turn,
        checkpoint,
        ..
    } = &request.action
    else {
        return Ok(true);
    };
    let a = &request.attempt;
    Ok(fits(tx, a, worker, turn, *checkpoint, v)?
        && !machine::stopped(tx, &a.session, turn)?
        && tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM service_steers
             WHERE effect=? AND state='sending' AND stopped=0)",
            [&a.attempt_id],
            |r| r.get(0),
        )?)
}

fn stop(tx: &Transaction<'_>, s: &str, turn: &str) -> Result<()> {
    tx.execute("UPDATE service_steers SET stopped=1,state=CASE WHEN google AND negative THEN 'unclear' ELSE state END WHERE session=? AND turn=?",(s,turn))?;
    Ok(())
}

pub(super) fn refused(tx: &Transaction<'_>, id: &str) -> Result<()> {
    if tx.execute("UPDATE service_steers SET state='not_delivered' WHERE effect=? AND state IN ('sending','unclear')",[id])? == 1 {
        steer_source::settle(tx,id)?;
    }
    Ok(())
}

// Queue the account report once, in the same transaction as the observation.
// A late answer changes the display only. It cannot release another attempt.
fn finish(tx: &Transaction<'_>, id: &str, state: &str, negative: bool) -> Result<()> {
    let row=tx.query_row("SELECT s.scope,s.session,a.number,s.state FROM service_steers s JOIN attempts a ON a.attempt_id=s.effect
        WHERE s.effect=? AND s.state IN ('sending','unclear')",[id],|r|Ok((r.get::<_,String>(0)?,r.get(1)?,r.get(2)?,r.get::<_,String>(3)?))).optional()?;
    let Some((scope, session, number, prior)) = row else {
        return Ok(());
    };
    // A later cancellation can invalidate an Antigravity negative.
    // Never release a reserved source on this provisional evidence.
    let actual: String = tx.query_row(
        "UPDATE service_steers SET state=CASE WHEN google AND ?1 AND
            (stopped OR EXISTS (SELECT 1 FROM steer_reservations r
                WHERE r.session=service_steers.session AND r.operation=service_steers.operation))
            THEN 'unclear' ELSE ?2 END, negative=?1 WHERE effect=?3 RETURNING state",
        (negative, state, id),
        |r| r.get(0),
    )?;
    steer_source::settle(tx, id)?;
    if prior == "sending" {
        let what = match actual.as_str() {
            "unclear" if tx.query_row("SELECT operation GLOB 'wrap/*' AND ended IS NOT NULL FROM service_steers WHERE effect=?",[id],|r|r.get::<_,bool>(0))? => Reported::Ended,
            "taken" => Reported::Began,
            "not_delivered" => Reported::NotWritten,
            _ => Reported::Unclear,
        };
        machine::queue(
            tx,
            Some((
                scope,
                Report {
                    session,
                    id: id.into(),
                    number,
                    what,
                },
            )),
        )?;
    }
    Ok(())
}

fn answer(event: Option<&RuntimeEvent>) -> Option<(&str, &'static str, bool)> {
    Some(match event {
        Some(RuntimeEvent::Update { update, .. })
            if update["sessionUpdate"] == "cowboy_steering_result" =>
        {
            let id = update["cmid"].as_str()?;
            match update["outcome"].as_str() {
                Some("injected") => (id, "taken", false),
                Some("unsupported") => (id, "not_delivered", false),
                Some("not_delivered") => (id, "not_delivered", true),
                _ => (id, "unclear", false),
            }
        }
        Some(RuntimeEvent::CommandRejected { command_id, .. }) => {
            (command_id.as_str(), "not_delivered", false)
        }
        _ => return None,
    })
}

// Decode only the outcome for a claim on this exact session and worker.
// A negative from the takeover adapter may still be qualified by a later
// cancelled turn. Do not promote it to permanent proof of non-delivery.
pub(super) fn proof(
    db: &Journal,
    scope: &str,
    s: &Source<'_>,
    v: &View,
) -> Result<Option<(a::Attempt, a::Outcome)>> {
    let Some((id, state, negative)) = answer(s.event) else {
        return Ok(None);
    };
    if state == "unclear" {
        return Ok(None);
    }
    db.read_with(|tx|{
        let Some(r)=machine::receipt(tx,scope,id)? else{return Ok(None)};
        let attempt=r.request.attempt;
        if attempt.session!=s.session || attempt.epoch!=v.binding.epoch ||
           r.worker.as_deref()!=Some(s.epoch) || !matches!(r.request.action,Action::Steer{..}) ||
           !matches!(r.outcome,a::Outcome::Unknown(_)) ||
           !tx.query_row("SELECT EXISTS(SELECT 1 FROM service_steers WHERE effect=? AND state IN ('sending','unclear') AND NOT (google AND ?))",(id,negative),|r|r.get::<_,bool>(0))? {
            return Ok(None)
        }
        let outcome=if state=="taken" {a::Outcome::Written(a::Written{tag:a::WrittenTag::Written})}
            else {a::Outcome::NotWritten(a::NotWritten{tag:a::NotWrittenTag::NotWritten,proof:id.into()})};
        Ok(Some((attempt,outcome)))
    })
}

pub(super) fn event(tx: &Transaction<'_>, s: &Source<'_>, v: &View, now: u64) -> Result<()> {
    if let Some(RuntimeEvent::TurnEnded {
        turn_id,
        stop_reason,
        ..
    }) = s.event
    {
        if events::Ending::of(stop_reason) == events::Ending::Stopped {
            stop(tx, s.session, turn_id)?;
        }
        tx.execute("UPDATE service_steers SET ended=coalesce(ended,?) WHERE session=? AND worker=? AND epoch=? AND turn=? AND state='sending'",(now,s.session,s.epoch,v.binding.epoch,turn_id))?;
    }
    if let Some(RuntimeEvent::TurnEnded{turn_id,..})=s.event &&
        let Some(id)=tx.query_row("SELECT effect FROM service_steers WHERE session=? AND worker=? AND turn=? AND epoch=? AND state='sending' AND operation GLOB 'wrap/*'",(s.session,s.epoch,turn_id,v.binding.epoch),|r|r.get::<_,String>(0)).optional()? {
        finish(tx,&id,"unclear",false)?;
    }
    let Some((id, state, negative)) = answer(s.event) else {
        return Ok(());
    };
    if tx.query_row("SELECT EXISTS(SELECT 1 FROM service_steers WHERE effect=? AND session=? AND worker=? AND epoch=?)",
        (id,s.session,s.epoch,v.binding.epoch),|r|r.get::<_,bool>(0))?{
        finish(tx,id,state,negative)?;
    }
    Ok(())
}

impl Joined {
    // Selection and recovery must agree about stale targets. The final
    // transaction checks again in case the target changes after selection.
    pub(super) fn steer_current(&self, session: &str, id: &str, epoch: u64) -> Result<bool> {
        self.db.read_with(|tx| {
            let Some((hint, checkpoint)) = tx.query_row(
                "SELECT operation GLOB 'wrap/*',EXISTS(SELECT 1 FROM service_checkpoints WHERE effect=?1)
                 FROM service_steers WHERE effect=?1 AND session=?2 AND state='waiting' AND stopped=0",
                (id, session), |r| Ok((r.get::<_,bool>(0)?,r.get::<_,bool>(1)?))
            ).optional()? else { return Ok(false) };
            if hint {
                return Ok(self.offers.delivery_steer && self.offers.send_first && wrap::valid(tx, session, id)?);
            }
            let Some((_,turn,e,worker))=target(tx,session)? else{return Ok(false)};
            Ok(e == epoch && (!checkpoint || checkpoint_live(tx, session)?) && tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM service_steers WHERE effect=? AND turn=? AND worker=?)",
                (id,turn,worker),|r|r.get(0))?)
        })
    }

    pub(super) fn recover_steers(&self, now: u64, held: &mut Vec<String>) -> Result<()> {
        let pending=self.db.read_with(|tx|{
            let mut stmt=tx.prepare("SELECT session,effect,epoch,state FROM service_steers WHERE scope=? AND state IN ('waiting','sending') AND (state='waiting' OR ended+60000<=?)")?;
            Ok(stmt.query_map((&self.scope,now),|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,u64>(2)?,r.get::<_,String>(3)?)))?.collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        for (session, id, epoch, state) in pending {
            let done = self.recover_steer(&session, &id, epoch, state == "sending");
            match self.apart(&session, "steer", done) {
                Some(true) => self.changed(&session),
                Some(false) => {}
                None => held.push(session),
            }
        }
        Ok(())
    }

    fn recover_steer(&self, s: &str, id: &str, epoch: u64, sending: bool) -> Result<bool> {
        if sending {
            self.db.write_with(|tx| finish(tx, id, "unclear", false))?;
        } else {
            if self.steer_allowed(s, &self.registration(s)?)? && self.steer_current(s, id, epoch)? {
                return Ok(false);
            }
            self.retire_steer(s, id, epoch)?;
        }
        Ok(true)
    }

    // A cancellation races the link on the same unique claim. A kill after
    // this transaction leaves the normal retirement marker for recovery.
    fn retire_steer(&self, s: &str, id: &str, epoch: u64) -> Result<()> {
        let reference = a::AttemptRef {
            session: s.into(),
            epoch,
            attempt_id: id.into(),
        };
        let result=self.db.claim_with(&self.scope,&format!("steer:{s}"),None,&reference,|tx,_|{
            tx.execute("DELETE FROM service_wrap_pending WHERE effect=?",[id])?;
            ensure!(tx.execute("UPDATE service_steers SET state='not_delivered' WHERE effect=? AND state='waiting'",[id])?==1,"already claimed");
            steer_source::settle(tx,id)?;
            tx.execute("INSERT INTO service_retired VALUES(?,?,?,'steer-not-sent',1)",(id,s,id))?;
            Ok(())
        });
        match result {
            Ok(_) => self.finish_one(s, id, "steer-not-sent".into()),
            Err(_) if self.db.attempt(id)?.is_some() => Ok(()),
            Err(e) => Err(e),
        }
    }
}
