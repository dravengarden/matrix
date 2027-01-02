use super::*;
use a::{AttemptRef, EffectClass, Outcome, WorkerLink};
use machine_link::Action;

/// A checked candidate. Only the link can claim it, after checking line,
/// worker and account. A concurrent claim can invalidate the preview number.
pub struct Reservation {
    pub(super) first_byte: Option<crate::http::Browser>,
    pub(super) request: machine_link::Request,
    pub(super) by: account_authority::By,
    pub(super) actor: String,
    pub(super) item: String,
    pub(super) target: Option<String>,
    pub(super) scope: String,
    pub(super) db: Journal,
}

impl Reservation {
    pub fn request(&self) -> &machine_link::Request {
        &self.request
    }
    pub fn by(&self) -> account_authority::By {
        self.by
    }
    /// Only for the link with the account gate installed at its writer.
    pub async fn send(
        self,
        link: &machine_link::Link<impl machine_link::Ledger>,
    ) -> Result<Outcome> {
        let attempt = self.request.attempt;
        let result = match self.request.action {
            Action::Aside {
                worker,
                question,
                history,
            } => link.aside(&attempt, worker, question, history).await,
            Action::Start => link.start(&attempt).await,
            Action::Prompt(text) => link.write_prompt(&attempt, text).await,
            Action::Wrap { worker, turn } => link.wrap_hint(&attempt, worker, turn).await,
            Action::Steer {
                worker,
                turn,
                text,
                checkpoint,
            } => {
                link.deliver_steer(&attempt, &worker, &turn, &text, checkpoint)
                    .await
            }
            Action::Hibernate if attempt.attempt_id.starts_with("end:idle:") => {
                link.hibernate_idle(&attempt)
            }
            Action::Hibernate => link.hibernate(&attempt),
            Action::Cancel => link.stop(&attempt).await,
            Action::Permission {
                request,
                option,
                answer,
            } => {
                let (choice, content) = form::split(&option);
                link.answer(&a::AnswerPermission {
                    tag: a::AnswerPermissionTag::AnswerPermission,
                    attempt: attempt.clone(),
                    request_id: request,
                    answer: content.map(str::to_owned),
                    option_id: choice.to_owned(),
                    answer_id: answer,
                })
                .await
            }
            _ => bail!("unsupported action"),
        };
        if waiting(&result) {
            return Ok(result);
        }
        record(&self.db, &self.scope, &attempt, result)
    }
}

/// The Machine's own report can settle the attempt at any moment, also
/// between these calls. What the ledger has is then the result.
fn record(db: &Journal, scope: &str, attempt: &a::Attempt, result: Outcome) -> Result<Outcome> {
    let prior = || -> Result<Option<Option<Outcome>>> {
        let Some((owner, stored, prior)) = db.attempt(&attempt.attempt_id)? else {
            return Ok(None);
        };
        ensure!(owner == scope && stored == *attempt, "different attempt");
        Ok(Some(prior))
    };
    match prior()? {
        None => return Ok(result),
        Some(Some(outcome)) => return Ok(outcome),
        Some(None) => {}
    }
    if let Err(error) = db.settle(scope, attempt, &result) {
        return prior()?.flatten().ok_or(error);
    }
    Ok(result)
}

fn waiting(outcome: &Outcome) -> bool {
    matches!(outcome, Outcome::NotWritten(n) if n.proof.starts_with("waiting-"))
}

fn string<'a>(value: &'a Value, field: &str) -> Result<&'a str> {
    value[field].as_str().context("missing effect field")
}

struct Checked {
    by: account_authority::By,
    reference: AttemptRef,
    action: Action,
    item: Option<String>,
}

impl Joined {
    pub(super) fn message(&self, session: &str, id: &str) -> Result<Value> {
        let item = self.db.item(&key(session), id)?.context("missing input")?;
        let a::Input::Message(m) = item.input else {
            bail!("expected command")
        };
        Ok(serde_json::from_str(&m.payload)?)
    }

    // Only the exact command in flight lacks a receipt. A later event
    // advancing the queue must use the principal of the original operation.
    pub(super) fn command_sender(
        &self,
        session: &str,
        id: &str,
        intake: Option<&Intake>,
    ) -> Result<Principal> {
        if let Some(i) = intake.filter(|i| i.id == id) {
            return Ok(i.sender());
        }
        self.db.read_with(|tx| {
            let bytes: Vec<u8> = tx.query_row(
                "SELECT principal FROM service_ops WHERE session=? AND id=?",
                (session, id),
                |row| row.get(0),
            )?;
            Ok(serde_json::from_slice(&bytes)?)
        })
    }

