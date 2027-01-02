use super::super::events::Ending;
use super::timing::Due;
use super::*;
use clock::Instant;

pub(super) fn enqueue(
    tx: &Transaction<'_>,
    owner: &str,
    id: &str,
    now: u64,
    due: Option<u64>,
) -> Result<bool> {
    // One outstanding start. A cron plan, and an interval approved without a
    // count, run as often as the approval said. Every other plan keeps its
    // 24 attempts in a rolling day. A clock
    // step backwards cannot clear the budget or reuse a consumed due time.
    let session = format!("n-auto-{}", random()?);
    Ok(tx.execute("INSERT INTO automation_runs(owner,id,session,title,account,revision,created,due,state,plan,binding)
        SELECT owner,id,?3,title,account,revision,?4,?5,'queued',plan,binding FROM automations
        WHERE owner=?1 AND id=?2 AND state='active'
        AND NOT EXISTS(SELECT 1 FROM automation_runs WHERE owner=?1 AND id=?2 AND state IN ('queued','starting','running','unknown'))
        AND (?5 IS NULL OR NOT EXISTS(SELECT 1 FROM automation_runs WHERE owner=?1 AND id=?2 AND due IS NOT NULL AND created>?4-60000))
        AND NOT EXISTS(SELECT 1 FROM automation_spent WHERE owner=?1 AND id=?2 AND due=?5)
        AND (?5 IS NULL OR NOT EXISTS(SELECT 1 FROM automation_spent WHERE owner=?1 AND id=?2 AND due IS NOT NULL AND created>?4-60000))
        AND (instr(binding,' {\"cron\"')>0 OR instr(binding,'\"uncounted\":true')>0 OR (SELECT count(*) FROM automation_runs WHERE owner=?1 AND id=?2 AND created>?4-86400000)
          + (SELECT count(*) FROM automation_spent WHERE owner=?1 AND id=?2 AND created>?4-86400000)<24)
        ON CONFLICT(owner,id,due) DO NOTHING",(owner,id,session,now,due))?==1)
}

/// `automations.manual_run_min_interval` of the old Matrix.
const MANUAL_MS: u64 = 60_000;

/// A run that an agent asks for, with the limits of the old Matrix: only an
/// approved, active plan, one a minute by hand, and none beside another.
pub(super) fn run_by_agent(tx: &Transaction<'_>, owner: &str, id: &str, now: u64) -> Result<()> {
    let state: String = tx.query_row(
        "SELECT state FROM automations WHERE owner=? AND id=?",
        (owner, id),
        |r| r.get(0),
    )?;
    ensure!(state == "active", "not_runnable");
    let recent: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM automation_runs WHERE owner=?1 AND id=?2 AND due IS NULL AND created>?3)
         OR EXISTS(SELECT 1 FROM automation_spent WHERE owner=?1 AND id=?2 AND due IS NULL AND created>?3)",
        (owner, id, now.saturating_sub(MANUAL_MS)),
        |r| r.get(0),
    )?;
    ensure!(!recent, "manual_run_rate_limited");
    // Also a run under way and the limit of a day refuse.
    ensure!(enqueue(tx, owner, id, now, None)?, "not_runnable");
    Ok(())
}

/// `automations.max_consecutive_failures` of the old Matrix.
const FAILURES: usize = 5;

