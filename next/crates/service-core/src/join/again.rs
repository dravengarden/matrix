//! A person starts a session again whose worker is dead: it reported its own
//! crash, but its process still runs and keeps its place. The wish is stored
//! first, then the worker ends with its proof, then the ordinary Resume runs.
//! A kill between two steps repeats none of them.
//! The next message of a person is such a wish too, and Send now. One message
//! starts the session once: if that fails, it waits for the next one.
use super::*;
use machine_link::View;
use rusqlite::{OptionalExtension, Transaction};

pub(super) const RELEASE: &str =
    "not accepted: the account is on hold, look at it with the provider first";

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_again(session TEXT PRIMARY KEY,epoch INTEGER NOT NULL,operation TEXT NOT NULL,caller BLOB NOT NULL) STRICT;",
    )?;
    Ok(())
}

/// The End that a Resume writes for a dead worker.
pub(super) fn end_of_dead(epoch: u64) -> String {
    format!("dead:{epoch}")
}

/// Neither a missing worker nor one whose identity is in doubt.
pub(super) fn dead(v: &View) -> bool {
    v.crashed && !v.exited && !v.unreachable && !v.worker_fault && v.binding.worker.is_some()
}

/// The repeated Send now of a wish, see `again`.
const SEND: &str = "again-send.";
const MESSAGE: &str = "again-message.";
/// A wish made by a message. It is also the token of an End, which older
/// services read again, so it has their form and length.
pub(super) fn by_message(prompt: &str) -> String {
    format!("{MESSAGE}{prompt}")
}

/// Whether the worker surely got every prompt or surely did not, and did all
/// that it began. What may have been sent waits for a person's decision.
pub(super) fn certain(tx: &Transaction<'_>, s: &str, v: &View) -> Result<bool> {
    use a::Outcome::{Unknown, Written};
    if v.uncertain_effect || v.uncertain_sequence.is_some() {
        return Ok(false);
    }
    let mut stmt = tx.prepare(
        "SELECT action,outcome FROM attempts JOIN link_targets ON id=attempt_id
         WHERE destination=? AND epoch=? AND reviewed=0",
    )?;
    let mut rows = stmt.query((s, v.binding.epoch))?;
    let mut started = false;
    while let Some(row) = rows.next()? {
        let outcome: Option<Vec<u8>> = row.get(1)?;
        let outcome = outcome.map(|o| a::decode::<a::Outcome>(&o)).transpose()?;
        match serde_json::from_slice(&row.get::<_, Vec<u8>>(0)?)? {
            machine_link::Action::Start => started |= matches!(outcome, Some(Written(_))),
            machine_link::Action::Prompt(_) if matches!(outcome, None | Some(Unknown(_))) => {
                return Ok(false);
            }
            _ => {}
        }
    }
    Ok(started)
}

/// Its provider refused the login. Only a newer one starts it again by itself
/// (`renewed`), or the Resume of a person.
pub(super) fn refused_login(tx: &Transaction<'_>, s: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM service_reviews
         WHERE session=? AND input_id GLOB 'codex-held:*')",
        [s],
        |r| r.get(0),
    )?)
}

/// The same, or its process is gone as well.
fn crashed(v: &View) -> bool {
    dead(v) || (v.crashed && anyway::gone(v))
}

/// Whether its worker failed and with it all that it did.
pub(super) fn over(tx: &Transaction<'_>, s: &str) -> Result<bool> {
    Ok(machine::view(tx, s)?
        .is_some_and(|v| crashed(&v) || v.exited || (anyway::gone(&v) && v.turn.is_none())))
}

/// A turn of this epoch without an end has none to come.
pub(super) fn cut_off(tx: &Transaction<'_>, s: &str, epoch: u64) -> Result<bool> {
    Ok(machine::view(tx, s)?.is_some_and(|v| v.binding.epoch > epoch || v.exited || crashed(&v)))
}

/// The receipt also fixes which Pause and Stop the person knew.
pub(super) fn wish(
    tx: &Transaction<'_>,
    s: &str,
    v: &View,
    op: &str,
    caller: &Principal,
) -> Result<()> {
    // Without a wish the message waits for Resume.
    if op.len() > 128 {
        return Ok(());
    }
    tx.execute(
        "INSERT INTO service_reviews VALUES(?,?,'resume',?)",
        (s, op, receipt::Control::Resume.encode(caller)?),
    )?;
    tx.execute(
        "INSERT OR REPLACE INTO service_again VALUES(?,?,?,?)",
        (s, v.binding.epoch, op, serde_json::to_vec(caller)?),
    )?;
    Ok(())
}

