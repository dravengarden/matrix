//! A person starts a session again whose worker is dead: it reported its own
//! crash, but its process still runs and keeps its place. The wish is stored
//! first, then the worker ends with its proof, then the ordinary Resume runs.
//! A kill between two steps repeats none of them.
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

pub(super) fn ending(tx: &Transaction<'_>, s: &str, v: &View) -> Result<bool> {
    Ok(tx.kept_row(
        "SELECT EXISTS(SELECT 1 FROM service_ends WHERE session=? AND epoch=?)",
        (s, v.binding.epoch),
        |r| r.get(0),
    )?)
}

pub(super) fn wished(tx: &Transaction<'_>, s: &str) -> Result<bool> {
    Ok(tx.kept_row(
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
            let mut view = machine::view(tx, s)?.filter(dead);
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
            tx.execute(
                "INSERT INTO service_reviews VALUES(?,?,'resume',?)",
                (s, &q.operation, &by),
            )?;
            tx.execute(
                "INSERT OR REPLACE INTO service_again VALUES(?,?,?,?)",
                (
                    s,
                    v.binding.epoch,
                    &q.operation,
                    serde_json::to_vec(caller)?,
                ),
            )?;
            Ok(())
        })?;
        self.changed(s);
        self.wake_dispatch();
        Ok(true)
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
        let (view, ends, trashed, pause_mark) = self.db.read_with(|tx| {
            let mark = Some(pause_mark::through(tx, s, Some(op))?);
            pause_mark::check(tx, s, mark.as_deref())?;
            let view = machine::view(tx, s)?.filter(|v| v.binding.epoch == epoch);
            let ends = view.as_ref().map(|v| ending(tx, s, v)).transpose()?;
            Ok((
                view,
                ends == Some(true),
                manage::trashed(tx, s)?.is_some(),
                mark,
            ))
        })?;
        let Some(v) = view.filter(|_| !trashed) else {
            return Ok(false);
        };
        // Retire wishes left by earlier versions without ending or starting anything.
        if self.only_person(&self.registration(s)?) {
            return Ok(false);
        }
        let gate = (self.gate)(s);
        if matches!(
            gate,
            StartGate::AccountHold | StartGate::LoginPending | StartGate::LoginLost
        ) {
            return Ok(false);
        }
        if !v.exited {
            if ends {
                return Ok(true);
            }
            if !dead(&v) {
                return Ok(false);
            }
            let ended = self.end_worker(
                &caller,
                &EndWorker {
                    tag: EndWorkerTag::EndWorker,
                    operation: format!("again-end/{op}"),
                    session: s.into(),
                    attempt_id: self.latest_target(s, &v)?,
                },
            );
            // The Machine can report in between. Then the wish stays and the
            // next pass looks at what is true now.
            if ended.is_err() && self.db.read_with(|tx| machine::view(tx, s))?.as_ref() != Some(&v)
            {
                bail!(CHANGED);
            }
            ended?;
            return Ok(true);
        }
        if self.finishing_end(s)? || !matches!(gate, StartGate::Open) {
            return Ok(true);
        }
        let request = Request::Resume(Resume {
            tag: ResumeTag::Resume,
            operation: format!("again/{op}"),
            pause_mark,
            session: s.into(),
        });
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
            crate::execution::wish(tx, s)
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
        let (view, ends, wish) = self.db.read_with(|tx| {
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
            Ok((view, ends, wished(tx, s)?))
        })?;
        self.describe_states(row, view.as_ref())?;
        let Some(v) = view else { return Ok(()) };
        let cursor = &state["cursor"];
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
