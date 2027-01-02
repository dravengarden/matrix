use super::*;
use pack_host::{Priority, Snapshot, TurnHost};
use std::sync::atomic::{AtomicBool, Ordering};

struct Host {
    service: Joined,
    session: String,
    now: u64,
    revision: u64,
    input: String,
    pin: Pinned,
    prepared: Arc<AtomicBool>,
    event: Option<Arc<events::Position>>,
    intake: Option<Intake>,
    staged: bool,
    /// The pause this turn was decided with.
    mark: Option<pausing::Mark>,
    editing: Option<Editing>,
    edit_stopped: bool,
    slots: steer_source::Slots,
    reserved: Option<String>,
    /// The prompts behind the one sent now waited for a person.
    others: bool,
    /// The prompt this end of the worker puts back, with its attempt.
    unsent: Option<(String, String)>,
}

impl TurnHost for Host {
    fn selected(&mut self, pin: &Pinned) {
        // The admission pin prevents removal while queued. A replacement
        // may still win the lane. Use its snapshot through native commit.
        self.pin = pin.clone();
    }

    fn after_commit(&mut self) {
        if !self.staged {
            self.service.changed(&self.session);
            if self.event.is_some() || self.intake.as_ref().is_some_and(|i|
                matches!(&i.input,a::Input::Message(m) if serde_json::from_str::<Value>(&m.payload).is_ok_and(|v|v["tag"]=="approve"))) {
                self.service.notify_watchers(&self.session);
            }
            self.service.check_pending();
        }
    }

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
        let (id, mut input) = if let Some(command) = &self.intake {
            // Another copy may have committed while this request waited for the lane.
            if self.service.repeated(&self.session, command)? {
                return Ok(None);
            }
            ensure!(
                command.stop.is_some() || !self.service.blocked(&self.session)?,
                "session held"
            );
            // Worker inputs enter the inbox before taking the lane. Leave
            // their order intact and refuse before evaluating this command.
            wait::check_head(db, actor, self.now, command.restart.is_none())?;
            (command.id.clone(), command.input.clone())
        } else {
            let next = db.next(actor, self.now)?.context("no longer pending")?;
            ensure!(self.input == next.0, "pending input changed");
            next
        };
        self.input = id.clone();
        let mut state = match db.read(actor, None)? {
            None => String::new(),
            Some(t) => {
                self.revision = t.expected_rev + 1;
                t.proposal.state
            }
        };
        if self
            .intake
            .as_ref()
            .is_some_and(|i| i.retry_fence.is_some())
        {
            let prior: Value = serde_json::from_str(&state)?;
            ensure!(
                resubmit::running(&prior),
                "not accepted: manual retry required"
            );
        }
        self.slots = db.read_with(|tx| steer_source::slots(tx, &self.session))?;
        if !self.slots.empty() {
            let visible = self.slots.visible(&state)?;
            self.reserved = Some(std::mem::replace(&mut state, visible));
        }
        if self.intake.as_ref().is_some_and(|i| i.notice.is_some()) {
            let prior: Value = serde_json::from_str(&state)?;
            ensure!(
                prior["cursor"]["current"].is_null()
                    && prior["cursor"]["queue"] == json!([])
                    && !prior["cursor"]["stop_id"].is_string()
                    && (prior["cursor"]["stopped"] != true
                        || (prior["normal_idle"] == true
                            && db.read_with(|tx| Joined::confirmed_idle(tx, &self.session))?)),
                "caller stopped"
            );
        }
        // The caller slept before the start that did not happen, so it may be
        // started again as if it still did.
        if self
            .intake
            .as_ref()
            .is_some_and(|i| i.id.starts_with("command:idle-wake/"))
            && db.read_with(|tx| calls_notice::refused_start(tx, &self.session))?
        {
            let mut current: Value = serde_json::from_str(&state)?;
            ensure!(
                id.split('/').nth(2).and_then(|r| r.parse::<u64>().ok())
                    == self.revision.checked_sub(1),
                CHANGED
            );
            self.service.notice_head(&self.session, &mut current)?;
            current["normal_idle"] = json!(true);
            state = serde_json::to_string(&current)?;
        }
        // An older host did not supply the opt-in. Project the grant for
        // the exact pinned digest on an idle exit, never on a new prompt.
        if self
            .event
            .as_ref()
            .is_some_and(|e| e.payload["normal_idle"] == true)
        {
            let reg = self.service.registration(&self.session)?;
            if !reg.idle_restart && self.service.host_idle(&reg) {
                let mut current: Value = serde_json::from_str(&state)?;
                ensure!(
                    current["provider"]["digest"] == reg.digest
                        && current["provider"]["id"] == reg.provider,
                    "provider changed"
                );
                current["provider"]["idle_restart"] = json!(true);
                state = serde_json::to_string(&current)?;
            }
        }
        if self
            .event
            .as_ref()
            .is_some_and(|e| e.payload["tag"] == "exit")
        {
            let mut current: Value = serde_json::from_str(&state)?;
            let reg = self.service.registration(&self.session)?;
            // Keep the attempt bound so retirement can prove NotWritten.
            if !self.service.only_person(&reg) && !self.service.paid_api(&reg) {
                self.unsent = db.read_with(|tx| again::unsent(tx, &self.session, &mut current))?;
            }
            if self.unsent.is_some() {
                state = serde_json::to_string(&current)?;
            }
        }
        if let Some(choice) = self.intake.as_ref().and_then(|i| i.choice.as_ref()) {
            let current: Value = serde_json::from_str(&state)?;
            ensure!(
                current["paused_by_stop"] == true
                    && current["cursor"]["stopped"] == true
                    && !choice.prompts.is_empty()
                    && current["cursor"]["queue"] == json!(choice.prompts),
                "not accepted: the queue changed, review it again"
            );
        }
        (self.mark, self.editing) = db.read_with(|tx| {
            Ok((
                pausing::mark(tx, &self.session)?,
                queue_lease::current(tx, &self.session, self.now)?,
            ))
        })?;
        let mut current: Value = serde_json::from_str(&state).unwrap_or_default();
        self.others = pausing::others(&current)
            && (self.editing.is_none() || current["paused_by_stop"] == true);
        // The worker was going to sleep when this prompt was taken, and it no
        // longer is. The same operation finds it awake.
        if let a::Input::Message(m) = &input {
            let cmd: Value = serde_json::from_str(&m.payload)?;
            let cursor = &current["cursor"];
            ensure!(
                cmd["tag"] != "submit"
                    || cmd["defer"].is_null()
                    || (cmd["defer"] == cursor["epoch"]
                        && matches!(cursor["phase"].as_str(), Some("ready" | "cold"))),
                BUSY
            );
        }
        if self.editing.is_some()
            && let a::Input::Message(m) = &input
        {
            let cmd: Value = serde_json::from_str(&m.payload)?;
            ensure!(cmd["tag"] != "resume" || cmd["now"].is_string(), CHANGED);
            ensure!(
                cmd["tag"] != "submit" || current["paused_by_stop"] != true,
                CHANGED
            );
        }
        let late = if let Some(i) = &self.intake {
            db.read_with(|tx| {
                i.order
                    .check(tx, &self.session, self.mark.as_ref(), Some(&current))
            })?;
            i.order.late
        } else {
            false
        };
        let edit_hold = pausing::Mark { next: None };
        if let Some(mark) = self
            .mark
            .as_ref()
            .or((late || self.editing.is_some()).then_some(&edit_hold))
        {
            ensure!(
                self.intake
                    .as_ref()
                    .is_none_or(|i| i.choice.is_none() && !(i.restart.is_some() && i.submits())),
                CHANGED
            );
            let running = current["cursor"]["stopped"] != true;
            if mark.holds(&mut current, &input)? {
                self.edit_stopped = running && self.mark.is_none() && !late;
                state = serde_json::to_string(&current)?;
            }
        }
        // Bind the person's target to the exact revision supplied to the Pack.
        if let Some(prompt) = self.intake.as_ref().and_then(|i| i.stop.as_deref()) {
            let current: Value = serde_json::from_str(&state)?;
            ensure!(current["cursor"]["current"] == prompt, "not running");
            if let Some(prior) = current["cursor"]["stop_id"].as_str() {
                ensure!(
                    matches!(
                        self.intake.as_ref().map(|i| &i.caller),
                        Some(Principal::Person(_))
                    ),
                    "person required"
                );
                ensure!(
                    db.attempt(prior)?.is_some(),
                    "not accepted: stop already queued"
                );
            }
        }
        if let Some(r) = self.intake.as_ref().and_then(|i| i.restart.as_ref()) {
            r.prepare(self.revision, &mut state, &mut input)?;
        }
        if self.intake.is_some() {
            self.service
                .prepare_answer(&self.session, &mut state, &input)?;
        }
        let body = a::ActorInput {
            state,
            input_id: id,
            input,
            now_ms: self.now,
        };
        let input = serde_json::to_vec(&body)?;
        self.prepared.store(true, Ordering::Release);
        Ok(Some(Snapshot {
            input,
            source_pos: self.revision + 1,
            expected_rev: self.revision,
        }))
    }
}

