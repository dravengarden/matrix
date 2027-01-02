//! A person's decision to close a missing worker never proves prompt delivery.
//! Inventory is checked under the link lock through the Journal commit.
use super::*;
use machine_link::{Action, View};
use rusqlite::{OptionalExtension, Transaction};
use transcript::Stream;

pub(super) fn closed(tx: &Transaction<'_>, s: &str, w: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM service_forced_ends WHERE session=? AND worker=?)",
        (s, w),
        |r| r.get(0),
    )?)
}

pub(super) fn latest(tx: &Transaction<'_>, s: &str, v: &View) -> Result<Option<String>> {
    let mut stmt = tx.prepare(
        "SELECT id,action FROM attempts INDEXED BY link_runs JOIN link_targets ON id=attempt_id
        WHERE destination=? AND epoch=? AND reviewed=0 ORDER BY number DESC",
    )?;
    let mut rows = stmt.query((s, v.binding.epoch))?;
    while let Some(row) = rows.next()? {
        if matches!(
            serde_json::from_slice(&row.get::<_, Vec<u8>>(1)?)?,
            Action::Prompt(_) | Action::Start
        ) {
            return Ok(Some(row.get(0)?));
        }
    }
    Ok(None)
}

pub(super) fn delivery_reason(v: &View) -> &'static str {
    match v.end_refusal.as_deref() {
        Some("session has background work in progress") => {
            "Prompt delivery unknown. Do not resend. Reload queues End without stopping background work. Let that work finish or stop it yourself. After the worker exits, Reload again to resume waiting messages."
        }
        Some("session has queued prompts" | "session is busy" | "session is starting") => {
            "Prompt delivery unknown. Do not resend. Reload queues End until the worker is idle. If the worker stays stuck, ask the operator to check it. After exit, Reload again to resume waiting messages."
        }
        _ => {
            "Prompt delivery unknown. Check the conversation and workspace. Do not resend. Reload requests End when the worker is idle. After it exits, Reload again to resume waiting messages."
        }
    }
}

// A reconnect can miss the launch before even its first snapshot. Preserve
// the reservation and attempt for late evidence. Absence is not an exit.
fn missing_start(tx: &Transaction<'_>, v: &View) -> Result<bool> {
    let b = &v.binding;
    if matches!(b.launch.provider.as_str(), "codex" | "antigravity")
        && let Some(id) = machine::start_id(tx, b)?
        && let Some(r) = machine::receipt(tx, &b.account, &id)?
    {
        return Ok(!r.reviewed && matches!(r.outcome, a::Outcome::Unknown(_)));
    }
    Ok(false)
}

/// Its Machine is back without it. The link ends its run after a minute, or the
/// worker reports again. Only for the providers whose lost starts it settles.
pub(super) fn gone(v: &View) -> bool {
    v.unreachable
        && !v.exited
        && !v.worker_fault
        && v.binding.worker.is_some()
        && !v.uncertain_effect
        && v.uncertain_sequence.is_none()
        && matches!(v.binding.launch.provider.as_str(), "codex" | "antigravity")
}

/// Every event of this worker that arrived is processed.
pub(super) fn drained(tx: &Transaction<'_>, s: &str, v: &View) -> Result<bool> {
    let p = Stream::new(s, &v.end_epoch())?.position(tx)?;
    Ok(p.received == v.position && p.through == v.position)
}

/// The start of a worker that attached after its launch was settled as not
/// done. It was never given a prompt.
pub(super) fn late_worker(tx: &Transaction<'_>, v: &View) -> Result<Option<String>> {
    if v.exited || v.worker_fault || v.turn.is_some() || v.binding.worker.is_none() {
        return Ok(None);
    }
    let Some(id) = machine::start_id(tx, &v.binding)? else {
        return Ok(None);
    };
    Ok(machine::receipt(tx, &v.binding.account, &id)?
        .is_some_and(|r| !r.reviewed && matches!(r.outcome, a::Outcome::NotWritten(_)))
        .then_some(id))
}

