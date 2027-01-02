//! A prompt may arrive between the idle decision and the broker's answer.
//! The queue is the Pack's ordinary queue. Only its wake needs a durable marker.
use super::*;
use rusqlite::{OptionalExtension, Transaction};

pub(super) fn unconfirmed(tx: &Transaction<'_>, s: &str) -> Result<Option<String>> {
    Ok(tx.query_row("SELECT effect FROM service_ends e JOIN service_runs r USING(session,epoch)
        WHERE session=? AND effect GLOB 'end:idle:*' AND (r.exited=0 OR NOT EXISTS(
        SELECT 1 FROM service_hibernated h WHERE h.session=e.session AND h.worker=e.worker AND h.effect=e.effect))",
        [s],|r|r.get(0)).optional()?)
}
/// A worker may take 3 s to stop by itself, its unit 30 s, and the rest of its
/// processes 20 s (`machine_broker/hibernation.rs`). Longer is not normal.
const SLEEP_LIMIT_MS: u64 = 60_000;

/// The Machine reports a hibernation once, perhaps while the line is down.
/// The worker's own exit and a later inventory without it prove the same.
pub(super) fn absent(
    tx: &Transaction<'_>,
    scope: &str,
    workers: &[machine_wire::WorkerSnapshot],
) -> Result<()> {
    let mut stmt = tx.prepare(
        "SELECT session,e.worker,effect FROM service_ends e JOIN service_runs USING(session,epoch)
         JOIN link_targets t ON t.id=effect AND t.worker=e.worker
         WHERE effect GLOB 'end:idle:*' AND exited=1 AND NOT EXISTS(
         SELECT 1 FROM service_hibernated h WHERE h.session=e.session AND h.worker=e.worker)",
    )?;
    let lost = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<Vec<(String, String, String)>>>()?;
    for (s, worker, effect) in lost {
        if let Some(v) = machine::view(tx, &s)?
            && v.binding.account == scope
            && v.exited
            && v.binding.worker.as_deref() == Some(&worker)
            && !workers.iter().any(|w| w.session_id == s)
        {
            tx.execute(
                "INSERT INTO service_hibernated VALUES(?,?,?,?)",
                (&s, worker, effect, v.position),
            )?;
        }
    }
    Ok(())
}
pub(super) fn pending(tx: &Transaction<'_>, s: &str) -> Result<Option<u64>> {
    let waiting = unconfirmed(tx, s)?.is_some() || clearing::waits(tx, s)?;
    Ok(tx.query_row("SELECT epoch FROM service_runs r WHERE session=? AND
        (? OR EXISTS(SELECT 1 FROM service_idle_queue q WHERE q.session=r.session AND q.epoch=r.epoch))",
        (s,waiting),|r|r.get(0)).optional()?)
}

impl Joined {
    /// Every hibernation is unconfirmed until the Machine reports it. That is a
    /// step, and a warning only when it lasts or nobody can report it now.
    /// The line and the runtime have locks of their own, so neither is asked
    /// while the ledger is read.
    pub(super) fn sleep_issue(&self, s: &str) -> Result<Option<InputIssue>> {
        let Some((id, at, missing)) = self.db.read_with(|tx| {
            let Some(id) = unconfirmed(tx, s)? else {
                return Ok(None);
            };
            let at = tx
                .query_row(
                    "SELECT at_ms FROM service_idle_ends WHERE session=? AND effect=?",
                    (s, &id),
                    |r| r.get::<_, u64>(0),
                )
                .optional()?;
            // It came back without this worker, whose end nobody has proved.
            let missing = machine::view(tx, s)?.is_some_and(|v| v.unreachable && !v.exited);
            Ok(Some((id, at, missing)))
        })?
        else {
            return Ok(None);
        };
        // Decided before that table was there: nobody knows how long ago.
        let left = at.map_or(0, |at| {
            SLEEP_LIMIT_MS.saturating_sub((self.now)().saturating_sub(at))
        });
        let late = (left > 0)
            .then(|| tokio::time::Instant::now() + std::time::Duration::from_millis(left));
        self.runtime.lock().unwrap().asleep.insert(s.into(), late);
        let (state, reason) = if self.offline() {
            (
                IssueState::Held,
                "The Machine is disconnected, so it cannot confirm yet that this session went to sleep. Reconnect the Machine if it does not come back by itself.",
            )
        } else if missing {
            (
                IssueState::Held,
                "The Machine does not know this session's worker any more and has not confirmed its hibernation. Wait for that first. If this stays, reconnect the Machine.",
            )
        } else if left == 0 {
            (
                IssueState::Held,
                "Going to sleep takes longer than usual: the Machine has not confirmed it for over a minute. You need to do nothing now. If this stays, reconnect the Machine.",
            )
        } else {
            (
                IssueState::Waiting,
                "The session is going to sleep. A message sent now is kept and wakes it again.",
            )
        };
        Ok(Some(InputIssue {
            input_id: id,
            state,
            reason: reason.into(),
        }))
    }