impl Host {
    fn validate(&self, turn: &a::Turn, reg: &Registration) -> Result<Option<String>> {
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
        if let Some(a::CommandAnswer::NotAccepted(n)) = &p.answer {
            bail!("not accepted: {}", n.reason)
        }
        // Check the actual decision at this revision. A readiness check before
        // evaluation would race a second submit, a pause or an edit lease.
        if let Some(i) = &self.intake
            && i.submits()
            && self.service.paid_api(reg)
        {
            ensure!(
                i.notice.is_none() && p.effects.first().is_some_and(|e| e.kind == "write_prompt"),
                "not accepted: paid API prompts cannot queue. Send when the worker is ready."
            );
            let ready = self.service.paid_ready.lock().unwrap().clone();
            ensure!(
                ready.is_some_and(|check| check(Some(&self.session))),
                "not accepted: Machine or worker unavailable. Paid prompt not sent. Send when ready."
            );
        }
        if let Some(edit) = self.intake.as_ref().and_then(|i| i.edit.as_ref()) {
            let prior = self
                .service
                .db
                .read(&turn.actor, Some(self.revision))?
                .context("missing session")?;
            queue::validate(edit, &self.slots.visible(&prior.proposal.state)?, p)?;
        }
        if self.intake.as_ref().is_some_and(|i| i.stop.is_some()) {
            ensure!(
                p.effects.first().is_some_and(|e| e.kind == "stop"),
                "not accepted: no stop proposed"
            );
        }
        if p.effects.is_empty() {
            return Ok(None);
        }
        self.service
            .validate_effect(&self.session, turn, reg, self.intake.as_ref())
    }
}