impl Joined {
    /// Launches without a worker whose end nobody has told. The Machine may
    /// settle them, see `settle_absent`. So are bound workers that their Machine
    /// came back without. An End that waits for the Machine is answered first.
    pub(super) fn lost_starts(&self) -> Result<Vec<String>> {
        self.db.read_with(|tx| {
            let mut stmt =
                tx.prepare("SELECT session FROM service_runs r WHERE exited=0
                 AND NOT EXISTS(SELECT 1 FROM service_ends e WHERE e.session=r.session AND e.epoch=r.epoch
                   AND e.effect NOT GLOB 'end:idle:*'
                   AND NOT EXISTS(SELECT 1 FROM attempts WHERE attempt_id=e.effect))")?;
            let mut lost = Vec::new();
            for s in stmt.query_map([], |r| r.get::<_, String>(0))? {
                let s = s?;
                if let Some(v) = machine::seen(tx, &s)?
                    && v.binding.account == self.scope
                    && !v.exited
                    && !v.worker_fault
                    && ((v.binding.worker.is_none() && missing_start(tx, &v)?)
                        || (v.unreachable
                            && (gone(&v) || late_worker(tx, &v)?.is_some())
                            && drained(tx, &s, &v)?))
                {
                    lost.push(s);
                }
            }
            Ok(lost)
        })
    }

    /// The end of a run whose worker is gone. What it was doing is over, and a
    /// prompt of which nobody knows the delivery stays unknown. Nothing that
    /// waits leaves by it, except what a person sent to the idle agent while
    /// its Machine was away.
    pub(super) fn lose(&self, v: &View) -> Result<()> {
        let s = &v.binding.launch.session_id;
        let owner = self.registration(s)?.owner;
        self.db.write_with(|tx| {
            if machine::view(tx, s)?.as_ref() != Some(v) || !gone(v) || !drained(tx, s, v)? {
                return Ok(());
            }
            // It was told to sleep and its Machine did not say that it did.
            tx.execute(
                "INSERT OR IGNORE INTO service_hibernated
                 SELECT session,worker,effect,?4 FROM service_ends
                 WHERE session=?1 AND epoch=?2 AND worker=?3 AND effect GLOB 'end:idle:*'",
                (s, v.binding.epoch, v.end_epoch(), v.position),
            )?;
            finish_hibernation(tx, v)?;
            if machine::view(tx, s)?.as_ref() != Some(v) {
                return Ok(());
            }
            close(tx, s, &format!("lost:{s}:{}", v.binding.epoch), v, false)?;
            let state: Value = Journal::read_in(tx, &key(s), None)?
                .map_or(Ok(Value::Null), |t| serde_json::from_str(&t.proposal.state))?;
            if owner.signed_in()
                && v.turn.is_none()
                // Nothing leaves after an accepted Stop or End.
                && state["cursor"]["stopped"] != true
                && !again::ended_by_decision(tx, s, v)?
                && !again::wished(tx, s)?
                && pausing::mark(tx, s)?.is_none()
                && again::certain(tx, s, v)?
                && !again::refused_login(tx, s)?
                && let Some((prompt, _)) = again::unclaimed_prompt(tx, s, &state)?
                && Self::command_sender_in(tx, s, &command(prompt))?.signed_in()
            {
                again::wish(tx, s, v, &again::by_message(prompt), &owner)?;
            }
            Ok(())
        })?;
        self.changed(s);
        self.wake_dispatch();
        Ok(())
    }

    /// Whether an End of the current worker can still free its place.
    pub(super) fn end_under_way(&self, tx: &Transaction<'_>, s: &str) -> Result<bool> {
        let Some(v) = machine::view(tx, s)? else {
            return Ok(false);
        };
        let end: Option<String> = tx
            .query_row(
                "SELECT effect FROM service_ends WHERE session=? AND epoch=? AND worker=?",
                (s, v.binding.epoch, v.end_epoch()),
                |r| r.get(0),
            )
            .optional()?;
        Ok(match end {
            Some(id) => !acknowledged(tx, &self.scope, s, &id, &v)?,
            None => false,
        })
    }

    fn missing_control(
        &self,
        tx: &Transaction<'_>,
        session: &str,
        end: &str,
    ) -> Result<Option<InputIssue>> {
        if let Some(reg) = Self::registration_in(tx, session)?
            && self.allows_forced_end(&reg)
            && matches!(
                self.provider_kinds.get(&reg.digest),
                Some(ProviderKind::DeepSeek | ProviderKind::PiOpenAi | ProviderKind::Grok)
            )
        {
            return Ok(Some(InputIssue {
                input_id: format!("worker:missing:confirm:{end}"),
                state: IssueState::Held,
                reason: "Exit is unconfirmed. Ask the operator to verify the old worker has stopped. Only then choose End anyway after 60 seconds and a fresh inventory. Do not resend unknown prompts.".into(),
            }));
        }
        Ok(None)
    }

    pub(super) fn check_end_provider(&self, reg: &Registration, v: &View) -> Result<()> {
        self.check_provider(reg)?;
        ensure!(
            v.binding.launch.provider == reg.provider
                && matches!(
                    self.provider_kinds.get(&reg.digest),
                    Some(
                        ProviderKind::PiOpenAi
                            | ProviderKind::Codex
                            | ProviderKind::Antigravity
                            | ProviderKind::Claude
                            | ProviderKind::DeepSeek
                            | ProviderKind::Grok,
                    )
                ),
            "not accepted: provider not admitted"
        );
        Ok(())
    }

    // Independent of the temporary cutover locks. A missing worker is
    // never proof that Claude has stopped using the login.
    fn allows_forced_end(&self, reg: &Registration) -> bool {
        matches!(
            self.provider_kinds.get(&reg.digest),
            Some(
                ProviderKind::Codex
                    | ProviderKind::Antigravity
                    | ProviderKind::PiOpenAi
                    | ProviderKind::DeepSeek
                    | ProviderKind::Grok
            )
        )
    }

    pub(super) fn missing(&self, workers: &[machine_wire::WorkerSnapshot]) -> Result<()> {
        self.db
            .write_with(|tx| {
                let mut changed = Vec::new();
                for w in workers {
                    super::answers::inventory(tx, &self.scope, w)?;
                }
                super::waking::absent(tx, &self.scope, workers)?;
                let mut stmt = tx.prepare("SELECT session FROM service_runs WHERE exited=0")?;
                for s in stmt.query_map([], |r| r.get::<_, String>(0))? {
                    let s = s?;
                    if let Some(v) = machine::seen(tx, &s)?
                        && !workers.iter().any(|w| w.session_id == s && !v.outruns(w))
                        && v.binding.account == self.scope
                        && (v.binding.worker.is_some() || missing_start(tx, &v)?)
                        && !v.exited
                        && !v.unreachable
                    {
                        let mut next = v.clone();
                        next.unreachable = true;
                        machine::save(tx, Some(&v), &next)?;
                        changed.push(s);
                    }
                }
                Ok(changed)
            })
            .map(|sessions| {
                for s in sessions {
                    self.changed(&s);
                }
            })
    }

    pub(super) fn late(&self, s: &str, w: &str, raw: &str) -> Result<bool> {
        if self.db.read_with(|tx| purge::deleted(tx, s))? {
            return Ok(true);
        }
        if !self.db.read_with(|tx| closed(tx, s, w))? {
            return Ok(false);
        }
        self.db.write_with(|tx| {
            tx.execute(
                "INSERT INTO service_late_events(session,worker,raw) VALUES(?,?,?)",
                (s, w, raw),
            )?;
            Ok(true)
        })
    }

    // The page may ask the Machine to stop this same worker again. The
    // operation is stable across tabs until that particular End is claimed.
    // No signal here can authorize release of the worker or prompt replay.
    fn recovery_end(
        &self,
        tx: &Transaction<'_>,
        s: &str,
        v: &View,
        end: Option<&(String, String)>,
    ) -> Result<Option<InputIssue>> {
        if v.exited
            || v.worker_fault
            || v.turn.is_some()
            || v.binding.worker.is_none()
            || v.uncertain_effect
            || (!v.unreachable && !v.permissions.is_empty())
        {
            return Ok(None);
        }
        let Some(id) = latest(tx, s, v)? else {
            return Ok(None);
        };
        let Some(prompt) = machine::receipt(tx, &self.scope, &id)? else {
            return Ok(None);
        };
        if (!v.unreachable
            && (self.delivery_wait(s, &id)
                || (v.end_refusal.is_some() && !self.defer_end(tx, v, &id)?)))
            || !matches!(prompt.request.action, Action::Prompt(_))
            || !matches!(prompt.outcome, a::Outcome::Unknown(_))
            || prompt.worker != v.binding.worker
        {
            return Ok(None);
        }
        let rev = if let Some((target, effect)) = end {
            if target != &id
                || !effect.starts_with(&format!("end:{s}:"))
                || self
                    .runtime
                    .lock()
                    .unwrap()
                    .ending
                    .get(s)
                    .is_some_and(|f| f.quiet(effect))
                || !machine::receipt(tx, &self.scope, effect)?.is_some_and(|r| {
                    r.request.action == Action::Hibernate
                        && r.worker == v.binding.worker
                        && !r.reviewed
                        && r.request.attempt.epoch == v.binding.epoch
                        && r.request.attempt.session == s
                        && matches!(r.outcome, a::Outcome::Unknown(_) | a::Outcome::Written(_))
                })
            {
                return Ok(None);
            }
            if v.unreachable && acknowledged(tx, &self.scope, s, effect, v)? {
                if let Some(control) = self.missing_control(tx, s, effect)? {
                    return Ok(Some(control));
                }
                return Ok(Some(InputIssue {
                    input_id: format!("worker:missing:{id}"),
                    state: IssueState::Held,
                    reason: if Self::registration_in(tx, s)?
                        .is_some_and(|reg| self.allows_forced_end(&reg))
                    {
                        format!(
                            "Exit is unconfirmed. Do not resend. Ask the operator to reconnect the Machine and verify the old process has stopped. Only then can a signed-in person request End anyway through the API with end_id {effect}, after the missing-worker reply, 60 seconds and a fresh inventory."
                        )
                    } else {
                        "Exit is unconfirmed. Do not resend. Ask the operator to reconnect the Machine and check the old process. If exit is never reported, keep the account held, save the logs and contact the owner for a reviewed recovery. Do not start a replacement.".into()
                    },
                }));
            }
            effect
                .rsplit_once(':')
                .context("End revision")?
                .1
                .parse::<u64>()?
        } else {
            0
        };
        let state = if v.unreachable {
            "Worker is not reachable."
        } else {
            "Worker has not ended."
        };
        Ok(Some(InputIssue {
            input_id: format!("worker:end:{id}:{rev}"),
            state: IssueState::Held,
            reason: format!("{state} {}", delivery_reason(v)),
        }))
    }

    pub(super) fn end_issue(&self, s: &str) -> Result<Option<InputIssue>> {
        self.db.read_with(|tx| {
            let held = |input_id, reason: &str| Some(InputIssue {
                input_id, state: IssueState::Held, reason: reason.into(),
            });
            if let Some(id)=super::waking::unconfirmed(tx,s)? {
                return Ok(held(id,"Worker hibernation is unconfirmed. Prompts are queued until the Machine reports this worker."));
            }
            if let Some(v)=machine::view(tx,s)?.filter(|v|!v.exited)
                && let Some(id)=tx.query_row("SELECT effect FROM service_ends WHERE session=? AND epoch=? AND worker=?
                  AND NOT EXISTS(SELECT 1 FROM attempts WHERE attempt_id=effect)",(s,v.binding.epoch,v.end_epoch()),|r|r.get::<_,String>(0)).optional()? {
                let suspended=super::end::suspended(tx, &self.account_scope())?;
                if !v.unreachable && let Some(n)=v.uncertain_sequence
                    && !v.drain_ack.as_ref().is_some_and(|(effect,seq)|effect==&id && *seq==n) {
                    let option=if suspended {"Account suspension requires End."} else {"Ask the operator for help if you cannot acknowledge this action."};
                    return Ok(held(id,&format!("Action {n} has an uncertain outcome. Check the workspace, then choose End to acknowledge it. {option}")));
                }
                return Ok(held(id,if suspended {
                    "Account suspended. Waiting for the worker to end."
                }else{
                    match v.end_refusal.as_deref() {
                        Some("session has background work in progress") =>
                            "End is queued. Your background work is still running. Let it finish or stop it yourself. If the worker stays stuck, ask the operator to check it. Do not resend the prompt.",
                        Some("session is waiting for a permission decision") =>
                            "End is queued. Check the open question before continuing. Do not resend the prompt.",
                        _ => "End is queued until the worker is idle. Do not resend the prompt. If the worker stays stuck, ask the operator to check it. Waiting messages can resume only after confirmed exit.",
                    }
                }));
            }
            if let Some(v) = machine::view(tx,s)?.filter(|v| !v.exited) {
                let end = tx.query_row(
                    "SELECT target,effect FROM service_ends WHERE session=? AND epoch=? AND worker=?",
                    (s,v.binding.epoch,v.end_epoch()), |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)),
                ).optional()?;
                // The missing-worker reply named the synthetic epoch. It
                // cannot authorize stopping a worker that has since bound.
                if v.binding.worker.is_some() && end.is_none()
                    && let Some(effect) = tx.query_row(
                        "SELECT effect FROM service_ends WHERE session=? AND epoch=?
                         AND worker='unbound-start-'||epoch",
                        (s,v.binding.epoch), |r|r.get::<_,String>(0),
                    ).optional()? {
                    return Ok(held(format!("worker:returned:{effect}"),
                        "The worker returned after End. The message is saved. Check the worker, then choose End again through Reload. Do not resend."));
                }
                if !v.unreachable && end.is_none() && let Some(id) = late_worker(tx, &v)? {
                    return Ok(held(format!("worker:late:{id}"),
                        "A worker started after all. It got no message. End it, then Resume sends the waiting messages."));
                }
                if (v.unreachable || end.is_some())
                    && let Some(issue) = self.recovery_end(tx,s,&v,end.as_ref())? {
                    return Ok(Some(issue));
                }
                if v.unreachable || v.binding.worker.is_none() {
                    if let Some((_, id)) = end {
                        let reason = if !acknowledged(tx,&self.scope,s,&id,&v)? {
                            "Worker is not reachable. Waiting for the Machine to acknowledge End."
                        } else if let Some(control) = self.missing_control(tx,s,&id)? {
                            return Ok(Some(control));
                        } else if Self::registration_in(tx,s)?.is_some_and(|reg|self.allows_forced_end(&reg)) {
                            if v.binding.worker.is_none() {
                                return Ok(held(format!("worker:force:{id}"),
                                    "The Machine found no live worker. After 60 seconds, use Reload to choose End anyway only after checking the worker has stopped. A fresh inventory is required. Do not resend."));
                            }
                            "Worker is not reachable. After 60 seconds and a fresh Machine inventory, choose End anyway only if you accept that the worker may still be running. Unknown prompts stay unknown."
                        } else {
                            "Worker is not reachable. Waiting for confirmed exit. Check the worker with the operator."
                        };
                        return Ok(held(id,reason));
                    }
                    if v.unreachable {
                        let id=latest(tx,s,&v)?.unwrap_or_else(|| format!("worker:{}",v.binding.epoch));
                        if v.binding.worker.is_none() {
                            return Ok(held(id,"Worker start unconfirmed. Wait for the original worker or check its status and choose End through Reload. Do not resend."));
                        }
                        return Ok(held(id,"Worker is not reachable. Waiting for the Machine to confirm worker exit."));
                    }
                } else if let Some((target,effect)) = end {
                    let reason = if effect.starts_with("cancel:") && v.turn.as_ref() == Some(&target) {
                        "Turn cancellation is pending. Check the worker and any open questions. Hibernation waits for the turn to end."
                    } else {
                        "Worker has not ended. Check the running turn, questions and background work before asking to end it again."
                    };
                    return Ok(held(target, reason));
                }
            }
            if let Some((effect,first,last))=tx.query_row(
                "SELECT effect,first,last FROM service_missing_output JOIN service_forced_ends USING(session,worker)
                 WHERE session=? ORDER BY epoch DESC LIMIT 1",[s],
                 |r|Ok((r.get::<_,String>(0)?,r.get::<_,u64>(1)?,r.get::<_,u64>(2)?))).optional()? {
                return Ok(Some(InputIssue{input_id:effect,state:IssueState::Waiting,
                    reason:format!("The last output of this worker may be missing (events {first}..={last}).")}));
            }
            let late=tx.query_row(
                "SELECT id FROM service_late_events WHERE session=? ORDER BY id DESC LIMIT 1",
                [s], |r|r.get::<_,u64>(0),
            ).optional()?;
            Ok(late.map(|id|InputIssue {
                input_id: format!("late:{id}"),
                state: IssueState::Waiting,
                reason:"A closed worker sent a late event. It was recorded and ignored.".into(),
            }))
        })
    }

    pub(super) async fn end_anyway(&self, owner: &Principal, q: &EndAnyway) -> Result<Response> {
        ensure!(matches!(owner, Principal::Person(_)), "person required");
        let s = &q.session;
        let reg = self.registration(s)?;
        let by = receipt::Control::EndAnyway.encode(owner)?;
        let response = Response::Accepted(Accepted {
            tag: AcceptedTag::Accepted,
            session: s.clone(),
            operation: q.operation.clone(),
            start: None,
        });
        let previous = self.db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT input_id,principal FROM service_reviews WHERE session=? AND operation=?",
                (s,&q.operation),|r|Ok((r.get::<_,String>(0)?,r.get::<_,Vec<u8>>(1)?)),
            ).optional()?)
        })?;
        if let Some((id, p)) = previous {
            ensure!(id == q.end_id && p == by, "operation conflict");
            return Ok(response);
        }
        ensure!(!self.db.needs_review(), "review required");
        ensure!(
            self.allows_forced_end(&reg),
            "not accepted: End anyway is unavailable for Claude"
        );
        let check = self
            .absence
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .context("not accepted: Machine offline")?;
        let mut result = None;
        let mut first = true;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let status = check(s, &q.end_id, first, &mut |commit| {
                let r = self.db.write_with(|tx| {
                    let v = machine::view(tx, s)?.context("no matching worker")?;
                    self.check_end_provider(&reg, &v)?;
                    // Without proof of its exit this worker counts as alive.
                    ensure!(
                        !self.only_person(&reg),
                        "not accepted: only the Machine can confirm this end"
                    );
                    ensure!(
                        !v.exited
                            && !v.worker_fault
                            && (v.unreachable || v.binding.worker.is_none())
                            && acknowledged(tx, &self.scope, s, &q.end_id, &v)?,
                        "no matching worker"
                    );
                    ensure!(
                        !tx.query_row(
                            "SELECT EXISTS(SELECT 1 FROM service_ops WHERE session=? AND id=?)",
                            (s, command(&q.operation)),
                            |r| r.get::<_, bool>(0)
                        )?,
                        "operation conflict"
                    );
                    if !commit {
                        return Ok(());
                    }
                    tx.execute(
                        "INSERT INTO service_reviews VALUES(?,?,?,?)",
                        (s, &q.operation, &q.end_id, &by),
                    )?;
                    again::drop_wish(tx, s)?;
                    close(tx, s, &q.end_id, &v, false)
                });
                let ok = r.is_ok();
                if commit || !ok {
                    result = Some(r);
                }
                ok
            });
            if matches!(status, machine_link::InventoryCheck::Finished)
                || tokio::time::Instant::now() >= deadline
            {
                break;
            }
            first = false;
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        result.context("not accepted: End anyway requires a missing-worker reply, 60 seconds and a fresh online inventory without this worker.")??;
        self.wake_dispatch();
        Ok(response)
    }
}