    fn prompt_by(
        &self,
        session: &str,
        reg: &Registration,
        id: &str,
        source: &Value,
        intake: Option<&Intake>,
    ) -> Result<account_authority::By> {
        let sender = self.command_sender(session, id, intake)?;
        if self.is_notice(session, id, &sender, source, intake)? {
            return Ok(account_authority::By::Unasked);
        }
        ensure!(
            source["by"] == sender.sender()
                && (sender == reg.owner
                    || (sender.signed_in() && matches!(reg.owner, Principal::Agent(_)))
                    // Its owner was checked when the message was stored.
                    || (control::is_message(id)
                        && matches!(sender, Principal::Agent(_))
                        && reg.owner.signed_in())),
            "unbound prompt"
        );
        Ok(sender.by())
    }

    fn check(
        &self,
        session: &str,
        turn: &a::Turn,
        reg: &Registration,
        intake: Option<&Intake>,
    ) -> Result<Checked> {
        let message = |id: &str| -> Result<Value> {
            if let Some(i) = intake
                && i.id == id
                && let a::Input::Message(m) = &i.input
            {
                return Ok(serde_json::from_str(&m.payload)?);
            }
            self.message(session, id)
        };
        let effect = turn.proposal.effects.first().context("no effect")?;
        let data: Value = serde_json::from_str(&effect.payload)?;
        let mut item = None;
        let by;
        let id = &effect.effect_id;
        let kind = effect.kind.as_str();
        let expected = if matches!(kind, "start_worker" | "write_prompt") {
            EffectClass::Lookup
        } else {
            EffectClass::NeverRepeat
        };
        ensure!(effect.class == expected, "wrong effect class");
        let (epoch, action) = if kind == "answer_permission" {
            by = self.command_sender(session, &turn.input_id, intake)?.by();
            ensure!(by == account_authority::By::Person, "person required");
            let answer: a::AnswerIntent = a::decode(effect.payload.as_bytes())?;
            let input = message(&turn.input_id)?;
            ensure!(
                input["by"] == "person"
                    && answer.attempt.session == session
                    && answer.answer_id == *id
                    && input["tag"] == "approve"
                    && input["request"] == answer.request_id
                    && input["option"] == answer.option_id
                    && input["epoch"] == answer.attempt.epoch,
                "unbound answer"
            );
            let (_, running, _) = self
                .db
                .attempt(&answer.attempt.attempt_id)?
                .context("unknown turn")?;
            ensure!(
                running.session == session && running.epoch == answer.attempt.epoch,
                "wrong turn"
            );
            // The Pack decided on the offered option. The content belongs to
            // the same command and is only joined for the worker.
            let content = match intake.filter(|i| i.id == turn.input_id) {
                Some(i) => i.answer.clone(),
                None => self
                    .db
                    .read_with(|tx| form::stored(tx, session, &turn.input_id))?,
            };
            (
                running.epoch,
                Action::Permission {
                    request: answer.request_id,
                    option: form::join(answer.option_id, content.as_deref())?,
                    answer: answer.answer_id,
                },
            )
        } else {
            ensure!(
                data["session"] == session && data["attempt_id"] == *id,
                "wrong destination"
            );
            let epoch = data["epoch"].as_u64().context("missing epoch")?;
            let action = match kind {
                "start_worker" => {
                    let input = message(&turn.input_id)?;
                    let gate =
                        if turn.input_id == command(&reg.creation) && input["tag"] == "create" {
                            &input
                        } else {
                            ensure!(
                                (idle::permits_idle(&reg.provider)
                                    && (input["tag"] == "submit"
                                        || (input["tag"] == "idle_wake"
                                            && turn.input_id.starts_with("command:idle-wake/")))
                                    && reg.idle_restart)
                                    || (input["tag"] == "resume" && input["by"] == "person"),
                                "unauthorized restart"
                            );
                            &input["start"]
                        };
                    ensure!(
                        gate["admission"] == json!({"held":false,"spaced":true,"brake":false})
                            && data["provider"] == gate["provider"]
                            && gate["provider"] == idle::provider_data(reg),
                        "wrong start"
                    );
                    let asked = if input["tag"] == "submit" {
                        let original = if turn.input_id.starts_with("command:notice-retry/") {
                            command(string(&input["prompt"], "id")?)
                        } else {
                            turn.input_id.clone()
                        };
                        self.prompt_by(session, reg, &original, &input["prompt"], intake)?
                    } else if input["tag"] == "idle_wake" {
                        // The internal wake has no sender of its own. Charge the
                        // queued prompt, including a person writing to a child.
                        let head = string(&input, "head")?;
                        let original = command(head);
                        let queued = message(&original)?;
                        ensure!(
                            queued["tag"] == "submit" && queued["prompt"]["id"] == head,
                            "unbound idle prompt"
                        );
                        self.prompt_by(session, reg, &original, &queued["prompt"], intake)?
                    } else {
                        let sender = self.command_sender(session, &turn.input_id, intake)?;
                        ensure!(
                            // The owner was checked when it was stored.
                            control::by_session(&turn.input_id, &sender)
                                || if input["tag"] == "create" {
                                    sender == reg.owner
                                } else {
                                    sender.signed_in()
                                },
                            "unbound start"
                        );
                        sender.by()
                    };
                    // Never upgrade an unasked start because someone joined
                    // the queue. A repeat of a refused person wake is also
                    // automatic, even though their text still goes first.
                    by = if input["tag"] == "idle_wake" && turn.input_id.ends_with("/notice") {
                        account_authority::By::Unasked
                    } else {
                        asked
                    };
                    Action::Start
                }
                "write_prompt" => {
                    ensure!(self.db.read_with(|tx| Ok(tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM service_runs WHERE session=? AND epoch=? AND exited=0)",
                        (session,epoch),|row|row.get::<_,bool>(0))?))?, "not accepted: worker exited");
                    let prompt = &data["prompt"];
                    let name = string(prompt, "prompt")?;
                    ensure!(prompt["text_id"] == name, "wrong text reference");
                    let original = command(name);
                    let input = message(&original)?;
                    let source = if input["tag"] == "create" {
                        &input["first"]
                    } else {
                        &input["prompt"]
                    };
                    ensure!(source["id"] == name, "unbound prompt");
                    by = self.prompt_by(session, reg, &original, source, intake)?;
                    // Also covers a queue inherited from an earlier service.
                    // Only the creation command may await its first worker.
                    if self.paid_api(reg) {
                        ensure!(
                            by == account_authority::By::Person
                                && (original == turn.input_id
                                    || original == command(&reg.creation)),
                            "not accepted: a queue cannot start a paid API prompt"
                        );
                    }
                    let action =
                        self.prompt_action(session, &original, string(source, "text")?, intake)?;
                    item = Some(original);
                    action
                }
                "stop" => {
                    let input = message(&turn.input_id)?;
                    ensure!(input["tag"] == "stop", "unexpected stop");
                    let id = command(string(&input, "prompt")?);
                    let ledger::Status::Recorded(a, Outcome::Written(_)) =
                        self.prompt_status(session, &id)?
                    else {
                        bail!("not running")
                    };
                    ensure!(
                        data["running"] == a.attempt_id && a.epoch == epoch,
                        "wrong stop target"
                    );
                    let sender = self.command_sender(session, &turn.input_id, intake)?;
                    let asked = control::by_session(&turn.input_id, &sender);
                    ensure!(
                        sender == reg.owner || sender.signed_in() || asked,
                        "unbound stop"
                    );
                    // It ends a turn for the owner of both.
                    by = if asked {
                        account_authority::By::Person
                    } else {
                        sender.by()
                    };
                    Action::Cancel
                }
                _ => bail!("unsupported effect"),
            };
            (epoch, action)
        };
        // A worker event may advance a previously queued prompt. Authorize
        // the original command, never the event or a Pack-supplied label.
        if matches!(action, Action::Start | Action::Prompt(_))
            && self.person_only(&reg.provider, Some(&reg.digest))
        {
            let source = item.as_deref().unwrap_or(&turn.input_id);
            let person = if let Some(i) = intake.filter(|i| i.id == source) {
                i.caller.signed_in()
            } else {
                self.db
                    .read_with(|tx| machine::person_command(tx, session, source))?
            };
            ensure!(person, "person required");
        }
        if reg.owner.automated() && !matches!(action, Action::Cancel) {
            ensure!(
                by == account_authority::By::Program
                    && matches!(action, Action::Start | Action::Prompt(_)),
                "unapproved automation action"
            );
            self.automation_input(
                session,
                reg,
                item.as_deref().unwrap_or(&turn.input_id),
                &action,
            )?;
        }
        Ok(Checked {
            by,
            reference: AttemptRef {
                attempt_id: id.clone(),
                session: session.into(),
                epoch,
            },
            action,
            item,
        })
    }

    pub(super) fn validate_effect(
        &self,
        session: &str,
        turn: &a::Turn,
        reg: &Registration,
        intake: Option<&Intake>,
    ) -> Result<Option<String>> {
        Ok(self.check(session, turn, reg, intake)?.item)
    }

    // Only an unambiguous rejection in the original Machine frame may
    // cross a hold. Option IDs and labels have no intrinsic meaning.
    pub(crate) fn is_denial(&self, r: &machine_link::Request) -> Result<bool> {
        let Action::Permission {
            request, option, ..
        } = &r.action
        else {
            return Ok(false);
        };
        let session = &r.attempt.session;
        let candidate = self
            .reserve(session)?
            .filter(|c| c.request() == r)
            .context("stale answer")?;
        let input = self.message(session, &candidate.item)?;
        let sequence = input["sequence"].as_u64().context("missing question")?;
        let attempt: String = self.db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT attempt FROM service_begin JOIN service_runs USING(session,worker)
             WHERE session=? AND epoch=? AND exited=0 ORDER BY position DESC LIMIT 1",
                (session, r.attempt.epoch),
                |row| row.get(0),
            )?)
        })?;
        let q = self.recorded_question(session, &attempt, sequence)?;
        ensure!(q.request_id == *request, "wrong question");
        let mut matches = q.options.iter().filter(|o| o.option_id == *option);
        Ok(matches!(
            matches.next().and_then(|o| o.kind.as_deref()),
            Some("reject_once" | "reject_always")
        ) && matches.next().is_none())
    }

    // A create with text already owns the start effect. Its later write
    // belongs to the readiness delivery in the ledger, but service_ops
    // binds that exact write to the original person's command at commit.
    fn person_effect(
        &self,
        session: &str,
        provider: &str,
        effect: &a::Effect,
        item: &str,
    ) -> Result<bool> {
        use rusqlite::OptionalExtension;
        self.db.read_with(|tx| {
            if effect.kind != "write_prompt"
                || !matches!(
                    provider,
                    "grok"
                        | "codex-deepseek"
                        | "deepseek-harness"
                        | "matrix-pi-deepseek"
                        | "claude-deepseek"
                        | "matrix-pi-openai"
                )
            {
                return machine::person_command(tx, session, item);
            }
            let source: Option<String> = tx
                .query_row(
                    "SELECT id FROM service_ops WHERE session=? AND attempt=?",
                    (session, &effect.effect_id),
                    |r| r.get(0),
                )
                .optional()?;
            match source {
                Some(id) => machine::person_command(tx, session, &id),
                None => Ok(false),
            }
        })
    }

    /// Each sweep includes effects from earlier turns, even after a restart.
    pub fn reserve(&self, session: &str) -> Result<Option<Reservation>> {
        if !self.owns(session)? {
            return Ok(None);
        }
        let ending = self.pending_end(session)?;
        if let Some((_, id, _)) = &ending
            && self.withdraw_unused(session, id)?
        {
            return Ok(None);
        }
        if ending.is_none()
            && self.db.read_with(|tx| {
                Ok(machine::view(tx, session)?.is_some_and(|v| v.crashed && !v.exited))
            })?
        {
            return Ok(None);
        }
        let blocked = self.blocked(session)?;
        let actor = if ending.is_some() {
            format!("end:{session}")
        } else {
            key(session)
        };
        let mut cursor = 0;
        let mut oldest = None;
        let pending = 'scan: loop {
            let batch = self.db.unclaimed(cursor, 64)?;
            if batch.is_empty() {
                break oldest;
            }
            for p in batch {
                cursor = p.cursor;
                if ending.is_none()
                    && !blocked
                    && oldest.is_none()
                    && p.actor.strip_prefix("steer:") == Some(session)
                    && self.pending_steer(&p.effect.effect_id)?.is_some()
                {
                    oldest = Some(p);
                    continue;
                }
                if p.actor != actor {
                    continue;
                }
                if let Some((_, id, _)) = &ending {
                    if p.effect.effect_id == *id {
                        break 'scan Some(p);
                    }
                } else if p.effect.kind == "stop" {
                    break 'scan Some(p);
                } else if !blocked && oldest.is_none() {
                    oldest = Some(p);
                }
            }
        };
        let Some(pending) = pending else {
            return Ok(None);
        };
        let actor = pending.actor;
        let turn = self
            .db
            .read(&actor, Some(pending.revision))?
            .context("missing turn")?;
        let effect = &pending.effect;
        ensure!(
            turn.proposal.effects.first() == Some(effect),
            "wrong stored effect"
        );
        let reg = self.registration(session)?;
        if matches!(effect.kind.as_str(), "start_worker" | "write_prompt")
            && self.workspace_reason(session, &reg)?.is_some()
        {
            return Ok(None);
        }
        if matches!(
            effect.kind.as_str(),
            "start_worker" | "write_prompt" | "answer_permission"
        ) && (self.check_provider(&reg).is_err() || self.login_block(session, &reg)?.is_some())
        {
            return Ok(None);
        }
        if matches!(effect.kind.as_str(), "start_worker" | "write_prompt")
            && self.person_only(&reg.provider, Some(&reg.digest))
        {
            // The first prompt leaves after the worker's own event. Its
            // command is what a person sent, not that event.
            let person = if self.only_person(&reg) {
                let source = person_send::source(effect, &pending.item)?;
                self.db
                    .read_with(|tx| machine::person_command(tx, session, &source))?
            } else {
                self.person_effect(session, &reg.provider, effect, &pending.item)?
            };
            if !person {
                return Ok(None);
            }
        }
        if effect.kind == "start_worker" && self.call_withdrawn(session)? {
            // It no longer asks anyone for a place.
            if self
                .runtime
                .lock()
                .unwrap()
                .waiting
                .remove(session)
                .is_some()
            {
                self.changed(session);
            }
            return Ok(None);
        }
        if effect.kind == "start_worker" {
            let gate = (self.gate)(session);
            let open = matches!(gate, StartGate::Open);
            // A timed wait can end while the Machine is away. No delivery
            // event will tell the viewer to refresh in that case.
            let mut rt = self.runtime.lock().unwrap();
            let changed = if open {
                rt.gates.remove(session).is_some()
            } else {
                let kind = std::mem::discriminant(&gate);
                rt.gates
                    .insert(session.into(), kind)
                    .is_some_and(|old| old != kind)
            };
            drop(rt);
            if changed {
                self.changed(session);
            }
            if !open {
                if self.only_person(&reg) {
                    self.forget_send(session);
                }
                return Ok(None);
            }
        }
        // An unavailable provider holds only its own launch. Keep sweeping
        // other sessions and let an already-running worker finish.
        let _pin = if effect.kind == "start_worker" {
            let Ok(pin) = self.provider(&reg) else {
                return Ok(None);
            };
            Some(pin)
        } else {
            None
        };
        let drain = if effect.kind == "end_cancel" {
            self.db.read_with(|tx| {
                Ok(machine::view(tx, session)?
                    .filter(|v| v.crashed || v.unreachable || v.turn.is_none())
                    .map(|v| v.end_epoch()))
            })?
        } else {
            None
        };
        let checked = if effect.kind == "steer" {
            ensure!(
                effect.class == EffectClass::NeverRepeat && actor == format!("steer:{session}"),
                "invalid steer effect"
            );
            let Some((reference, action)) = self.pending_steer(&effect.effect_id)? else {
                return Ok(None);
            };
            if reference.session != session
                || !self.steer_allowed(session, &reg)?
                || !self.steer_current(session, &reference.attempt_id, reference.epoch)?
            {
                return Ok(None);
            }
            Checked {
                by: self.steer_by(&effect.effect_id)?,
                reference,
                action,
                item: None,
            }
        } else if let Some((epoch, id, _)) = &ending {
            ensure!(
                matches!(effect.kind.as_str(), "end_worker" | "end_cancel")
                    && effect.class == EffectClass::NeverRepeat,
                "wrong control"
            );
            Checked {
                by: if id.starts_with(automations::UNUSED) {
                    account_authority::By::Program
                } else {
                    account_authority::By::Person
                },
                reference: AttemptRef {
                    session: session.into(),
                    epoch: *epoch,
                    attempt_id: id.clone(),
                },
                action: if effect.kind == "end_cancel" && drain.is_none() {
                    Action::Cancel
                } else {
                    Action::Hibernate
                },
                item: None,
            }
        } else {
            self.check(session, &turn, &reg, None)?
        };
        let source = checked.item.as_deref().unwrap_or(&turn.input_id);
        if !self.person_send_open(session, &reg, &checked.action, source) {
            return Ok(None);
        }
        let first_byte = (self.only_person(&reg)
            && matches!(checked.action, Action::Start | Action::Prompt(_)))
        .then(|| self.first_byte(session, source));
        // A withdrawal or reorder can win even after admission preview.
        // Never spend a person's wake on a different queue head.
        let first_byte = if checked.action == Action::Start
            && turn.input_id.starts_with("command:idle-wake/")
            && turn.input_id.ends_with("/person")
        {
            let service = self.clone();
            let caller = session.to_owned();
            let input = self.message(session, &turn.input_id)?;
            let head = string(&input, "head")?.to_owned();
            Some(crate::http::Browser(Arc::new(move || {
                first_byte.as_ref().is_none_or(|gate| (gate.0)())
                    && service
                        .latest(&caller)
                        .is_ok_and(|(_, state)| state["cursor"]["queue"][0] == head)
            })))
        } else {
            first_byte
        };
        // Journal::claim_with allocates the authoritative number and rolls
        // back if the preview is stale.
        let number = self
            .db
            .read_with(|tx| self.db.next_number(tx, &self.scope))?;
        let attempt = a::Attempt {
            session: checked.reference.session,
            epoch: checked.reference.epoch,
            attempt_id: checked.reference.attempt_id,
            number,
        };
        Ok(Some(Reservation {
            first_byte,
            request: machine_link::Request {
                attempt,
                action: checked.action,
            },
            actor,
            item: pending.item,
            target: if let Some((_, _, worker)) = &ending {
                Some(drain.unwrap_or_else(|| worker.clone()))
            } else if effect.kind == "stop" {
                Some(string(&serde_json::from_str(&effect.payload)?, "running")?.into())
            } else {
                None
            },
            by: checked.by,
            scope: self.scope.clone(),
            db: self.db.clone(),
        }))
    }

    /// The ledger settles and enqueues the actor input atomically.
    pub fn record_result(&self, attempt: &a::Attempt, outcome: &Outcome) -> Result<()> {
        if waiting(outcome) {
            return Ok(());
        }
        self.db.settle_with(&self.scope, attempt, outcome, |tx, _| {
            calls_notice::outcome(tx, attempt, outcome, (self.now)())
        })
    }
}