pub(super) fn ending(tx: &Transaction<'_>, s: &str, v: &View) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM service_ends WHERE session=? AND epoch=?)",
        (s, v.binding.epoch),
        |r| r.get(0),
    )?)
}

pub(super) fn wished(tx: &Transaction<'_>, s: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM service_again WHERE session=?)",
        [s],
        |r| r.get(0),
    )?)
}

pub(super) fn drop_wish(tx: &Transaction<'_>, s: &str) -> Result<()> {
    tx.execute("DELETE FROM service_again WHERE session=?", [s])?;
    Ok(())
}

pub(super) fn unclaimed_prompt<'a>(
    tx: &Transaction<'_>,
    s: &str,
    state: &'a Value,
) -> Result<Option<(&'a str, &'a str)>> {
    let cursor = &state["cursor"];
    let (Some(prompt), Some(attempt)) = (cursor["current"].as_str(), cursor["attempt_id"].as_str())
    else {
        return Ok(None);
    };
    // The parent of a call is told that its prompt was not sent. The notice
    // of a call has a rule of its own.
    if !matches!(cursor["phase"].as_str(), Some("writing" | "uncertain"))
        || prompt.starts_with("notice:")
        || !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM service_ops WHERE session=?1 AND id=?2 AND attempt=?3)
 AND NOT EXISTS(SELECT 1 FROM attempts WHERE attempt_id=?3)
 AND NOT EXISTS(SELECT 1 FROM agent_calls WHERE child=?1)",
            (s, command(prompt), attempt),
            |r| r.get::<_, bool>(0),
        )?
    {
        return Ok(None);
    }
    Ok(Some((prompt, attempt)))
}

/// A prompt that no writer ever claimed goes back to the head of the queue
/// when its worker ends. The state of the Pack and the prompt's receipt.
pub(super) fn unsent(
    tx: &Transaction<'_>,
    s: &str,
    state: &mut Value,
) -> Result<Option<(String, String)>> {
    let Some((prompt, attempt)) = unclaimed_prompt(tx, s, state)? else {
        return Ok(None);
    };
    let Some(queue) = state["cursor"]["queue"]
        .as_array()
        .filter(|q| q.len() < 128)
    else {
        return Ok(None);
    };
    let found = (command(prompt), attempt.to_owned());
    let mut queue = queue.clone();
    queue.insert(0, json!(prompt));
    let cursor = state["cursor"].as_object_mut().context("missing cursor")?;
    cursor.insert("queue".into(), json!(queue));
    cursor.insert("phase".into(), json!("ready"));
    cursor.remove("current");
    cursor.remove("attempt_id");
    // A waiting prompt has no attempt. The next one gets its own.
    for p in state["prompts"].as_array_mut().into_iter().flatten() {
        if command(p["id"].as_str().unwrap_or_default()) == found.0
            && let Some(p) = p.as_object_mut()
        {
            p.remove("attempt_id");
        }
    }
    Ok(Some(found))
}

/// Of one commit with the exit. The writer loses its claim or this fails.
pub(super) fn requeue(tx: &Transaction<'_>, s: &str, op: &str, attempt: &str) -> Result<()> {
    ensure!(
        tx.execute(
            "UPDATE service_ops SET attempt=NULL WHERE session=? AND id=? AND attempt=?3
 AND NOT EXISTS(SELECT 1 FROM attempts WHERE attempt_id=?3)",
            (s, op, attempt),
        )? == 1,
        CHANGED
    );
    Ok(())
}