// A missing-worker reply refused this exact End. Once its worker is back,
// withdraw the refused request without interpreting it as an exit.
pub(super) fn reattached(tx: &Transaction<'_>, v: &View) -> Result<()> {
    let s = &v.binding.launch.session_id;
    let Some((id, waiting)) = tx
        .query_row(
            "SELECT effect,proof IS NULL FROM service_ends JOIN link_targets ON id=effect
         WHERE session=? AND epoch=? AND service_ends.worker=? AND action=?",
            (
                s,
                v.binding.epoch,
                v.end_epoch(),
                serde_json::to_vec(&Action::Hibernate)?,
            ),
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)),
        )
        .optional()?
    else {
        return Ok(());
    };
    if waiting {
        // Only a claimed Hibernate can have a reply in flight. Keep at most
        // one return per session and never transfer it to a newer command.
        tx.execute(
            "INSERT OR REPLACE INTO service_end_returns VALUES(?,?)",
            (s, id),
        )?;
        return Ok(());
    }
    withdraw_missing(tx, v, &id)
}

pub(super) fn withdraw_missing(tx: &Transaction<'_>, v: &View, id: &str) -> Result<()> {
    let s = &v.binding.launch.session_id;
    if acknowledged(tx, &v.binding.account, s, id, v)? {
        tx.execute(
            "DELETE FROM service_ends WHERE session=? AND epoch=? AND effect=?",
            (s, v.binding.epoch, id),
        )?;
    }
    Ok(())
}