impl Joined {
    /// Re-read the ledger on every wake. Never queue an attempt or a payload here.
    /// The oldest unclaimed effect sets each session's place in this sweep.
    pub fn pending_sessions(&self) -> Result<Vec<String>> {
        let mut seen = std::collections::BTreeSet::new();
        let mut sessions = Vec::new();
        let mut cursor = 0;
        loop {
            let page = self.db.unclaimed(cursor, 64)?;
            if page.is_empty() {
                return Ok(sessions);
            }
            for row in page {
                cursor = row.cursor;
                if let Some((_, id)) = row.actor.split_once(':')
                    && !self.mine(id, "send")
                {
                    continue;
                }
                let (session, eligible) = if let Some(id) = row.actor.strip_prefix("end:") {
                    (id, self.pending_end(id).map(|v| v.is_some()))
                } else if let Some(id) = row.actor.strip_prefix("steer:") {
                    (
                        id,
                        self.pending_steer(&row.effect.effect_id)
                            .map(|p| p.is_some()),
                    )
                } else if let Some(id) = row.actor.strip_prefix("session:") {
                    (
                        id,
                        if row.effect.kind == "stop" {
                            Ok(true)
                        } else {
                            self.blocked(id).map(|v| !v)
                        },
                    )
                } else {
                    continue;
                };
                match eligible {
                    Ok(true) if seen.insert(session.to_owned()) => {
                        sessions.push(session.to_owned())
                    }
                    Err(_) => self.dispatch_status(session, true)?,
                    _ => {}
                }
            }
        }
    }

