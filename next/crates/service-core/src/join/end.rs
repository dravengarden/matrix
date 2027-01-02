//! A person's instruction to end one worker is independent of the Pack inbox.
//! The control is single-use. Its acknowledgement never proves process exit.
use super::*;
use machine_link::{Action, View};
use rusqlite::{OptionalExtension, Transaction};

fn target(
    service: &Joined,
    tx: &Transaction<'_>,
    session: &str,
    id: &str,
    active: bool,
) -> Result<View> {
    let scope = service.scope.as_str();
    let v = machine::view(tx, session)?.context("no matching worker")?;
    let r = machine::receipt(tx, scope, id)?.context("no matching worker")?;
    if !v.unreachable && !v.exited {
        let awaiting = super::answers::all_waiting(tx, &v)?;
        // Nobody can answer the question of a dead worker.
        if !v.permissions.is_empty() && !awaiting && !v.crashed {
            anyhow::bail!("not accepted: session is waiting for a permission decision");
        }
        // A person can queue End for a stalled handoff. The Machine link
        // still requires a fresh idle worker before claiming Hibernate.
        let deferred = matches!(r.request.action, Action::Prompt(_))
            && matches!(r.outcome, a::Outcome::Unknown(_))
            && service.defer_end(tx, &v, id)?;
        if let Some(reason) = &v.end_refusal
            && !deferred
            && !(awaiting && reason == "session is waiting for a permission decision")
        {
            anyhow::bail!("not accepted: {reason}");
        }
    }
    // Late prompt or Stop evidence cannot undo a person's request for
    // this worker to end. The original worker and target remain pinned.
    let repeat = !v.exited
        && tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM service_ends
         WHERE session=? AND epoch=? AND worker=? AND target=?)",
            (session, v.binding.epoch, &v.binding.worker, id),
            |row| row.get::<_, bool>(0),
        )?;
    // A dismissed finish is in history, but the Pack still names that
    // prompt as current. Never use an older turn to stop a later one.
    let dismissed = matches!(r.outcome,a::Outcome::Written(_)) && tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM service_end e JOIN service_skips k USING(session)
         WHERE e.session=? AND e.attempt=? AND e.worker=? AND NOT EXISTS
         (SELECT 1 FROM service_begin b WHERE b.session=e.session AND b.worker=e.worker AND b.position>e.position))",
        (session,id,&v.binding.worker),|row|row.get::<_,bool>(0))?;
    let stopping = v.turn.as_deref() == Some(id)
        && tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM attempts JOIN link_targets ON id=attempt_id
         WHERE destination=? AND epoch=? AND worker=? AND turn=? AND action=?
         AND reviewed=0 AND (outcome IS NULL OR outcome=?))",
            (
                session,
                v.binding.epoch,
                &v.binding.worker,
                id,
                serde_json::to_vec(&Action::Cancel)?,
                serde_json::to_vec(&a::Outcome::Unknown(a::Unknown {
                    tag: a::UnknownTag::Unknown,
                }))?,
            ),
            |row| row.get::<_, bool>(0),
        )?;
    ensure!(
        v.binding.account == scope
            && v.binding.epoch == r.request.attempt.epoch
            && r.request.attempt.session == session
            && !r.reviewed
            && (repeat
                || (!v.exited
                    && !v.worker_fault
                    && v.binding.worker.is_none()
                    && r.request.action == Action::Start
                    && matches!(r.outcome, a::Outcome::Unknown(_)))
                || super::anyway::late_worker(tx, &v)?.as_deref() == Some(id)
                || (active && v.turn.as_deref() == Some(id))
                || (!v.exited
                    && !v.worker_fault
                    && v.binding.worker.is_some()
                    && (v.crashed || v.unreachable || v.ready.is_some())
                    && v.turn.as_deref().is_none_or(|t| t == id)
                    && super::anyway::latest(tx, session, &v)?.as_deref() == Some(id))
                || ((active || v.exited)
                    && (dismissed || stopping || matches!(r.outcome, a::Outcome::Unknown(_)))))
            && (r.request.action == Action::Start
                || (matches!(r.request.action, Action::Prompt(_)) && r.worker == v.binding.worker)),
        "no matching worker"
    );
    Ok(v)
}

