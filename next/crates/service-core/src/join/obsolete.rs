//! Terminal evidence is positive and scoped. An absent snapshot, gap or
//! missing binding can never prove a command obsolete.
use super::*;
use ledger::Pending;
use rusqlite::{OptionalExtension, Transaction};

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_closed_questions(
        session TEXT, turn TEXT, request TEXT, through INTEGER NOT NULL,
        PRIMARY KEY(session,turn,request)) STRICT;
        CREATE TABLE IF NOT EXISTS service_exits(session TEXT, epoch INTEGER,
        PRIMARY KEY(session,epoch)) STRICT;
        CREATE TABLE IF NOT EXISTS service_retired(effect TEXT PRIMARY KEY, session TEXT NOT NULL,
        item TEXT NOT NULL, reason TEXT NOT NULL, pending INTEGER NOT NULL) STRICT;
        CREATE INDEX IF NOT EXISTS retired_items ON service_retired(session,item);
        CREATE INDEX IF NOT EXISTS retired_pending ON service_retired(pending) WHERE pending=1;
        CREATE TABLE IF NOT EXISTS service_dispatch_errors(session TEXT PRIMARY KEY) STRICT;",
    )?;
    Ok(())
}

pub(super) fn broken() -> InputIssue {
    InputIssue {
        input_id: "dispatch".into(),
        state: IssueState::Held,
        reason: "Cannot dispatch this session. Check its worker and command records.".into(),
    }
}