impl Ledger for Host {
    type Error = anyhow::Error;
    fn commit(&mut self, mut turn: a::Turn) -> Result<a::Commit> {
        ensure!(
            turn.actor == key(&self.session)
                && turn.expected_rev == self.revision
                && turn.input_id == self.input,
            "stale turn"
        );
        let session = &self.session;
        let reg = self
            .intake
            .as_ref()
            .map(|i| i.registration.clone())
            .map_or_else(|| self.service.registration(session), Ok)?;
        let p = &turn.proposal;
        let binding = match self.validate(&turn, &reg) {
            Ok(binding) => binding,
            Err(error) => {
                if self.intake.is_none() {
                    // The host provides original bytes for decoder refusals.
                    // For a decoded but inadmissible proposal retain all fields.
                    self.service.db.set_aside(
                        &turn.actor,
                        &self.input,
                        self.revision,
                        ledger::Cause::AnswerRefused,
                        &error.to_string(),
                        Some(&serde_json::to_vec(p)?),
                    )?;
                }
                return Err(error);
            }
        };
        let link = binding
            .as_ref()
            .map(|id| (id.clone(), p.effects[0].effect_id.clone()));
        let (mark, others) = (&self.mark, self.others);
        let decision =
            queue_lease::Decision::new(&p.state, self.editing.as_ref(), self.edit_stopped)?;
        if let Some(prior) = &self.reserved {
            self.slots.carry(prior, &mut turn.proposal.state)?;
        }
        let p = &turn.proposal;
        let unsent = self.unsent.clone();
        let save = |tx: &rusqlite::Transaction<'_>| -> Result<()> {
            ensure!(
                Joined::registration_in(tx, session)?.is_some(),
                "unknown session"
            );
            self.slots.commit(tx, session)?;
            if let Some(i) = &self.intake {
                pause_mark::check(tx, session, i.pause_mark.as_deref())?;
                i.order
                    .check(tx, session, pausing::mark(tx, session)?.as_ref(), None)?;
                if let Some(target) = &i.wrap {
                    wrap::still_runs(tx, session, target)?;
                }
            }
            ensure!(pausing::mark(tx, session)? == *mark, CHANGED);
            decision.commit(
                tx,
                session,
                self.now,
                self.editing.as_ref(),
                &self.input,
                self.revision,
            )?;
            if let Some(i) = &self.intake {
                i.save_pause(tx, session, mark.is_some() || others, self.now)?;
            }
            // The words of a notice never become the title of its receiver.
            let asked = self.intake.as_ref().filter(|i| i.notice.is_none());
            summary::record(tx, session, self.now, asked)?;
            if self.intake.is_some() {
                manage::wanted(tx, session)?;
                if !self.intake.as_ref().is_some_and(|i| i.create) {
                    shelved::open(tx, session)?;
                }
            }
            if let Some(i) = &self.intake
                && let Some(record) = &i.call
            {
                record.save(tx, &self.service.scope, session, self.now, i.create)?;
            }
            if self.intake.as_ref().is_some_and(|i| i.stop.is_some()) {
                crate::execution::wish(tx, session)?;
            }
            if let Some((ref id, ref attempt)) = link {
                ensure!(!clearing::waits(tx, session)?, clearing::WAIT);
                ensure!(tx.execute("UPDATE service_ops SET attempt=?1 WHERE session=?2 AND id=?3 AND attempt IS NULL AND NOT EXISTS(SELECT 1 FROM service_dropped WHERE session=?2 AND id=?3)",(attempt,session,id))?==1,"prompt already bound");
            }
            Ok(())
        };
        if let Some(i) = &self.intake {
            ensure!(
                i.registration.provider != super::direct::PROVIDER || i.restart.is_none(),
                "fresh send required"
            );
            if let Some(r) = &i.restart
                && r.stage(p)?
            {
                self.staged = true;
                return Ok(a::Commit::Committed);
            }
            let start = p
                .effects
                .first()
                .filter(|e| e.kind == "start_worker")
                .map(|e| -> Result<u64> {
                    serde_json::from_str::<Value>(&e.payload)?["epoch"]
                        .as_u64()
                        .context("missing start epoch")
                })
                .transpose()?;
            let emptied = matches!(i.edit, Some(Request::Withdraw(_) | Request::Clear(_)))
                && serde_json::from_str::<Value>(&p.state)?["cursor"]["queue"] == json!([]);
            let revision = turn.expected_rev + 1;
            let renewal = self.service.plan_renewal(session, i, start);
            let service = self.service.clone();
            // Read at the revision this turn is committed for.
            let moved = match &i.edit {
                Some(Request::Withdraw(q)) if q.to_draft == Some(true) => {
                    let id = command(&q.prompt);
                    let body =
                        service.prompt_body(session, &id, &service.message(session, &id)?)?;
                    Some((&q.prompt, body.context("missing prompt")?))
                }
                _ => None,
            };
            return self.service.db.command_with(turn, &i.input, |tx| {
                if let Some(fence) = &i.retry_fence {
                    ensure!(&service.fence(tx,session)? == fence, "not accepted: manual retry required");
                }
                ensure!(!tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM service_reviews WHERE session=? AND operation=?)",
                    (session,i.id.strip_prefix("command:").context("invalid command")?),
                    |r|r.get::<_,bool>(0)
                )?,"operation conflict");
                if matches!(&i.input,a::Input::Message(m) if serde_json::from_str::<Value>(&m.payload).is_ok_and(|v|v["tag"]=="submit")) {
                    handoff::guard(tx,session)?;
                }
                if i.create {
                    tx.execute(
                        "INSERT INTO service_sessions VALUES(?,?)",
                        (session, serde_json::to_vec(&i.registration)?),
                    )?;
                    linked::save(tx, session, i.author(), &i.sources)?;
                    if let Some(agent)=&i.profile {
                        profiles::bind(tx,session,i.author(),&service.account_scope(),&i.registration.provider,&i.initial,agent)?;
                    }
                    options::create(tx, session, &i.initial)?;
                    // An implicit default must gate the worker without becoming
                    // an explicit preference in the original Create receipt.
                    if service.access_modes && !i.initial.contains_key(modes::OPTION)
                        && matches!(reg.provider.as_str(), "codex-deepseek" | "grok") {
                        tx.execute("INSERT INTO service_modes(session,name,desired,revision) VALUES(?,'mode',?,1)",
                            (session,json!(modes::default_mode(&reg.provider)).to_string()))?;
                    }
                    service.pin_project(tx,session,&i.registration)?;
                    if let Some(order) = &i.fork {
                        service.store_fork(tx, order, &i.registration, &i.registration.owner)?;
                    }
                    service.inherit_limits(tx, session, i)?;
                }
                if i.limited && !i.create {
                    service.limit_mode(tx, session, &i.registration, &i.caller)?;
                }
                tx.execute(
                    "INSERT INTO service_ops(session,id,principal) VALUES(?,?,?)",
                    (session, &i.id, serde_json::to_vec(&i.sender())?),
                )?;
                if let Some(hash)=&i.fingerprint {delivery::bind(tx,session,i.id.strip_prefix("command:").context("invalid command")?,hash,&i.sender())?;}
if let Some(m)=&i.more {m.save(tx,session,&i.id)?;}
                if let Some(answer) = &i.answer {
                    form::save(tx, session, &i.id, answer)?;
                }
                if let Some(edit)=&i.edit {
                    queue::save(tx,session,&i.id,edit)?;
                }
                if let Some((prompt, body)) = &moved {
                    drafts::keep(tx, session, prompt, body)?;
                }
                if let Some(mark) = &i.draft {
                    timers::admit(tx, session, mark, &i.id, (service.now)())?;
                }
                if let Some(choice)=&i.choice && choice.action==QueueAction::Drop {
                    for op in &choice.prompts{
                        ensure!(tx.execute("INSERT INTO service_dropped(session,id,decision)
                            SELECT session,id,? FROM service_ops WHERE session=? AND id=? AND attempt IS NULL",
                            (&i.id,session,command(op)))?==1,"not accepted: prompt already dispatched");
                    }
                }
                if let Some(epoch)=i.id.strip_prefix("command:idle-wake/") {
                    ensure!((start.is_some() || link.is_some()) && waking::unconfirmed(tx,session)?.is_none()
                        && (calls_notice::refused_start(tx,session)? || tx.execute("DELETE FROM service_idle_queue WHERE session=? AND epoch=?", (session,epoch.split('/').next().context("missing wake epoch")?.parse::<u64>()?))?==1),CHANGED);
                } else if start.is_some()
                    || emptied
                    || (matches!(i.edit, Some(Request::SendNow(_))) && link.is_some())
                {
                    tx.execute("DELETE FROM service_idle_queue WHERE session=?",[session])?;
                }
                if let Some(c)=&i.widget{c.commit(tx,session,(service.now)())?;}
                if let Some(n)=&i.notice{
                    // Do not enqueue behind another turn. Its completion might
                    // spend the last point or advance a person’s waiting text.
                    ensure!(link.is_some() || start.is_some(),"notice waiting for idle parent");
                    n.save(tx,session)?;
                    ensure!(!Joined::confirmed_idle(tx,session)? || start.is_some(),"idle restart not admitted");
                }
                if let Some(order) = &i.control {
                    order.still_asleep(tx, session, i.restart.as_ref())?;
                    let prompt = i.id.strip_prefix("command:").context("invalid command")?;
                    order.save(tx, &service, session, prompt, self.now)?;
                }
                service.direct_send(tx,session,i,link.as_ref())?;
                reload::guard(tx,session,&i.id)?;
                service.guard_update(tx,session,&i.id)?;
                if let (Some(plan), Some(epoch)) = (&renewal, start) {
                    service.renew(tx, session, &i.registration, epoch, plan)?;
                }
                Joined::record_start(tx, session, i, revision, start)?;
                save(tx)
            });
        }
        // An input owns at most one effect. After a refused start and
        // Resume, the original prompt still owns its first start, even
        // though service_runs now points to the Resume command. A prompt
        // that released a stopped queue owns the write of the first one, and
        // one that returned from a dead worker owns its unsent write.
        let owned = if let Some((id, _)) = &link {
            self.service.db.read_with(|tx| {
                Ok(tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM effects JOIN deliveries d ON d.id=item WHERE d.recipient=? AND d.input_id=?)",
                    (&turn.actor, id),
                    |r| r.get::<_, bool>(0),
                )?)
            })?
        } else {
            false
        };
        let binds = link
            .as_ref()
            .filter(|_| !owned)
            .map(|(id, effect)| (effect.as_str(), id.as_str()))
            .into_iter()
            .collect::<Vec<_>>();
        let empty = self.event.is_some()
            && serde_json::from_str::<Value>(&turn.proposal.state)?["cursor"]["queue"] == json!([]);
        self.service.db.commit_for(turn,&binds,|tx|{
            save(tx)?;
            if let Some((op, attempt)) = &unsent {
                again::requeue(tx, session, op, attempt)?;
            }
            let Some(pos)=&self.event else{return Ok(())};
            if self.service.vault {
                renewed::completed(tx, session, pos)?;
            }
            if let Some(push)=&self.service.push {
                pos.record_push(tx,session,push)?;
            }
            transcript::Stream::new(session,&pos.worker)?.advance_accepted(tx,&pos.event,pos.sequence)?;
            reads::index(tx,session,&pos.worker,pos.event.sequence(),self.now)?;
            if pos.payload["tag"]=="exit"{
                let normal=pos.payload["normal_idle"]==true;
                let epoch=pos.payload["source"]["epoch"].as_u64().context("missing worker epoch")?;
                ensure!(tx.execute("UPDATE service_runs SET exited=1,restart=? WHERE session=? AND worker=? AND epoch=? AND exited=0",
                    (normal,session,&pos.worker,epoch))?==1,"wrong exit worker");
                tx.execute("INSERT OR IGNORE INTO service_cursor VALUES(?,0,NULL)",[session])?;
                if normal && empty {
                    // Nothing waited for a worker that its Machine replaced.
                    tx.execute("DELETE FROM service_idle_queue WHERE session=? AND epoch=?",(session,epoch))?;
                }
            }
            let updated=tx.execute("UPDATE service_cursor SET seq=?1,active=CASE WHEN ?2 THEN NULL ELSE active END WHERE session=?3 AND seq=?4",
                (pos.sequence,pos.ended.is_some(),session,pos.sequence-1))?;
            ensure!(updated==1,"stale worker position");
            if let Some(id)=&pos.ended {
                tx.execute("INSERT INTO service_end VALUES(?,?,?,?)",(id,session,&pos.worker,pos.event.sequence()))?;
                calls_notice::ended(tx,session,id,pos,self.now)?;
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
        if let Some(i) = intake {
            let _pin = if let Some(r) = &i.restart {
                let pin = self.catalog.pin("session")?;
                while !r.done() {
                    let result = self
                        .evaluate(
                            session,
                            now,
                            None,
                            Some(i.clone()),
                            String::new(),
                            Arc::default(),
                        )
                        .await?;
                    if result != a::Commit::Committed {
                        return Ok(result);
                    }
                }
                Some(pin)
            } else {
                None
            };
            return self
                .evaluate(
                    session,
                    now,
                    event.map(Arc::new),
                    Some(i),
                    String::new(),
                    Arc::default(),
                )
                .await;
        }
        // Durably select an input even when plugin lookup or preparation fails.
        // The task also owns the fallback if its caller disappears.
        let service = self.clone();
        let session = session.to_owned();
        tasks::spawn(async move { service.durable(&session, now, event, None).await }).await?
    }

    pub(super) async fn durable(
        &self,
        session: &str,
        now: u64,
        event: Option<events::Position>,
        expected: Option<&str>,
    ) -> Result<a::Commit> {
        let actor = key(session);
        ensure!(!self.db.needs_review(), "review required");
        if let Some(pos) = &event {
            let id = pos.input_id.clone();
            let input = a::Input::WorkerEvent(a::WorkerEvent {
                tag: a::WorkerEventTag::WorkerEvent,
                payload: pos.payload.to_string(),
            });
            ensure!(
                self.db.next(&actor, now)?.is_none_or(|(key, _)| key == id),
                "pending input"
            );
            ensure!(!self.held(session)?, "session held");
            self.db.accept(&actor, &id, &input)?;
        }
        let Some((id, input)) = self.db.next(&actor, now)? else {
            ensure!(event.is_none() && expected.is_none(), "session held");
            return Ok(a::Commit::AlreadyApplied);
        };
        ensure!(
            expected.is_none_or(|target| target == id),
            "pending input changed"
        );
        ensure!(
            matches!(input, a::Input::WorkerEvent(_)) == event.is_some(),
            "resume via transcript"
        );
        if let Some(pos) = &event {
            ensure!(id == pos.input_id, "pending input changed");
        }
        let revision = self
            .db
            .read(&actor, None)?
            .map_or(0, |t| t.expected_rev + 1);
        // Only native intake supplies a caller. A Pack message cannot assert
        // "by: person". Keep the service's own effect timeouts operational.
        if matches!(input, a::Input::Message(_) | a::Input::Timer(_))
            && let Some(reg) = self.find_registration(session)?
            && self.person_only(&reg.provider, Some(&reg.digest))
        {
            let timeout = match input {
                a::Input::Timer(_) => self.db.read_with(|tx| {
                    Ok(tx.query_row(
                    "SELECT origin IS NOT NULL FROM deliveries WHERE recipient=? AND input_id=?",
                    (&actor, &id),
                    |row| row.get::<_, bool>(0),
                )?)
                })?,
                _ => false,
            };
            if !timeout {
                self.db.set_aside(
                    &actor,
                    &id,
                    revision,
                    ledger::Cause::AnswerRefused,
                    "person required",
                    None,
                )?;
                bail!("person required");
            }
        }
        let prepared = Arc::new(AtomicBool::new(false));
        // A person can pause or continue the queue while the turn is decided.
        let event = event.map(Arc::new);
        let mut tries = 0;
        let result = loop {
            let result = self
                .evaluate(
                    session,
                    now,
                    event.clone(),
                    None,
                    id.clone(),
                    prepared.clone(),
                )
                .await;
            tries += 1;
            if tries == 8 || !matches!(&result, Err(e) if e.to_string() == CHANGED) {
                break result;
            }
        };
        if let Err(error) = &result
            && !prepared.load(Ordering::Acquire)
        {
            self.db.set_aside(
                &actor,
                &id,
                revision,
                ledger::Cause::NotEvaluated,
                &error.to_string(),
                None,
            )?;
        }
        result
    }

    async fn evaluate(
        &self,
        session: &str,
        now: u64,
        event: Option<Arc<events::Position>>,
        intake: Option<Intake>,
        input: String,
        prepared: Arc<AtomicBool>,
    ) -> Result<a::Commit> {
        // The provider is selected at worker start. Existing workers keep
        // their version even when the catalog changes mid-turn.
        let _provider = intake
            .as_ref()
            .filter(|i| i.create || matches!(&i.input,a::Input::Message(m) if serde_json::from_str::<Value>(&m.payload).is_ok_and(|v|v.get("start").is_some())))
            .map(|i| self.provider(&i.registration))
            .transpose()?;
        let host = Host {
            staged: false,
            mark: None,
            editing: None,
            edit_stopped: false,
            slots: Default::default(),
            reserved: None,
            others: false,
            unsent: None,
            service: self.clone(),
            session: session.into(),
            now,
            revision: 0,
            input,
            prepared,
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
        self.find_registration(session)?.context("missing session")
    }
}