pub(super) fn exited(tx: &Transaction<'_>, v: &View) -> Result<()> {
    let s = &v.binding.launch.session_id;
    if v.exited
        && let Some(worker) = &v.binding.worker
    {
        // The link reports the launch ending. A prompt without turn_started
        // has its own reservation and needs the same positive exit proof.
        let pending = tx
            .query_row(
                "SELECT target,number FROM service_ends JOIN attempts ON attempt_id=target
             JOIN link_targets ON id=target WHERE session=? AND service_ends.epoch=?
             AND service_ends.worker=? AND action<>? AND reviewed=0 AND reported=0
             AND NOT EXISTS(SELECT 1 FROM service_end WHERE attempt=target)",
                (
                    s,
                    v.binding.epoch,
                    worker,
                    serde_json::to_vec(&Action::Start)?,
                ),
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, u64>(1)?)),
            )
            .optional()?;
        if let Some((id, number)) = pending {
            tx.execute(
                "UPDATE service_ends SET reported=1 WHERE session=? AND epoch=?",
                (s, v.binding.epoch),
            )?;
            machine::queue(
                tx,
                Some((
                    v.binding.account.clone(),
                    account_authority::Report {
                        session: s.clone(),
                        id,
                        number,
                        what: account_authority::Reported::Ended,
                    },
                )),
            )?;
        }
        // An exit before Ready still belongs to this authenticated start.
        tx.execute(
            "UPDATE service_runs SET worker=? WHERE session=? AND epoch=? AND worker IS NULL",
            (worker, s, v.binding.epoch),
        )?;
    }
    Ok(())
}

impl Joined {
    pub(super) fn unreachable_epoch(&self, session: &str) -> Result<Option<u64>> {
        self.db.read_with(|tx| {
            Ok(machine::view(tx, session)?
                .filter(|v| v.unreachable)
                .map(|v| v.binding.epoch))
        })
    }

    /// Candidate for a person's End command. Recheck on command commit.
    pub fn end_target(&self, s: &str) -> Result<Option<String>> {
        if self.db.needs_review() {
            return Ok(None);
        }
        let reg = self.registration(s)?;
        self.db.read_with(|tx| {
            let Some(v) = machine::view(tx, s)? else {
                return Ok(None);
            };
            if v.exited || v.worker_fault || self.check_end_provider(&reg, &v).is_err() {
                return Ok(None);
            }
            let Some(id) = super::anyway::latest(tx, s, &v)? else {
                return Ok(None);
            };
            if target(self, tx, s, &id, false).is_err() {
                return Ok(None);
            }
            Ok(Some(id))
        })
    }

    /// The worker may report while this is decided. Nothing is stored then,
    /// and it is decided again on what is true now.
    pub(super) fn end_worker(&self, owner: &Principal, q: &EndWorker) -> Result<Response> {
        ensure!(matches!(owner, Principal::Person(_)), "person required");
        let now = || self.db.read_with(|tx| machine::view(tx, &q.session));
        for _ in 0..8 {
            let seen = now()?;
            match self.end_once(owner, q) {
                Err(e) if !e.to_string().starts_with("not accepted") && now()? != seen => {}
                done => return done,
            }
        }
        anyhow::bail!("not accepted: the worker changed meanwhile, end it again")
    }