    /// One coalescing wake for the dispatcher. A read failure also wakes it
    /// so it can surface the error without misreporting an empty queue.
    pub(super) fn check_pending(&self) {
        if !matches!(self.db.unclaimed(0,1),Ok(page) if page.is_empty()) {
            self.dispatch.notify_one();
        }
    }

    /// The connection owner also rechecks pending_sessions on reconnect.
    pub async fn wait_pending(&self) -> Result<Vec<String>> {
        self.dispatch.notified().await;
        self.pending_sessions()
    }

    /// For the trusted host after review of all copies. The floor is a
    /// verified upper bound supplied by the host, never taken from a request.
    pub fn release_after_review(&self, caller: &Caller, floor: u64) -> Result<()> {
        let Caller::Person { subject } = caller else {
            bail!("person required")
        };
        restored::release(&self.db, subject, floor, (self.now)())?;
        self.check_pending();
        Ok(())
    }
}

// Only assistant text can share a dispatcher wake. Each frame is still
// committed and acknowledged by the link before it reads the next one.
pub(crate) fn chunk(event: &machine_wire::RuntimeEvent) -> bool {
    matches!(event, machine_wire::RuntimeEvent::Update {update, ..}
        if update["sessionUpdate"] == "agent_message_chunk")
}

impl Joined {
    /// Wake the single account dispatcher after inventory or an admission change.
    /// A wake never supplies a payload or grants permission to write.
    pub fn wake_dispatch(&self) {
        self.dispatch.notify_one();
    }