    /// While its account or usage group is on hold, a prompt stays in the
    /// queue. Handed to the worker's writer, it would keep the worker, and
    /// with it the place another group could use. A provider that only a person
    /// starts never waits here: its release alone must not send anything.
    pub(super) fn held_epoch(&self, s: &str, reg: &Registration) -> Result<Option<u64>> {
        if self.only_person(reg)
            || !matches!((self.gate)(s), StartGate::AccountHold)
            || !self.host_idle(reg)
        {
            return Ok(None);
        }
        let Some(turn) = self.db.read(&key(s), None)? else {
            return Ok(None);
        };
        let state: Value = serde_json::from_str(&turn.proposal.state)?;
        let c = &state["cursor"];
        // A normal idle exit itself sets stopped on the cold cursor. A
        // person's Stop never sets normal_idle and must still require Resume.
        let idle = (c["phase"] == "ready" && c["stopped"] != true)
            || (c["phase"] == "cold"
                && state["normal_idle"] == true
                && self.db.read_with(|tx| Self::confirmed_idle(tx, s))?);
        Ok(
            (idle && c["current"].is_null() && state["restored"] != true)
                .then(|| c["epoch"].as_u64())
                .flatten(),
        )
    }
    /// The queue waits for the release only, and its wake is stored.
    pub(super) fn parked(&self, s: &str) -> Result<bool> {
        Ok(matches!((self.gate)(s), StartGate::AccountHold)
            && self.db.read_with(|tx| pending(tx, s))?.is_some())
    }
    pub(super) async fn wake_queues(&self) -> Result<()> {
        let queues = self.db.read_with(|tx| {
            let mut stmt = tx.prepare("SELECT session,epoch FROM service_idle_queue")?;
            Ok(stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u64>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        for (session, epoch) in queues {
            if self.mine(&session, "wake")
                && let Err(error) = self.wake_queue(&session, epoch).await
                && !matches!(error.to_string().as_str(), BUSY | CHANGED)
            {
                self.dispatch_status(&session, true)?;
            }
        }
        Ok(())
    }
    async fn wake_queue(&self, s: &str, epoch: u64) -> Result<()> {
        if self.blocked(s)? || !matches!((self.gate)(s), StartGate::Open) {
            return Ok(());
        }
        let Some(cold) =
            self.db.read_with(|tx| {
                if unconfirmed(tx, s)?.is_some()
                    || clearing::waits(tx, s)?
                    || pausing::mark(tx, s)?.is_some()
                {
                    return Ok(None);
                }
                let Some(v) = machine::view(tx, s)? else {
                    return Ok(None);
                };
                if v.binding.epoch != epoch || v.binding.account != self.scope || v.worker_fault {
                    return Ok(None);
                }
                if Self::confirmed_idle(tx, s)? {
                    return Ok(Some(true));
                }
                // Never cross a person or account End that replaced the idle one.
                if tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM service_ends WHERE session=? AND epoch=?)",
                    (s, epoch),
                    |r| r.get::<_, bool>(0),
                )? {
                    return Ok(None);
                }
                Ok((!v.unreachable
                    && !v.crashed
                    && !v.exited
                    && v.turn.is_none()
                    && v.ready.is_some())
                .then_some(false))
            })?
        else {
            return Ok(());
        };
        let prior = self.db.read(&key(s), None)?.context("missing queue")?;
        let state: Value = serde_json::from_str(&prior.proposal.state)?;
        let Some(head) = state["cursor"]["queue"][0].as_str() else {
            return Ok(());
        };
        // After a stop only a person's next prompt starts the worker again.
        if cold && state["normal_idle"] != true {
            return Ok(());
        }
        let mut reg = self.registration(s)?;
        if !self.host_idle(&reg) || self.login_block(s, &reg)?.is_some() {
            return Ok(());
        }
        let mut body = json!({"tag":"idle_wake","epoch":epoch,"head":head});
        if cold {
            let Some(start) = self.restart_gate(s, &mut reg)? else {
                return Ok(());
            };
            body["start"] = start;
        }
        self.run_wake(s, reg, &body, epoch, prior.expected_rev, "")
            .await
    }

    /// Only pass a notice, never another queued message. The same projection
    /// supplies the wake command and the state the Pack commits with its start.
    pub(super) fn notice_head(&self, s: &str, state: &mut Value) -> Result<String> {
        let queue = state["cursor"]["queue"]
            .as_array_mut()
            .context("missing queue")?;
        if queue
            .first()
            .and_then(Value::as_str)
            .is_some_and(|id| id.starts_with("notice:"))
            && let Some(next) = queue.get(1).and_then(Value::as_str)
            && self.command_sender(s, &command(next), None)?.signed_in()
        {
            queue.swap(0, 1);
        }
        Ok(queue
            .first()
            .and_then(Value::as_str)
            .context("missing head")?
            .to_owned())
    }

    pub(super) async fn run_wake(
        &self,
        s: &str,
        reg: Registration,
        body: &Value,
        epoch: u64,
        revision: u64,
        kind: &str,
    ) -> Result<()> {
        // Slash is outside the user operation alphabet. The actor revision
        // and epoch check make a stale wake harmless after an edit or restart.
        let i = Intake {
            wrap: None,
            retry_fence: None,
            pause_mark: None,
            order: Default::default(),
            fingerprint: None,
            creation_title: None,
            sources: vec![],
            profile: None,
            draft: None,
            more: None,
            answer: None,
            call: None,
            widget: None,
            notice: None,
            control: None,
            initial: Default::default(),
            limited: false,
            edit: None,
            restart: None,
            choice: None,
            stop: None,
            create: false,
            fork: None,
            input: a::Input::Message(a::Message {
                tag: a::MessageTag::Message,
                payload: body.to_string(),
            }),
            caller: reg.owner.clone(),
            registration: reg,
            id: command(&format!("idle-wake/{epoch}/{revision}{kind}")),
        };
        self.run_input(s, (self.now)(), None, Some(i)).await?;
        Ok(())
    }
}