impl Joined {
    pub(super) fn closed(
        &self,
        session: &str,
        turn: &str,
        request: &str,
        sequence: u64,
    ) -> Result<bool> {
        self.db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM service_closed_questions
          WHERE session=? AND turn=? AND request=? AND through>=?)",
                (session, turn, request, sequence),
                |r| r.get(0),
            )?)
        })
    }

    pub(super) fn dispatch_error(&self, session: &str) -> Result<Option<InputIssue>> {
        if self.left_out(session) {
            return Ok(Some(broken()));
        }
        self.db.read_with(|tx| {
            Ok(tx
                .kept_row(
                    "SELECT session FROM service_dispatch_errors WHERE session=?",
                    [session],
                    |_| Ok(broken()),
                )
                .optional()?)
        })
    }

    /// A pass that no longer meets a failure ends it, also when the session
    /// has nothing left to send. Without this one lost race holds it for ever.
    pub(super) fn heal_dispatch(&self, held: &[String]) -> Result<()> {
        let stored = self.db.read_with(|tx| {
            let mut q = tx.prepare("SELECT session FROM service_dispatch_errors LIMIT 1000")?;
            Ok(q.query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        for session in stored {
            if !held.contains(&session) && !self.failed_now(&session) && self.owns(&session)? {
                self.dispatch_status(&session, false)?;
                self.changed(&session);
            }
        }
        Ok(())
    }

    pub(super) fn dispatch_status(&self, session: &str, failed: bool) -> Result<()> {
        if failed {
            self.fails_now(session);
        }
        let stored = self.db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM service_dispatch_errors WHERE session=?)",
                [session],
                |r| r.get::<_, bool>(0),
            )?)
        })?;
        if stored == failed {
            return Ok(());
        }
        self.db.write_with(|tx| {
            tx.execute(
                if failed {
                    "INSERT OR IGNORE INTO service_dispatch_errors VALUES(?)"
                } else {
                    "DELETE FROM service_dispatch_errors WHERE session=?"
                },
                [session],
            )?;
            Ok(())
        })
    }

    fn proof(&self, session: &str, p: &Pending) -> Result<Option<(u64, &'static str)>> {
        let e = &p.effect;
        let (epoch, turn, question) = match e.kind.as_str() {
            "end_worker" | "end_cancel" if p.actor.starts_with("end:") => {
                // A late turn result cannot retire a worker-scoped request.
                let epoch = self.db.read_with(|tx| {
                    Ok(tx.query_row(
                        "SELECT epoch FROM service_ends WHERE session=? AND effect=?",
                        (session, &e.effect_id),
                        |r| r.get::<_, u64>(0),
                    )?)
                })?;
                let turn = if e.kind == "end_cancel" {
                    Some(serde_json::from_str::<super::EndWorker>(&e.payload)?.attempt_id)
                } else {
                    None
                };
                (epoch, turn, None)
            }
            "answer_permission" => {
                let answer: a::AnswerIntent = a::decode(e.payload.as_bytes())?;
                ensure!(
                    answer.attempt.session == session && answer.answer_id == e.effect_id,
                    "wrong answer"
                );
                (
                    answer.attempt.epoch,
                    Some(answer.attempt.attempt_id),
                    Some(answer.request_id),
                )
            }
            "write_prompt" | "stop" => {
                let data: Value = serde_json::from_str(&e.payload)?;
                ensure!(
                    data["session"] == session && data["attempt_id"] == e.effect_id,
                    "wrong target"
                );
                (
                    data["epoch"].as_u64().context("missing epoch")?,
                    data["running"].as_str().map(str::to_owned),
                    None,
                )
            }
            _ => return Ok(None),
        };
        let exited = self.db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT EXISTS(
            SELECT 1 FROM service_runs WHERE session=?1 AND epoch=?2 AND exited=1
            UNION ALL SELECT 1 FROM service_exits WHERE session=?1 AND epoch=?2)",
                (session, epoch),
                |r| r.get::<_, bool>(0),
            )?)
        })?;
        if exited {
            return Ok(Some((epoch, "worker-exited")));
        }
        if let Some(id) = turn {
            if self.db.read_with(|tx| {
                Ok(tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM service_end WHERE session=? AND attempt=?)",
                    (session, &id),
                    |r| r.get::<_, bool>(0),
                )?)
            })? {
                return Ok(Some((epoch, "turn-ended")));
            }
            if let Some(request) = question {
                let input = self.message(session, &p.item)?;
                let seq = input["sequence"].as_u64().context("missing question")?;
                if self.closed(session, &id, &request, seq)? {
                    return Ok(Some((epoch, "question-closed")));
                }
            }
        }
        Ok(None)
    }

    /// The writer had a place for this start and did not take it, since its
    /// account is closed to agents. Opened again meanwhile, it simply starts.
    fn closed_start(&self, session: &str, p: &Pending) -> Result<Option<(u64, &'static str)>> {
        let mut rt = self.runtime.lock().unwrap();
        if rt.closed_to_agents.get(session) != Some(&p.effect.effect_id) {
            return Ok(None);
        }
        rt.closed_to_agents.remove(session);
        drop(rt);
        let reg = self.registration(session)?;
        let reason = self
            .db
            .read_with(|tx| self.refuses_first_start(tx, session, &reg))?;
        let data: Value = serde_json::from_str(&p.effect.payload)?;
        let epoch = data["epoch"].as_u64().context("missing epoch")?;
        // The ledger takes a proof without spaces. `readable_proof` names it.
        Ok(reason.map(|(code, _)| (epoch, code)))
    }

    fn retire(&self, session: &str, p: &Pending) -> Result<bool> {
        let found = if p.effect.kind == "start_worker" {
            self.closed_start(session, p)?
        } else {
            self.proof(session, p)?
        };
        let Some((epoch, reason)) = found else {
            return Ok(false);
        };
        let id = &p.effect.effect_id;
        // The end of the worker has put this prompt back into the queue.
        let requeued = p.effect.kind == "write_prompt"
            && reason == "worker-exited"
            && !self.db.read_with(|tx| {
                Ok(tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM service_ops WHERE session=? AND attempt=?)",
                    (session, id),
                    |r| r.get::<_, bool>(0),
                )?)
            })?;
        let reason = if requeued { "requeued" } else { reason };
        let reference = a::AttemptRef {
            session: session.into(),
            attempt_id: id.clone(),
            epoch,
        };
        // Race the writer on the ledger's unique claim. Only our own fresh
        // claim can carry a retirement marker. It never reaches a socket.
        let result =
            self.db
                .claim_with(&self.scope, &p.actor, Some(&p.item), &reference, |tx, _| {
                    tx.execute(
                        "INSERT INTO service_retired VALUES(?,?,?,?,1)",
                        (id, session, &p.item, reason),
                    )?;
                    Ok(())
                });
        match result {
            Ok(_) => Ok(true),
            Err(_) if self.db.attempt(id)?.is_some() => Ok(false),
            Err(err) => Err(err),
        }
    }

    // A kill after claim can leave an Unknown result. Complete only claims
    // whose proof was committed with the claim, never a writer's attempt.
    pub(super) fn finish_retirements(&self, pending: &mut Vec<String>) -> Result<()> {
        let mut cursor = 0_i64;
        loop {
            let row = self.db.read_with(|tx| {
                Ok(tx
                    .query_row(
                        "SELECT rowid,session,effect,reason FROM service_retired WHERE pending=1 AND rowid>? ORDER BY rowid LIMIT 1",
                        [cursor],
                        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?,r.get::<_, String>(2)?,r.get::<_, String>(3)?)),
                    )
                    .optional()?)
            })?;
            let Some((index, session, id, proof)) = row else {
                return Ok(());
            };
            cursor = index;
            if !self.mine(&session, "retire") {
                continue;
            }
            if self.finish_one(&session, &id, proof).is_err() {
                self.dispatch_status(&session, true)?;
                pending.push(session);
            }
        }
    }

    pub(super) fn finish_one(&self, session: &str, id: &str, proof: String) -> Result<()> {
        let (scope, attempt, _) = self.db.attempt(id)?.context("missing retirement")?;
        ensure!(attempt.session == session, "wrong session");
        ensure!(scope == self.scope, "wrong account");
        let unstarted = matches!(proof.as_str(), agent_use::DENIED | agent_use::UNTICKED);
        let result = a::Outcome::NotWritten(a::NotWritten {
            tag: a::NotWrittenTag::NotWritten,
            proof,
        });
        let again = self.owed_again(&attempt, &result)?;
        let result = again.as_ref().unwrap_or(&result);
        self.db.settle_with(&scope, &attempt, result, |tx, _| {
            tx.execute("UPDATE service_retired SET pending=0 WHERE effect=?", [id])?;
            if unstarted {
                machine::close_unstarted(tx, &attempt)?;
            }
            if again.is_some() {
                Self::owe_again(tx, &attempt, (self.now)())?;
            }
            Ok(())
        })?;
        Ok(())
    }

    pub(super) async fn retire_closed(&self, now: u64, pending: &mut Vec<String>) -> Result<()> {
        let mut cursor = 0;
        let mut changed = std::collections::BTreeSet::new();
        loop {
            let page = self.db.unclaimed(cursor, 64)?;
            if page.is_empty() {
                break;
            }
            for p in page {
                cursor = p.cursor;
                let Some(session) = p
                    .actor
                    .strip_prefix("session:")
                    .or_else(|| p.actor.strip_prefix("end:"))
                else {
                    continue;
                };
                if !self.mine(session, "retire") {
                    continue;
                }
                match self.retire(session, &p) {
                    Ok(true) => {
                        changed.insert((session.to_owned(), p.actor.starts_with("end:")));
                    }
                    Ok(false) => {}
                    Err(_) => {
                        self.dispatch_status(session, true)?;
                        pending.push(session.to_owned());
                    }
                }
            }
        }
        self.finish_retirements(pending)?;
        for (session, control) in changed {
            let result = if control {
                self.drain_control(&format!("end:{session}"), now)
            } else {
                self.drain(&session, Vec::new(), now).await
            };
            if result.is_err() {
                pending.push(session)
            }
        }
        Ok(())
    }

    pub(super) fn not_written(&self, session: &str, op: &str) -> Result<Option<String>> {
        self.db.read_with(|tx| {
            Ok(tx
                .query_row(
                    "SELECT reason FROM service_retired WHERE session=? AND item=? AND pending=0 AND reason<>'requeued'",
                    (session, command(op)),
                    |r| r.get(0),
                )
                .optional()?)
        })
    }
}