    async fn next_wake(&self) {
        tokio::select! {
            _ = self.dispatch.notified() => {},
            _ = async {
                self.chunks.notified().await;
                tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            } => {},
        }
    }

    async fn dispatch_one<L: machine_link::Ledger>(
        &self,
        link: &machine_link::Link<L>,
        session: &str,
        held: bool,
        bind: &impl Fn(&machine_link::Request) -> bool,
    ) -> Result<()> {
        let Some(candidate) = self.reserve(session)? else {
            return Ok(());
        };
        if held && !matches!(candidate.request.action, Action::Cancel | Action::Hibernate) {
            return Ok(());
        }
        use timings::runtime::{ResultCode, Stage};
        let start = matches!(candidate.request.action, Action::Start);
        let timing = self
            .traces
            .as_ref()
            .filter(|_| start || matches!(candidate.request.action, Action::Prompt(_)))
            .and_then(|t| {
                Some((
                    t,
                    t.attempt(
                        session,
                        &candidate.item,
                        &candidate.request.attempt.attempt_id,
                    )?,
                ))
            });
        let since = std::time::Instant::now();
        let bound = bind(candidate.request());
        if start && let Some((t, j)) = &timing {
            let code = if bound {
                ResultCode::Ok
            } else {
                ResultCode::Waiting
            };
            if j.first(Stage::Bind, code) {
                t.emit(Some(j), Stage::Bind, code, since);
            }
        }
        if !bound {
            return Ok(());
        }
        let id = candidate.request.attempt.attempt_id.clone();
        let action = candidate.request.action.clone();
        let sending = std::time::Instant::now();
        let result = candidate.send(link).await;
        if let Some((t, j)) = &timing {
            let code = match &result {
                Ok(Outcome::Written(_)) => ResultCode::Ok,
                Ok(Outcome::Unknown(_)) => ResultCode::Unknown,
                Ok(r) if waiting(r) => ResultCode::Waiting,
                _ => ResultCode::Error,
            };
            let stage = if start { Stage::Start } else { Stage::Delivery };
            if j.first(stage, code) {
                t.emit(Some(j), stage, code, sending);
            }
            if !matches!(code, ResultCode::Waiting) {
                t.emit(Some(j), Stage::Dispatch, code, since);
                if let Some(at) = j.start {
                    t.interval(Some(j), Stage::Queue, code, at, since);
                }
            }
        }
        let result = result?;
        if !waiting(&result) {
            self.person_send_used(session, &action, &result);
        }
        if !waiting(&result) && self.db.attempt(&id)?.is_some() {
            self.wake_dispatch();
        }
        Ok(())
    }