/// What happened to the agent and what comes next.
fn failure(
    v: &View,
    wish: bool,
    sure: bool,
    ends: bool,
    queued: u64,
    cursor: &Value,
) -> Option<(IssueState, &'static str)> {
    use IssueState::{Held, Waiting};
    if anyway::gone(v) && !v.crashed {
        // The link settles it. An End that a person asked for is answered first.
        return (!ends).then_some(if v.turn.is_some() {
            (Waiting, if cursor["stop_id"].is_string() {
                "Stop is kept. The Machine came back without the agent's process. If it does not report within a minute, the turn ends."
            } else {
                "The Machine came back without the agent's process. If it does not report within a minute, this turn is interrupted."
            })
        } else if wish {
            (Waiting, "The Machine came back without the agent's process. If it does not report within a minute, it starts again and gets your message.")
        } else if sure {
            (Waiting, "The Machine came back without the agent's process. Send a message to start it again.")
        } else {
            (Waiting, "The Machine came back without the agent's process. Nobody knows whether it got the last message. Check the conversation before sending it again.")
        });
    }
    if !crashed(v) || v.uncertain_sequence.is_some() || v.uncertain_effect {
        return None;
    }
    Some(if wish && !dead(v) {
        (
            Waiting,
            "The agent crashed and its process is gone. If it does not report within a minute, it starts again and gets your message.",
        )
    } else if wish {
        (
            Waiting,
            "The agent crashed. It starts again and then gets your message.",
        )
    } else if !sure {
        return None;
    } else if queued > 0 {
        (
            Held,
            "The agent crashed and the queued messages wait. Press Send now on one of them, or Resume to go on with the first.",
        )
    } else {
        (Held, "The agent crashed. Send a message to start it again.")
    })
}

impl Joined {
    fn latest_target(&self, s: &str, v: &View) -> Result<String> {
        self.db
            .read_with(|tx| anyway::latest(tx, s, v))?
            .context("missing worker target")
    }

    /// Takes the person's Resume of a dead worker. False: it is an ordinary one.
    pub(super) fn resume_dead(&self, caller: &Principal, q: &Resume) -> Result<bool> {
        let s = &q.session;
        ensure!(caller.signed_in(), "person required");
        let by = receipt::Control::Resume.encode(caller)?;
        let (known, view) = self.db.read_with(|tx| {
            let known = tx
                .query_row(
                    "SELECT principal FROM service_reviews WHERE session=? AND operation=?",
                    (s, &q.operation),
                    |r| r.get::<_, Vec<u8>>(0),
                )
                .optional()?;
            let mut view = machine::view(tx, s)?.filter(|v| dead(v) || anyway::gone(v));
            // Somebody has asked for its end already. The ordinary Resume waits for it.
            if let Some(v) = &view
                && ending(tx, s, v)?
            {
                view = None;
            }
            Ok((known, view))
        })?;
        if let Some(prior) = known {
            ensure!(prior == by, "operation conflict");
            return Ok(true);
        }
        let Some(v) = view else { return Ok(false) };
        ensure!(
            !self.only_person(&self.registration(s)?),
            "not accepted: end the crashed worker and press Resume after it exits"
        );
        ensure!(!self.db.needs_review(), "review required");
        ensure!(
            !matches!((self.gate)(s), StartGate::AccountHold),
            "{RELEASE}"
        );
        self.latest_target(s, &v)?;
        self.db.write_with(|tx| {
            shelved::open(tx, s)?;
            pause_mark::check(tx, s, q.pause_mark.as_deref())?;
            ensure!(machine::view(tx, s)?.as_ref() == Some(&v), CHANGED);
            wish(tx, s, &v, &q.operation, caller)
        })?;
        self.changed(s);
        self.wake_dispatch();
        Ok(true)
    }

    /// The failed worker of a session which a person's message may start again.
    pub(super) fn revives(
        &self,
        tx: &Transaction<'_>,
        s: &str,
        reg: &Registration,
    ) -> Result<Option<View>> {
        let failed = machine::view(tx, s)?.filter(|v| {
            v.binding.account == self.scope
                && (dead(v) || anyway::gone(v) || (v.exited && !v.missing_conversation()))
        });
        let Some(v) = failed else { return Ok(None) };
        if self.only_person(reg)
            || self.paid_api(reg)
            || matches!(
                (self.gate)(s),
                StartGate::AccountHold | StartGate::LoginPending | StartGate::Held
            )
            || clearing::waits(tx, s)?
            || waking::pending(tx, s)?.is_some()
            || refused_login(tx, s)?
        {
            return Ok(None);
        }
        Ok(certain(tx, s, &v)?.then_some(v))
    }