/// Whether the last runs of this revision all failed. Every approval and
/// every Resume makes a new revision, so the count starts again. A run that
/// was cancelled, skipped or blocked says nothing either way.
pub(super) fn failing(tx: &Transaction<'_>, owner: &str, id: &str, revision: u64) -> Result<bool> {
    let mut last = tx.prepare(
        "SELECT state IN ('failed','ended','launch_unknown') FROM automation_runs
         WHERE owner=? AND id=? AND revision=? AND state NOT IN ('cancelled','skipped','blocked')
         ORDER BY rowid DESC LIMIT ?",
    )?;
    let last = last
        .query_map((owner, id, revision, FAILURES), |r| r.get::<_, bool>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(last.len() == FAILURES && last.into_iter().all(|failed| failed))
}

/// Stored as an ordinary pause, which every release understands. `read`
/// shows the reason.
fn stop_failing(tx: &Transaction<'_>, session: &str) -> Result<()> {
    let (owner, id, revision): (String, String, u64) = tx.query_row(
        "SELECT owner,id,revision FROM automation_runs WHERE session=?",
        [session],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    if failing(tx, &owner, &id, revision)? {
        tx.execute(
            "UPDATE automations SET state='paused',due=NULL,challenge=NULL,revision=revision+1
             WHERE owner=? AND id=? AND revision=? AND state='active'",
            (owner, id, revision),
        )?;
    }
    Ok(())
}

/// One whose row makes no sense is left as it is, and the others go on. The
/// answer names those. What follows each was calculated before the write.
pub(super) fn tick(
    tx: &Transaction<'_>,
    due: &[(Due, Option<cron::Step>)],
    now: u64,
) -> Result<Vec<String>> {
    let mut odd = Vec::new();
    for (row, step) in due {
        let Some(step) = step else {
            odd.push(row.id.clone());
            continue;
        };
        if row.moved(tx, step.next)?
            && let Some(slot) = step.run
        {
            enqueue(tx, &row.owner, &row.id, now, Some(slot))?;
        }
    }
    Ok(odd)
}

/// The run is blocked and its plan waits for a new approval.
const UNSEEN: &str = "unseen";

/// How long a worker may take to confirm the model, the effort and the mode.
/// Nobody can choose other ones for a run.
const ANSWER_MS: u128 = 300_000;

// The definition can change while a worker or checkout is pending. The
// prompt claim is the point of no return. After that, only delivery evidence
// may close this run, even if the person has changed the next revision.
pub(super) struct Approval {
    pub(super) plan: AutomationPlan,
    pub(super) refusal: Option<&'static str>,
}

impl Joined {
    pub(super) fn automation_approval(
        &self,
        tx: &Transaction<'_>,
        session: &str,
    ) -> Result<Approval> {
        let (bytes, pin, due, current) = tx
            .query_row(
                "SELECT r.plan,r.binding,r.due,a.state='active' AND a.revision=r.revision
             FROM automation_runs r JOIN automations a USING(owner,id)
             WHERE r.session=? AND r.account=? AND r.state IN ('starting','running')",
                (session, &self.scope),
                |r| {
                    Ok((
                        r.get::<_, Vec<u8>>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<u64>>(2)?,
                        r.get::<_, bool>(3)?,
                    ))
                },
            )
            .optional()?
            .context(machine::Changed("automation no longer active"))?;
        let plan = timing::plan(&bytes, &pin)?;
        let now = (self.now)();
        let refusal = if !current {
            Some("cancelled")
        } else if self.unanswered_ms(session) > ANSWER_MS || options::refused(tx, session)? {
            Some("failed")
        } else if due.is_some_and(|at| {
            now.saturating_sub(at)
                .saturating_sub(self.automation_wait_ms(session))
                > plan.window_ms.max(60_000)
        }) {
            Some("skipped")
        } else if self.approved_against(&plan).ok().as_deref() != Some(timing::digest_of(&pin)) {
            Some("blocked")
        } else if timing::outdated(&plan, &pin)?.is_some() {
            Some(UNSEEN)
        } else {
            None
        };
        Ok(Approval { plan, refusal })
    }

    pub(in crate::join) fn automation_input(
        &self,
        session: &str,
        reg: &Registration,
        item: &str,
        action: &machine_link::Action,
    ) -> Result<()> {
        let Approval { plan, refusal } = self
            .db
            .read_with(|tx| self.automation_approval(tx, session))?;
        ensure!(
            self.offers.automations
                && matches!(&reg.owner, Principal::Automation {run,..} if run == session)
                && reg.provider == "codex"
                && reg.project() == Some(plan.project.as_str())
                && reg.account() == Some(plan.account.as_str())
                && session.strip_prefix("n-") == Some(reg.creation.as_str())
                && item == command(&reg.creation)
                && matches!((self.gate)(session), StartGate::Open)
                && refusal.is_none(),
            machine::Changed("automation unavailable")
        );
        if let machine_link::Action::Prompt(prompt) = action {
            ensure!(
                prompt == &machine_link::Prompt::Text(plan.text),
                machine::Changed("automation input changed")
            );
        }
        Ok(())
    }

    // The bounded account dispatcher is the only consumer. A crash between
    // claiming a run and normal intake leaves an unknown receipt, never a
    // second create. A later tick reconciles the original operation only.
    pub(in crate::join) async fn automation_tick(&self) -> Result<()> {
        let now = (self.now)();
        let pending=self.db.read_with(|tx|Ok(tx.query_row("SELECT EXISTS(SELECT 1 FROM automations WHERE account=?1 AND due<=?2) OR EXISTS(SELECT 1 FROM automation_runs WHERE account=?1 AND state IN ('queued','starting','running','unknown'))",(&self.scope,now),|r|r.get::<_,bool>(0))?))?;
        if !pending {
            return Ok(());
        }
        let rows=self.db.read_with(|tx|{
            let mut stmt=tx.prepare("SELECT session,state FROM automation_runs WHERE account=? AND state IN ('starting','running','unknown')")?;
            Ok(stmt.query_map([&self.scope],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        for (session, state) in rows {
            let done = self.run_status(&session).and_then(|next| {
                // It is made of several reads. What happened between them
                // shows in the second look.
                if next != state && self.run_status(&session)? == next {
                    self.set_run(&session, &state, next)?;
                }
                Ok(())
            });
            self.apart(&session, "automations", done);
        }
        let due = self.db.read_with(|tx| timing::due(tx, &self.scope, now))?;
        let due: Vec<_> = due
            .into_iter()
            .map(|row| {
                let step = row.step(now);
                (row, step)
            })
            .collect();
        for id in self.db.write_with(|tx| tick(tx, &due, now))? {
            let odd = Err(anyhow::anyhow!("impossible interval"));
            self.apart::<()>(&format!("{}{id}", apart::SCHEDULE), "automations", odd);
        }
        let queued = self.db.read_with(|tx| {
            let mut stmt = tx.prepare(
                "SELECT owner,session FROM automation_runs
                 WHERE account=? AND state='queued' ORDER BY rowid LIMIT 32",
            )?;
            Ok(stmt
                .query_map([&self.scope], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<(String, String)>>>()?)
        })?;
        let mut job = None;
        for (owner, s) in queued {
            // One that cannot be taken never holds up the next.
            let taken = self.take_run(&s);
            match self.apart(&s, "automations", taken) {
                Some(Some(plan)) => {
                    job = Some((owner, s, plan));
                    break;
                }
                Some(None) => break,
                None => {}
            }
        }
        if let Some((owner, s, plan)) = job {
            if self
                .automation_account
                .as_ref()
                .is_none_or(|(who, _)| who != &owner)
                || !matches!((self.gate)(&s), StartGate::Open)
            {
                self.set_run(&s, "starting", "blocked")?;
                return Ok(());
            }
            let Ok(timing::Runs { model, effort }) = timing::runs(&plan) else {
                self.set_run(&s, "starting", "blocked")?;
                return Ok(());
            };
            let request = Request::Create(Create {
                tag: CreateTag::Create,
                agent: None,
                title: None,
                sources: None,
                operation: s[2..].into(),
                session: s.clone(),
                provider: "codex".into(),
                project: Some(plan.project),
                first: Some(plan.text),
                model,
                effort,
                mode: Some("read-only".into()),
            });
            let run = Principal::Automation {
                run: s.clone(),
                approver: owner,
            };
            let state = if request.validate().is_err() {
                "blocked"
            } else if self
                .may_start(&run)
                .is_err_and(|e| e.is::<control::create::No>())
            {
                // Nothing was submitted, so its result is known.
                "failed"
            } else if Box::pin(self.execute_here(run, &request)).await.is_ok() {
                "starting"
            } else {
                self.run_status(&s)?
            };
            self.set_run(&s, "starting", state)?;
        }
        Ok(())
    }
    fn unanswered_ms(&self, s: &str) -> u128 {
        let rt = self.runtime.lock().unwrap();
        rt.automation_asked
            .get(s)
            .map_or(0, |at| at.elapsed().as_millis())
    }
    /// The plan of a queued run, or none if it may not start any more.
    fn take_run(&self, s: &str) -> Result<Option<AutomationPlan>> {
        self.db.write_with(|tx| {
            let taken = tx.execute(
                "UPDATE automation_runs SET state='starting' WHERE session=? AND state='queued'",
                [s],
            )?;
            ensure!(taken == 1, "already taken");
            let approval = self.automation_approval(tx, s)?;
            if let Some(reason) = approval.refusal {
                let unseen = reason == UNSEEN;
                tx.execute(
                    "UPDATE automation_runs SET state=? WHERE session=?",
                    (if unseen { "blocked" } else { reason }, s),
                )?;
                if unseen {
                    tx.execute(
                        "UPDATE automations SET state='paused',due=NULL,challenge=NULL,revision=revision+1
                         WHERE state='active' AND (owner,id,revision)=
                         (SELECT owner,id,revision FROM automation_runs WHERE session=?)",
                        [s],
                    )?;
                }
                return Ok(None);
            }
            Ok(Some(approval.plan))
        })
    }

    pub(super) fn set_run(&self, s: &str, old: &str, new: &str) -> Result<()> {
        let failed = matches!(new, "failed" | "ended" | "launch_unknown");
        let start = if failed {
            self.db
                .read(&key(s), Some(1))?
                .and_then(|first| Some(first.proposal.effects.first()?.effect_id.clone()))
        } else {
            None
        };
        self.db.write_with(|tx| {
            let settled = tx.execute(
                "UPDATE automation_runs SET state=? WHERE session=? AND state=?",
                (new, s, old),
            )?;
            if settled == 0 || !failed {
                return Ok(());
            }
            if let (Some(push), Some(start)) = (&self.push, start) {
                // A failed turn or an exit has told the person already, under
                // the same attempt. A failed launch has not.
                let prompt: Option<String> = tx
                    .query_row(
                        "SELECT attempt FROM service_ops WHERE session=? AND id=?",
                        (s, command(s.strip_prefix("n-").unwrap_or(s))),
                        |r| r.get(0),
                    )
                    .optional()?
                    .flatten();
                push.record(
                    tx,
                    s,
                    prompt.as_ref().unwrap_or(&start),
                    None,
                    session_push::Kind::Failed,
                    manage::muted(tx, s)?,
                )?;
            }
            stop_failing(tx, s)
        })?;
        if new != "starting" {
            let mut rt = self.runtime.lock().unwrap();
            rt.automation_wait.remove(s);
            rt.automation_asked.remove(s);
        }
        self.changed(s);
        Ok(())
    }
    fn run_status(&self, s: &str) -> Result<&'static str> {
        // A crash before intake has no registration and must never recreate it.
        let Some(reg) = self.find_registration(s)? else {
            return Ok("launch_unknown");
        };
        use a::Outcome;
        use ledger::Status;
        Ok(match self.prompt_status(s, &command(&reg.creation))? {
            Status::Recorded(_, Outcome::NotWritten(_)) => "failed",
            Status::Recorded(attempt, Outcome::Unknown(_)) => {
                // Exiting releases capacity. It proves nothing about delivery:
                // retain the original unknown prompt receipt indefinitely.
                let gone = self.db.read_with(|tx| {
                    Ok(machine::view(tx, s)?
                        .is_some_and(|v| v.binding.epoch == attempt.epoch && v.exited))
                })?;
                if gone { "ended" } else { "unknown" }
            }
            Status::Recorded(attempt, Outcome::Written(_)) => {
                let id = &attempt.attempt_id;
                // Only a normal end of the turn is a run that worked. An exit
                // or a dismissal also writes service_end, without a reason.
                let ended = self.db.read_with(|tx| {
                    Ok(tx
                        .query_row(
                            "SELECT json_extract(t.frame,'$.frame.event.stop_reason')
                             FROM service_end e LEFT JOIN transcript_events t
                             ON t.session=e.session AND t.epoch=e.worker AND t.seq=e.position
                             WHERE e.session=? AND e.attempt=?",
                            (s, id),
                            |r| r.get::<_, Option<String>>(0),
                        )
                        .optional()?)
                })?;
                match ended {
                    None => "running",
                    Some(Some(reason)) if Ending::of(&reason) == Ending::Finished => "completed",
                    Some(_) => "failed",
                }
            }
            Status::Waiting => self.launch_status(s)?,
            _ => "running",
        })
    }

    // The prompt gets its own attempt only after the worker is ready.
    // A lost start is terminal for this slot. A lost prompt might be running
    // and keeps the existing single-run fence until its outcome is known.
    fn launch_status(&self, s: &str) -> Result<&'static str> {
        if matches!(self.checkout(s)?, project::Checkout::Failed(_)) {
            return Ok("failed");
        }
        let Some(first) = self.db.read(&key(s), Some(1))? else {
            return Ok("launch_unknown");
        };
        let Some(start) = first.proposal.effects.first() else {
            return Ok("blocked");
        };
        ensure!(start.kind == "start_worker", "unexpected automation effect");
        let id = &start.effect_id;
        if let Some((scope, attempt, outcome)) = self.db.attempt(id)? {
            ensure!(scope == self.scope && attempt.session == s, "foreign start");
            match outcome {
                Some(a::Outcome::NotWritten(_)) => return Ok("failed"),
                Some(a::Outcome::Unknown(_)) if !self.live_start(s, id) => {
                    return Ok("launch_unknown");
                }
                _ => {}
            }
        }
        if self
            .db
            .read_with(|tx| Ok(machine::view(tx, s)?.is_some_and(|v| v.exited)))?
        {
            // A prompt could have been linked while reading the worker.
            return Ok(
                if matches!(
                    self.prompt_status(s, &command(&self.registration(s)?.creation))?,
                    ledger::Status::Waiting
                ) {
                    "failed"
                } else {
                    "running"
                },
            );
        }
        // The worker is there and waits for nothing but its options.
        let asked = self.db.read_with(|tx| {
            Ok(match machine::view(tx, s)? {
                Some(v) if v.binding.worker.is_some() => options::pending(tx, &v)?.is_some(),
                _ => false,
            })
        })?;
        if asked {
            let mut rt = self.runtime.lock().unwrap();
            rt.automation_asked
                .entry(s.into())
                .or_insert_with(Instant::now);
        }
        if let Some(reason) = self
            .db
            .read_with(|tx| Ok(self.automation_approval(tx, s)?.refusal))?
        {
            return Ok(match reason {
                // Too late because of the worker: one more failed start.
                "skipped" if asked => "failed",
                UNSEEN => "blocked",
                reason => reason,
            });
        }
        // A refused worker event remains parked even if the hold is lifted
        // before this dispatcher wakes up. Re-evaluation is never automatic.
        if self.blocked(s)? || !matches!((self.gate)(s), StartGate::Open) {
            return Ok("blocked");
        }
        Ok("starting")
    }
}