    /// Run once per joined account. The host keeps the same link across sockets.
    /// Finish the current bounded write before observing shutdown.
    pub async fn dispatch_until<R: MachineRoute>(
        &self,
        link: &machine_link::Link<MachineJournal<R>>,
        stop: tokio::sync::watch::Receiver<bool>,
    ) -> Result<()> {
        self.dispatch_bound(link, stop, |_| true, &Default::default())
            .await
    }

    /// The same loop with the host's binding of each start.
    #[cfg(feature = "claude-open")]
    pub async fn dispatch_with<R: MachineRoute>(
        &self,
        link: &machine_link::Link<MachineJournal<R>>,
        stop: tokio::sync::watch::Receiver<bool>,
        bind: impl Fn(&machine_link::Request) -> bool,
    ) -> Result<()> {
        self.dispatch_bound(link, stop, bind, &Default::default())
            .await
    }

    pub(crate) async fn dispatch_bound<L: machine_link::Ledger>(
        &self,
        link: &machine_link::Link<L>,
        mut stop: tokio::sync::watch::Receiver<bool>,
        bind: impl Fn(&machine_link::Request) -> bool,
        outgoing: &tokio::sync::RwLock<()>,
    ) -> Result<()> {
        let started = (self.now)();
        while !*stop.borrow() && stop.has_changed().is_ok() {
            if !self.db.needs_review() {
                let _permit = tokio::select! {
                    biased;
                    _ = stop.changed() => return Ok(()),
                    permit = outgoing.read() => permit,
                };
                self.begin_pass();
                let pending = self.recover((self.now)()).await;
                self.whole("recover", &pending);
                let pending = pending?;
                self.recovered();
                // A timeout can finish More without another incoming frame.
                let reports = link
                    .flush_reports()
                    .map_err(|_| anyhow::anyhow!("account reports pending"));
                self.whole("reports", &reports);
                reports?;
                self.whole("edits", &self.expire_edits().await);
                self.whole("wake", &self.wake_queues().await);
                if self.offers.automations {
                    self.whole("automations", &self.automation_tick().await);
                }
                if self.offers.schedule_draft {
                    self.whole("timers", &self.fire_due(started).await);
                }
                self.whole("refresh", &self.after_refresh());
                self.whole("again", &self.start_again().await);
                self.whole("reload", &self.reload_ready().await);
                let sessions = self.pending_sessions();
                self.whole("sessions", &sessions);
                let sessions = sessions?;
                let mut waiting = Vec::new();
                for session in sessions {
                    if *stop.borrow() || stop.has_changed().is_err() {
                        return Ok(());
                    }
                    let held = pending.binary_search(&session).is_ok();
                    let failed = match self.dispatch_one(link, &session, held, &bind).await {
                        Ok(()) if held => continue,
                        done => done.is_err(),
                    };
                    let told = self.dispatch_status(&session, failed);
                    self.whole("status", &told);
                    told?;
                    if !failed {
                        waiting.push(session);
                    }
                }
                self.whole("heal", &self.heal_dispatch(&pending));
                self.sleep_workers(link, &waiting);
                self.end_pass();
            }
            tokio::select! {
                _ = stop.changed() => {},
                _ = self.next_wake() => {},
                // Time-based admission and due inputs can change without I/O.
                _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => {},
            }
        }
        Ok(())
    }
}