fn acknowledged(tx: &Transaction<'_>, scope: &str, s: &str, id: &str, v: &View) -> Result<bool> {
    let Some(r) = machine::receipt(tx, scope, id)? else {
        return Ok(false);
    };
    if v.binding.account != scope
        || r.request.attempt.session != s
        || r.request.attempt.epoch != v.binding.epoch
        || r.worker != v.binding.worker
        || r.request.action != Action::Hibernate
        || !matches!(r.outcome, a::Outcome::Unknown(_))
        || r.reviewed
    {
        return Ok(false);
    }
    let proof: Option<String> = tx
        .query_row(
            "SELECT proof FROM service_ends JOIN link_targets ON id=effect
        WHERE session=? AND epoch=? AND service_ends.worker=? AND effect=?",
            (s, v.binding.epoch, v.end_epoch(), id),
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    let Some(raw) = proof else { return Ok(false) };
    Ok(matches!(
        machine_wire::decode_from(machine_wire::FromPeer::Machine,&raw),
        Ok(machine_wire::MachineFrame::Runtime{frame:machine_wire::Frame::CommandAck{
            accepted:false,session_id,command_id,reason:Some(reason),..
        }}) if session_id==s && command_id==id && matches!(reason.as_str(),"session has no live worker"|"no live worker attached for session")
    ))
}

pub(super) fn finish_hibernation(tx: &Transaction<'_>, v: &View) -> Result<()> {
    let s = &v.binding.launch.session_id;
    if !v.exited
        && (v.unreachable || v.crashed)
        && !v.worker_fault
        && let Some(w) = &v.binding.worker
        && let Some(id) = tx
            .query_row(
                "SELECT effect FROM service_hibernated WHERE session=? AND worker=? AND position=?",
                (s, w, v.position),
                |r| r.get::<_, String>(0),
            )
            .optional()?
        && Stream::new(s, w)?.position(tx)?.observed == v.position
    {
        close(tx, s, &id, v, true)?;
    }
    Ok(())
}

/// In the words of the old Matrix.
const GONE: &str = "the agent's process was gone when its Machine came back";

pub(super) fn close(
    tx: &Transaction<'_>,
    s: &str,
    id: &str,
    v: &View,
    confirmed: bool,
) -> Result<()> {
    let epoch_key = v.end_epoch();
    let w = epoch_key.as_str();
    let stream = Stream::new(s, w)?;
    let p = stream.position(tx)?;
    ensure!(
        p.received == v.position
            && (if confirmed {
                p.observed == v.position
            } else {
                p.through == v.position
            }),
        "not accepted: pending worker events"
    );
    // The synthetic terminal occupies the first absent sequence locally.
    // Keep the original Machine range separately across restart and rebinding.
    if !confirmed && p.observed > v.position {
        tx.execute(
            "INSERT INTO service_missing_output VALUES(?,?,?,?)",
            (s, w, v.position + 1, p.observed),
        )?;
    }
    let epoch = v.binding.epoch;
    tx.execute(
        "INSERT INTO service_forced_ends VALUES(?,?,?,?)",
        (s, w, epoch, id),
    )?;
    let mut next = v.clone();
    // An unbound launch gets a local terminal stream only at the
    // person's decision. It has never been a worker on the wire.
    next.binding.worker = Some(w.into());
    next.start_failure = None;
    next.held = true;
    next.exited = true;
    next.permissions.clear();
    next.end_refusal = None;
    next.ready = None;
    next.unreachable = false;
    next.position += 1;
    // Reserve the next slot only after sealing this epoch. This is a local
    // terminal record, attributed to the proof or decision, never sent or
    // acknowledged on the wire. Recovery drains it like an interrupted exit.
    let (state, detail) = if confirmed {
        ("exited", "hibernated".to_owned())
    } else if late_worker(tx, v)?.as_deref() == Some(id) {
        (
            "crashed",
            "The worker came late, got no message and is gone.".to_owned(),
        )
    } else if id.starts_with("lost:") {
        if v.crashed {
            (
                "crashed",
                "the agent's process ended unexpectedly".to_owned(),
            )
        } else if v.turn.is_some() {
            ("crashed", format!("{GONE} — the turn never finished"))
        } else {
            ("exited", GONE.to_owned())
        }
    } else {
        (
            "crashed",
            format!("Service closed by person after {id}. Process exit unconfirmed."),
        )
    };
    let terminal = json!({"type":"runtime","frame":{
        "type":"worker_event","session_id":s,"worker_epoch":w,"runtime_seq":next.position,
        "event":{"event":"status","state":state,"detail":detail}
    }});
    stream.receive(tx, terminal.to_string())?;
    machine::save(tx, Some(v), &next)?;
    let (start, number) = tx.query_row(
        "SELECT id,number FROM attempts JOIN link_targets ON id=attempt_id
        WHERE scope=? AND destination=? AND epoch=? AND action=? ORDER BY number DESC LIMIT 1",
        (
            &v.binding.account,
            s,
            epoch,
            serde_json::to_vec(&Action::Start)?,
        ),
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    machine::queue(
        tx,
        Some((
            v.binding.account.clone(),
            account_authority::Report {
                session: s.into(),
                id: start,
                number,
                what: account_authority::Reported::Ended,
            },
        )),
    )
}