    /// Of one commit with the text, or with Send now. What waited before the
    /// worker failed waits on: as in the old Matrix, only an empty queue lets a
    /// message start the session, and Send now names the one that goes first.
    pub(super) fn revive(
        &self,
        tx: &Transaction<'_>,
        s: &str,
        i: &Intake,
        state: &str,
    ) -> Result<()> {
        let send = matches!(i.edit, Some(Request::SendNow(_)));
        if !(send || i.submits())
            || !i.caller.signed_in()
            || i.create
            || i.restart.is_some()
            || i.order.late
            || i.notice.is_some()
            || i.call.is_some()
            || i.control.is_some()
            || wished(tx, s)?
            || (!send
                && (pausing::mark(tx, s)?.is_some()
                    || queue_lease::current(tx, s, (self.now)())?.is_some()))
        {
            return Ok(());
        }
        let state: Value = serde_json::from_str(state)?;
        let cursor = &state["cursor"];
        let failed =
            cursor["phase"] == "cold" && cursor["stopped"] == true && state["normal_idle"] != true;
        if !failed && machine::view(tx, s)?.is_none_or(|v| v.exited) {
            return Ok(());
        }
        let Some(v) = self.revives(tx, s, &i.registration)? else {
            return Ok(());
        };
        let op = i.id.strip_prefix("command:").context("invalid command")?;
        if send {
            return wish(tx, s, &v, &format!("{SEND}{op}"), &i.caller);
        }
        let waiting = cursor["queue"].as_array().into_iter().flatten();
        let first = unclaimed_prompt(tx, s, &state)?.map(|(prompt, _)| json!(prompt));
        if waiting.chain(&first).any(|id| id != op) {
            return Ok(());
        }
        wish(tx, s, &v, &by_message(op), &i.caller)
    }