#[tokio::test(start_paused = true)]
async fn words_share_sweeps_but_a_command_wakes_immediately() -> Result<()> {
    use futures_util::FutureExt;
    use tokio::time::{Duration, advance};
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
    let service = Joined::new(db, Arc::default(), "fixture".into());
    let mut sweeps = 0;
    let mut wake = Box::pin(service.next_wake());
    for _ in 0..100 {
        service.chunks.notify_one();
        if wake.as_mut().now_or_never().is_some() {
            sweeps += 1;
            wake = Box::pin(service.next_wake());
        }
        advance(Duration::from_millis(1)).await;
    }
    assert_eq!(sweeps, 2);
    service.wake_dispatch();
    assert!(wake.now_or_never().is_some());
    Ok(())
}

/// The link knows no outcome, and the Machine's report arrives between two
/// calls of the dispatcher. That is a result, not a failed dispatch.
#[test]
fn a_report_of_the_machine_wins_over_an_unknown_outcome() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
    let written = Outcome::Written(a::Written {
        tag: a::WrittenTag::Written,
    });
    let unknown = Outcome::Unknown(a::Unknown {
        tag: a::UnknownTag::Unknown,
    });
    for n in 0..300 {
        let (actor, id) = (format!("session:s{n}"), format!("e{n}"));
        let input = serde_json::from_value(json!({"tag":"message","payload":"x"}))?;
        db.accept(&actor, "one", &input)?;
        db.commit(serde_json::from_value(json!({
            "actor":actor,"input_id":"one","source_pos":1,"expected_rev":0,
            "proposal":{"state":"{}","log":[],"messages":[],"timers":[],"effects":[
                {"effect_id":id,"kind":"write_prompt","class":"never_repeat","payload":"p"}]}
        }))?)?;
        let target = a::AttemptRef {
            session: format!("s{n}"),
            epoch: 1,
            attempt_id: id.clone(),
        };
        let attempt = db.claim("scope", &actor, Some("one"), &target)?.0;
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|threads| -> Result<()> {
            let report = threads.spawn(|| {
                start.wait();
                db.settle("scope", &attempt, &written)
            });
            start.wait();
            let found = record(&db, "scope", &attempt, unknown.clone())?;
            assert!(found == unknown || found == written);
            report.join().expect("the report")
        })?;
        assert!(
            db.attempt(&id)?
                .is_some_and(|(_, _, o)| o.as_ref() == Some(&written))
        );
    }
    Ok(())
}

#[test]
fn a_pass_ends_a_mark_whose_failure_is_over() -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
    Joined::install_events(&db)?;
    let service = Joined::new(db, Arc::default(), "fixture".into());
    let marked = || Ok::<_, anyhow::Error>(service.dispatch_error("s")?.is_some());
    service.begin_pass();
    service.dispatch_status("s", true)?;
    service.heal_dispatch(&[])?;
    assert!(marked()?, "it failed in this pass");
    service.begin_pass();
    service.heal_dispatch(&["s".into()])?;
    assert!(marked()?, "it is still held");
    service.heal_dispatch(&[])?;
    assert!(!marked()?);
    Ok(())
}