    fn end_once(&self, owner: &Principal, q: &EndWorker) -> Result<Response> {
        let s = &q.session;
        let reg = self.registration(s)?;
        let principal = receipt::Control::EndWorker.encode(owner)?;
        let receipt = || {
            Response::Accepted(Accepted {
                tag: AcceptedTag::Accepted,
                stopping: self.told_stopping(s),
                session: s.clone(),
                operation: q.operation.clone(),
                start: None,
            })
        };
        if let Some((id, by)) = self.db.read_with(|tx| {
            Ok(tx.query_row(
            "SELECT input_id,principal FROM service_reviews WHERE session=? AND operation=?",
            (s,&q.operation),|r|Ok((r.get::<_,String>(0)?,r.get::<_,Vec<u8>>(1)?))).optional()?)
        })? {
            ensure!(id == q.attempt_id && by == principal, "operation conflict");
            return Ok(receipt());
        }
        ensure!(!self.db.needs_review(), "review required");
        let current = self.db.read(&key(s), None)?.context("unknown session")?;
        let state: Value = serde_json::from_str(&current.proposal.state)?;
        let active = state["cursor"]["attempt_id"] == q.attempt_id;
        let v = self
            .db
            .read_with(|tx| target(self, tx, s, &q.attempt_id, active))?;
        let record = |tx: &Transaction<'_>| {
            let v = target(self, tx, s, &q.attempt_id, active)?;
            if v.unreachable || v.binding.worker.is_none() {
                self.check_end_provider(&reg, &v)?;
            }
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
                (s, &q.operation, &q.attempt_id, principal),
            )?;
            crate::execution::wish(tx, s)
        };
        // A new personal decision may acknowledge an existing control, including
        // one created by account protection. Never authorize a different sequence
        // or replace a control that raced this decision and was already claimed.
        if let Some(n) = v.uncertain_sequence
            && !v.exited
            && !v.unreachable
            && let Some((epoch, id, _)) = self.pending_end(s)?
        {
            self.db.write_with(|tx| {
                ensure!(
                    machine::view(tx, s)?.as_ref() == Some(&v) && epoch == v.binding.epoch,
                    "worker changed"
                );
                ensure!(
                    tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM service_ends
                    WHERE session=? AND epoch=? AND worker=? AND target=? AND effect=?
                    AND NOT EXISTS(SELECT 1 FROM attempts WHERE attempt_id=effect))",
                        (s, epoch, v.end_epoch(), &q.attempt_id, &id),
                        |r| r.get::<_, bool>(0)
                    )?,
                    "End changed"
                );
                record(tx)?;
                crate::execution::review(tx, s, &v.end_epoch(), n)?;
                let mut granted = v.clone();
                granted.drain_ack = Some((id, n));
                machine::save(tx, Some(&v), &granted)
            })?;
            self.wake_dispatch();
        } else {
            self.enqueue_end(q, &v, command(&q.operation), record)?;
        }
        Ok(receipt())
    }

    pub(super) fn enqueue_end(
        &self,
        q: &EndWorker,
        v: &View,
        input_id: String,
        check: impl FnOnce(&Transaction<'_>) -> Result<()>,
    ) -> Result<()> {
        let s = &q.session;
        let worker = v.end_epoch();
        let personal = input_id == command(&q.operation);
        let cancel = !v.unreachable && !v.crashed && v.turn.as_ref() == Some(&q.attempt_id);
        let actor = format!("end:{s}");
        let rev = self
            .db
            .read(&actor, None)?
            .map_or(0, |t| t.expected_rev + 1);
        // An automatic End can be withdrawn without changing worker epoch.
        // Bind both its receipt and write to this new End decision.
        let (input_id, id) = if input_id.starts_with("idle:") {
            (
                format!("{input_id}:{}", rev + 1),
                if input_id.starts_with("idle:unused:") {
                    format!("{}{s}:{}", automations::UNUSED, rev + 1)
                } else {
                    format!("end:idle:{s}:{}", rev + 1)
                },
            )
        } else {
            (input_id, format!("end:{s}:{}", rev + 1))
        };
        let (id, kind) = if cancel {
            (format!("cancel:{id}"), "end_cancel")
        } else {
            (id, "end_worker")
        };
        let input = serde_json::to_string(q)?;
        let turn = serde_json::from_value(
            json!({"actor":actor,"expected_rev":rev,"source_pos":rev+1,
            "input_id":input_id,"proposal":{"state":"{}","log":[],"messages":[],"timers":[],
            "answer":{"tag":"accepted"},"effects":[{"effect_id":id,"kind":kind,"class":"never_repeat","payload":input}]}}),
        )?;
        let result = self.db.clone().command_with(
            turn,
            &a::Input::Message(a::Message {
                tag: a::MessageTag::Message,
                payload: input,
            }),
            |tx| {
                let now = machine::view(tx, s)?.context("worker changed")?;
                // More output of the same turn does not change what a person decided.
                let mut more = v.clone();
                if personal {
                    more.position = now.position;
                }
                ensure!(now == more, "worker changed");
                let v = &now;
                check(tx)?;
                if id.starts_with("end:idle:") {
                    tx.execute(
                        "INSERT INTO service_idle_ends VALUES(?,?,?) ON CONFLICT(session)
                         DO UPDATE SET effect=excluded.effect,at_ms=excluded.at_ms",
                        (s, &id, (self.now)()),
                    )?;
                }
                // Repoint only after the prior control has a durable attempt.
                // Its receipt remains available under the original operation.
                ensure!(tx.execute(
                    "INSERT INTO service_ends(session,epoch,worker,target,effect) VALUES(?,?,?,?,?)
                     ON CONFLICT(session,epoch) DO UPDATE SET effect=excluded.effect,worker=excluded.worker,target=excluded.target
                     WHERE ((worker=excluded.worker AND target=excluded.target) OR worker='unbound-start-'||excluded.epoch) AND NOT ?
                     AND EXISTS(SELECT 1 FROM attempts WHERE attempt_id=service_ends.effect)",
                    (s, v.binding.epoch, worker, &q.attempt_id, &id, v.exited),
                )?==1, "worker not resolved");
                if personal && let Some(n)=v.uncertain_sequence {
                    crate::execution::review(tx, s, &v.end_epoch(), n)?;
                    let mut granted=v.clone();
                    granted.drain_ack=Some((id.clone(),n));
                    machine::save(tx,Some(v),&granted)?;
                }
                exited(tx, v)
            },
        )?;
        ensure!(result == a::Commit::Committed, "concurrent change");
        self.wake_dispatch();
        Ok(())
    }

    pub(super) fn end_account_workers(&self, pending: &mut Vec<String>) -> Result<()> {
        let workers=self.db.read_with(|tx|{
            if !suspended(tx, &self.account_scope())? {return Ok(Vec::new())}
            let mut stmt=tx.prepare("SELECT session,body FROM link_views JOIN service_runs r USING(session)
              WHERE r.exited=0 AND NOT EXISTS(SELECT 1 FROM service_ends e WHERE e.session=r.session AND e.epoch=r.epoch)")?;
            Ok(stmt.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Vec<u8>>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        for (s, bytes) in workers {
            if self.end_suspended(&s, &bytes).is_err() {
                self.dispatch_status(&s, true)?;
                pending.push(s);
            }
        }
        Ok(())
    }

    fn end_suspended(&self, s: &str, bytes: &[u8]) -> Result<()> {
        let v: View = serde_json::from_slice(bytes)?;
        if v.binding.account != self.scope
            || v.binding.worker.is_none()
            || v.exited
            || v.uncertain_effect
        {
            return Ok(());
        }
        let target = match &v.turn {
            Some(turn) => turn.clone(),
            None => self
                .db
                .read_with(|tx| super::anyway::latest(tx, s, &v))?
                .context("missing worker target")?,
        };
        let operation = format!("account:{}", v.binding.epoch);
        let q = EndWorker {
            tag: EndWorkerTag::EndWorker,
            operation: operation.clone(),
            session: s.into(),
            attempt_id: target,
        };
        self.enqueue_end(&q, &v, operation, |tx| {
            ensure!(
                suspended(tx, &self.account_scope())?
                    && !tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM service_ends WHERE session=? AND epoch=?)",
                        (s, v.binding.epoch),
                        |r| r.get::<_, bool>(0)
                    )?,
                "suspension changed"
            );
            crate::execution::wish(tx, s)
        })
    }

    // Retire native control results without passing them to the session Pack.
    pub(super) fn drain_control(&self, actor: &str, now: u64) -> Result<()> {
        while let Some((input_id, input)) = self.db.next(actor, now)? {
            ensure!(
                matches!(input, a::Input::EffectResult(_)),
                "unexpected control input"
            );
            let last = self.db.read(actor, None)?.context("missing control")?;
            let rev = last.expected_rev + 1;
            let turn = serde_json::from_value(
                json!({"actor":actor,"expected_rev":rev,"source_pos":rev+1,
                "input_id":input_id,"proposal":{"state":"{}","log":[],"messages":[],"timers":[],"effects":[]}}),
            )?;
            if self.db.clone().commit_with(turn, |_| Ok(()))? != a::Commit::Committed {
                break;
            }
        }
        Ok(())
    }

    // Cancellation and hibernation require distinct never-repeat claims.
    // Once cancellation has a receipt and the turn is over, publish the
    // second control atomically with the worker it belongs to.
    fn after_cancel(&self, session: &str, epoch: u64, cancel: &str, worker: &str) -> Result<()> {
        let actor = format!("end:{session}");
        let rev = self
            .db
            .read(&actor, None)?
            .context("missing End")?
            .expected_rev
            + 1;
        let id = format!("sleep:{cancel}");
        let input = serde_json::to_string(&json!({"session":session,"worker":worker}))?;
        let turn = serde_json::from_value(
            json!({"actor":actor,"expected_rev":rev,"source_pos":rev+1,
            "input_id":id,"proposal":{"state":"{}","log":[],"messages":[],"timers":[],
            "answer":{"tag":"accepted"},"effects":[{"effect_id":id,"kind":"end_worker","class":"never_repeat","payload":input}]}}),
        )?;
        self.db.clone().command_with(
            turn,
            &a::Input::Message(a::Message {
                tag: a::MessageTag::Message,
                payload: input,
            }),
            |tx| {
                let v = machine::view(tx, session)?.context("missing worker")?;
                ensure!(
                    !v.exited
                        && v.binding.epoch == epoch
                        && v.binding.worker.as_deref() == Some(worker)
                        && (v.turn.is_none() || v.unreachable || v.crashed),
                    "worker changed"
                );
                ensure!(
                    tx.execute(
                        "UPDATE service_ends SET effect=? WHERE session=? AND epoch=? AND effect=?",
                        (&id, session, epoch, cancel)
                    )? == 1,
                    "End changed"
                );
                if let Some((source, n)) = &v.drain_ack
                    && source == cancel
                    && v.uncertain_sequence == Some(*n)
                {
                    let mut granted = v.clone();
                    granted.drain_ack = Some((id.clone(), *n));
                    machine::save(tx, Some(&v), &granted)?;
                }
                Ok(())
            },
        )?;
        Ok(())
    }

    // A claimed cancel disappears from the unclaimed sweep. Recover the
    // next step from the durable End even when no other effects are waiting.
    // An unsent cancel can instead have been claimed as the drain itself
    // after a crash. Its ID still starts with cancel but no step follows.
    pub(super) fn continue_ends(&self, pending: &mut Vec<String>) -> Result<()> {
        let controls = self.db.read_with(|tx| {
            let mut stmt = tx.prepare(
                "SELECT e.session,e.epoch,e.effect,e.worker FROM service_runs r
                CROSS JOIN service_ends e USING(session,epoch) CROSS JOIN attempts a ON a.attempt_id=e.effect
                WHERE r.exited=0 AND e.effect GLOB 'cancel:*' AND a.scope=?
                AND NOT EXISTS (SELECT 1 FROM link_targets WHERE id=e.effect AND action=?)",
            )?;
            let mut controls = Vec::new();
            for row in stmt.query_map(
                (&self.scope, serde_json::to_vec(&Action::Hibernate)?),
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, u64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                },
            )? {
                let entry = row?;
                // A view that cannot be read fails below, for this one only.
                if machine::view(tx, &entry.0).map_or(true, |v| {
                    v.is_some_and(|v| {
                        !v.exited && (v.turn.is_none() || v.unreachable || v.crashed)
                    })
                }) {
                    controls.push(entry);
                }
            }
            Ok(controls)
        })?;
        for (session, epoch, id, worker) in controls {
            if self.after_cancel(&session, epoch, &id, &worker).is_err() {
                self.dispatch_status(&session, true)?;
                pending.push(session);
            }
        }
        Ok(())
    }

    // Withdrawal and sending compete for the same unique claim. A writer
    // holding an old reservation cannot send after this transaction.
    pub(super) fn withdraw_end(
        &self,
        s: &str,
        input_id: &str,
        record: impl FnOnce(&Transaction<'_>) -> Result<()>,
    ) -> Result<()> {
        let (epoch, id, _) = self.pending_end(s)?.context("no unsent End")?;
        ensure!(id == input_id, "different End");
        let reference = a::AttemptRef {
            session: s.to_owned(),
            epoch,
            attempt_id: id.clone(),
        };
        let reason = "end-withdrawn";
        self.db.claim_with(
            &self.scope,
            &format!("end:{s}"),
            None,
            &reference,
            |tx, _| {
                ensure!(
                    !suspended(tx, &self.account_scope())?,
                    "account suspension requires End"
                );
                ensure!(
                    tx.execute(
                        "DELETE FROM service_ends WHERE session=? AND epoch=? AND effect=?",
                        (s, epoch, &id)
                    )? == 1,
                    "End changed"
                );
                again::drop_wish(tx, s)?;
                tx.execute(
                    "INSERT INTO service_retired VALUES(?,?,?,?,1)",
                    (&id, s, &id, reason),
                )?;
                record(tx)
            },
        )?;
        self.finish_one(s, &id, reason.into())?;
        self.wake_dispatch();
        Ok(())
    }

    pub(super) fn pending_end(&self, session: &str) -> Result<Option<(u64, String, String)>> {
        self.db.read_with(|tx| {
            let Some(v) = machine::view(tx, session)? else {
                return Ok(None);
            };
            if v.exited {
                return Ok(None);
            }
            Ok(tx.kept_row(
                "SELECT epoch,effect,CASE WHEN effect GLOB 'cancel:*' THEN target ELSE worker END
                 FROM service_ends WHERE session=? AND epoch=? AND worker=?
                 AND NOT EXISTS(SELECT 1 FROM attempts WHERE attempt_id=effect)",
                (session,v.binding.epoch,v.end_epoch()),
                |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))
            ).optional()?)
        })
    }
}

// This is the durable hold set by the host's suspension and policy rules.
// A normal quota hold must never end workers.
pub(super) fn suspended(tx: &Transaction<'_>, scope: &str) -> Result<bool> {
    Ok(hold_reasons(tx, scope)?
        .iter()
        .any(|reason| reason == "end_account_workers"))
}

/// The reasons of the holds of one account, each once.
pub(super) fn hold_reasons(tx: &Transaction<'_>, scope: &str) -> Result<Vec<String>> {
    let bytes: Option<Vec<u8>> = tx
        .query_row("SELECT state FROM snapshots WHERE scope=?", [scope], |r| {
            r.get(0)
        })
        .optional()?;
    let Some(bytes) = bytes else {
        return Ok(Vec::new());
    };
    let state = account_authority::State::read(&bytes).map_err(anyhow::Error::msg)?;
    let reasons: std::collections::BTreeSet<_> =
        state.holds.into_iter().map(|h| h.reason).collect();
    Ok(reasons.into_iter().take(16).collect())
}