    /// One step of every stored wish. An account that is held meanwhile ends
    /// the wish, so its release starts nothing by itself.
    pub(super) async fn start_again(&self) -> Result<()> {
        let wishes = self.db.read_with(|tx| {
            let mut q = tx.prepare("SELECT session,epoch,operation,caller FROM service_again")?;
            Ok(q.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, u64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Vec<u8>>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        for (s, epoch, op, caller) in wishes {
            if !self.mine(&s, "again") {
                continue;
            }
            // Nobody knows who wished it. Like a failed one it ends here, and a
            // dead worker asks for the next Resume by itself.
            let done = match apart::read_principal(&caller) {
                Ok(caller) => self.again(&s, epoch, &op, caller).await,
                Err(e) => {
                    self.apart::<()>(&s, "again", Err(e));
                    Ok(false)
                }
            };
            match done {
                Ok(true) => {}
                Err(e) if matches!(e.to_string().as_str(), BUSY | CHANGED) => {}
                Ok(false) | Err(_) => {
                    let dropped = self.db.write_with(|tx| drop_wish(tx, &s));
                    self.apart(&s, "again", dropped);
                    self.changed(&s);
                }
            }
        }
        Ok(())
    }

    /// Whether the wish still waits.
    async fn again(&self, s: &str, epoch: u64, op: &str, caller: Principal) -> Result<bool> {
        let (view, ends, trashed, pause_mark, read, login) = self.db.read_with(|tx| {
            let mark = Some(pause_mark::through(tx, s, Some(op))?);
            pause_mark::check(tx, s, mark.as_deref())?;
            let view = machine::view(tx, s)?.filter(|v| v.binding.epoch == epoch);
            let ends = view.as_ref().map(|v| ending(tx, s, v)).transpose()?;
            Ok((
                view.clone(),
                ends == Some(true),
                manage::trashed(tx, s)?.is_some(),
                mark,
                match &view {
                    Some(v) => v.exited || anyway::drained(tx, s, v)?,
                    None => true,
                },
                refused_login(tx, s)?,
            ))
        })?;
        let Some(v) = view.filter(|_| !trashed) else {
            return Ok(false);
        };
        // Retire wishes left by earlier versions without ending or starting anything.
        if self.only_person(&self.registration(s)?) {
            return Ok(false);
        }
        // The message can arrive before the end of the turn is read, which says
        // whether the provider refused the login.
        if op.starts_with(MESSAGE) || op.starts_with(SEND) {
            if login {
                return Ok(false);
            }
            if !read {
                return Ok(true);
            }
        }
        let gate = (self.gate)(s);
        if matches!(
            gate,
            StartGate::AccountHold | StartGate::LoginPending | StartGate::LoginLost
        ) {
            return Ok(false);
        }
        if !v.exited {
            if ends || anyway::gone(&v) {
                return Ok(true);
            }
            if !dead(&v) {
                return Ok(false);
            }
            self.end_worker(
                &caller,
                &EndWorker {
                    tag: EndWorkerTag::EndWorker,
                    operation: format!("again-end/{op}"),
                    session: s.into(),
                    attempt_id: self.latest_target(s, &v)?,
                },
            )?;
            return Ok(true);
        }
        if self.finishing_end(s)? || !matches!(gate, StartGate::Open) {
            return Ok(true);
        }
        let request = if let Some(sent) = op.strip_prefix(SEND) {
            let sent = self.message(s, &command(sent))?;
            Request::SendNow(SendNow {
                tag: SendNowTag::SendNow,
                operation: format!("again/{op}"),
                session: s.into(),
                prompt: sent["prompt"].as_str().context("missing prompt")?.into(),
                wrap: None,
            })
        } else {
            Request::Resume(Resume {
                tag: ResumeTag::Resume,
                operation: format!("again/{op}"),
                pause_mark,
                session: s.into(),
            })
        };
        Box::pin(self.accept_with(caller, &request, None, None, None)).await?;
        Ok(false)
    }

    /// Ends a dead worker without a word to its provider. An action of which
    /// nobody knows the end needs a person.
    pub(super) fn end_dead(&self, s: &str) -> Result<bool> {
        let (view, ends) = self.db.read_with(|tx| {
            let view = machine::view(tx, s)?.filter(dead);
            let ends = view.as_ref().map(|v| ending(tx, s, v)).transpose()?;
            Ok((view, ends == Some(true)))
        })?;
        let Some(v) = view
            .filter(|v| !ends && !v.uncertain_effect && v.uncertain_sequence.is_none())
            .filter(|v| v.binding.account == self.scope)
        else {
            return Ok(false);
        };
        let operation = end_of_dead(v.binding.epoch);
        let q = EndWorker {
            tag: EndWorkerTag::EndWorker,
            operation: operation.clone(),
            session: s.into(),
            attempt_id: self.latest_target(s, &v)?,
        };
        self.enqueue_end(&q, &v, operation, |tx| {
            ensure!(!ending(tx, s, &v)?, "worker changed");
            Ok(())
        })?;
        Ok(true)
    }

    /// Whether a dead worker may leave its place to a session that waits.
    /// While the account is held, nobody has looked at it yet.
    pub(super) fn abandoned(&self, s: &str) -> Result<bool> {
        Ok(matches!(
            (self.gate)(s),
            StartGate::Open | StartGate::Spacing | StartGate::Brake | StartGate::CrashUntil(_)
        ) && !self.db.read_with(|tx| wished(tx, s))?)
    }

    /// The person's Trash also sends a dead worker away, held or not.
    pub(super) fn trash_dead(&self, caller: &Principal, q: &Trash) -> Result<()> {
        let s = &q.session;
        let (view, ends, trashed) = self.db.read_with(|tx| {
            let view = machine::view(tx, s)?.filter(dead);
            let ends = view.as_ref().map(|v| ending(tx, s, v)).transpose()?;
            Ok((view, ends == Some(true), manage::trashed(tx, s)?.is_some()))
        })?;
        let Some(v) = view.filter(|_| trashed && !ends) else {
            return Ok(());
        };
        self.end_worker(
            caller,
            &EndWorker {
                tag: EndWorkerTag::EndWorker,
                operation: format!("trash-end/{}", q.operation),
                session: s.clone(),
                attempt_id: self.latest_target(s, &v)?,
            },
        )?;
        Ok(())
    }

    /// What the page offers. A session that wakes with its next prompt needs
    /// no Resume, and neither does one whose start was refused.
    pub(super) fn describe_again(&self, row: &mut Summary, state: &Value) -> Result<()> {
        let session = row.session.clone();
        let s = &session;
        if row.trashed_ms.is_some() {
            return Ok(());
        }
        let reg = self.registration(s)?;
        let (view, ends, wish, sure, forced, login) = self.db.read_with(|tx| {
            let view = machine::view(tx, s)?;
            let ends = match &view {
                Some(v) => ending(tx, s, v)?,
                None => false,
            };
            // The Pack took the head out of its queue before the worker died.
            // Count it while it still awaits a writer, never after a possible send.
            if view.as_ref().is_some_and(dead) && unclaimed_prompt(tx, s, state)?.is_some() {
                row.queued += 1;
            }
            let (sure, forced) = match &view {
                Some(v) => (
                    self.revives(tx, s, &reg)?.is_some(),
                    anyway::closed(tx, s, &v.end_epoch())?,
                ),
                None => (false, false),
            };
            Ok((
                view,
                ends,
                wished(tx, s)?,
                sure,
                forced,
                refused_login(tx, s)?,
            ))
        })?;
        self.describe_states(row, view.as_ref())?;
        let Some(v) = view else { return Ok(()) };
        let cursor = &state["cursor"];
        row.cut = if crashed(&v) {
            Some(Cut::Crashed)
        } else if v.exited
            && cursor["epoch"] == v.binding.epoch
            && cursor["phase"] == "cold"
            && v.turn.is_some()
        {
            Some(if forced && !v.crashed {
                Cut::Interrupted
            } else {
                Cut::Crashed
            })
        } else {
            None
        };
        // The reason of a refused login says more than that the agent is gone.
        let told = login && !wish && v.turn.is_none();
        if let Some((state, reason)) = failure(&v, wish, sure, ends, row.queued, cursor)
            && !told
        {
            let known = |id: &str| {
                id == format!("worker:{}", v.binding.epoch)
                    || (anyway::gone(&v)
                        && (sure || wish || v.turn.is_some())
                        && id != "floor"
                        && !id.starts_with("execution:"))
            };
            if row.issue.as_ref().is_none_or(|i| known(&i.input_id)) {
                row.issue = Some(InputIssue {
                    input_id: format!("worker:{}", v.binding.epoch),
                    state,
                    reason: reason.into(),
                });
            }
        }
        let stopped = v.exited
            && cursor["phase"] == "cold"
            && cursor["stopped"] == true
            && state["normal_idle"] != true
            && !self.rested(s)?
            && !v.missing_conversation()
            && matches!(row.start, Start::Ready(_));
        // End anyway seals the synthetic epoch even when the Pack still
        // describes the unresolved launch. Never infer exit from absence.
        let sealed = v.exited
            && matches!(row.start, Start::Unknown(_))
            && !v.missing_conversation()
            && cursor["epoch"] == v.binding.epoch
            && self
                .db
                .read_with(|tx| anyway::closed(tx, s, &v.end_epoch()))?;
        let asks = stopped || sealed || (dead(&v) && !ends);
        let gate = (asks || row.queued > 0 || !v.exited).then(|| (self.gate)(s));
        // A prompt queued before the idle exit has no new start effect yet.
        // The old worker's written start does not describe this pending wake.
        if v.exited
            && row.queued > 0
            && row.paused.is_none()
            && state["normal_idle"] == true
            && matches!(row.start, Start::Ready(_))
            && self.db.read_with(|tx| {
                Ok(
                    Self::confirmed_idle(tx, s)?
                        && waking::pending(tx, s)? == Some(v.binding.epoch),
                )
            })?
        {
            row.start = gate.and_then(view::gated_start).unwrap_or_else(|| {
                Start::Pending(Pending {
                    tag: PendingTag::Waiting,
                    reason: "Waiting to restart after hibernation.".into(),
                })
            });
        }
        if matches!(gate, Some(StartGate::AccountHold)) {
            let reasons = self
                .db
                .read_with(|tx| super::end::hold_reasons(tx, &self.account_scope()))?;
            row.holds = (!reasons.is_empty()).then_some(reasons);
        }
        row.again = if wish {
            Some(Again::Going)
        } else if !asks {
            None
        } else if matches!(
            gate,
            Some(StartGate::AccountHold | StartGate::LoginPending | StartGate::LoginLost)
        ) {
            Some(Again::Held)
        } else {
            Some(Again::Offered)
        };
        Ok(())
    }
}
