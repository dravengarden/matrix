//! First rest owes one fixed notice. The parent command consumes that debt
//! in its own intake transaction, including when the response is lost.
use super::*;
use rusqlite::{OptionalExtension, Transaction};

fn rest(tx: &Transaction<'_>, id: &str, state: &str, now: u64) -> Result<()> {
    let result = match state {
        "unclear" => "unclear, a person must look",
        "needs_person" => "a person must look",
        other => other,
    };
    let text = format!("Call {id} ended: {result}. Read it with calls.result.");
    let changed = tx.execute(
        "UPDATE agent_calls SET state=?,ended_ms=?,notice_text=?,notice='owed'
        WHERE call=? AND state='open'",
        (state, now, text, id),
    )?;
    if changed == 0 && matches!(state, "finished" | "failed" | "stopped") {
        tx.execute(
            "UPDATE agent_calls SET state=? WHERE call=? AND state IN ('unclear','needs_person')",
            (state, id),
        )?;
    }
    Ok(())
}

pub(super) fn ended(
    tx: &Transaction<'_>,
    session: &str,
    attempt: &str,
    event: &events::Position,
    now: u64,
) -> Result<()> {
    let id: Option<String> = tx
        .query_row(
            "SELECT call FROM service_ops o JOIN agent_calls c
        ON c.child=o.session AND o.id='command:'||c.prompt WHERE o.session=? AND o.attempt=?",
            (session, attempt),
            |r| r.get(0),
        )
        .optional()?;
    let Some(id) = id else { return Ok(()) };
    let raw: Value = serde_json::from_str(event.event.raw())?;
    let state = if event.payload["tag"] == "exit" {
        "failed"
    } else {
        match raw["frame"]["event"]["stop_reason"].as_str() {
            Some("cancelled" | "canceled" | "stopped") => "stopped",
            Some("end_turn" | "completed" | "stop") => "finished",
            Some(reason)
                if reason.starts_with("error") || reason.eq_ignore_ascii_case("refusal") =>
            {
                "failed"
            }
            _ => "unclear",
        }
    };
    rest(tx, &id, state, now)
}

pub(super) fn outcome(
    tx: &Transaction<'_>,
    attempt: &a::Attempt,
    outcome: &a::Outcome,
    now: u64,
) -> Result<()> {
    let state = match outcome {
        a::Outcome::Unknown(_) => "unclear",
        a::Outcome::NotWritten(_) => "failed",
        a::Outcome::Written(_) => return Ok(()),
    };
    let id:Option<String>=tx.query_row("SELECT c.call FROM agent_calls c JOIN service_ops o
        ON o.session=c.child AND o.id='command:'||c.prompt
        WHERE c.child=?1 AND (o.attempt=?2 OR (o.attempt IS NULL AND c.state='open' AND EXISTS(
            SELECT 1 FROM effects e JOIN log l ON e.receipt=l.receipt JOIN service_runs r ON r.revision=l.revision
            WHERE e.effect_id=?2 AND l.actor='session:'||?1 AND r.session=?1)))",
        (&attempt.session,&attempt.attempt_id),|r|r.get(0)).optional()?;
    if let Some(id) = id {
        rest(tx, &id, state, now)?;
    }
    Ok(())
}

#[derive(Clone)]
pub(super) struct Notice {
    id: String,
    child: String,
    text: String,
    fence: calls::Fence,
}
impl Notice {
    pub(super) fn save(&self, tx: &Transaction<'_>, scope: &str, parent: &str) -> Result<()> {
        ensure!(
            self.fence == calls::Fence::read(tx, scope)? && available(tx, parent)?,
            "notice held"
        );
        ensure!(tx.execute("UPDATE agent_calls SET notice='queued' WHERE call=? AND caller=? AND child=? AND notice_text=? AND notice='owed'",
            (&self.id,parent,&self.child,&self.text))?==1,"notice changed");
        Ok(())
    }
}

fn available(tx: &Transaction<'_>, parent: &str) -> Result<bool> {
    if machine::pending_review(tx, parent)?.is_some() {
        return Ok(false);
    }
    if tx.query_row("SELECT EXISTS(SELECT 1 FROM service_runs r WHERE r.session=? AND
        (r.exited=1 OR EXISTS(SELECT 1 FROM service_ends e WHERE e.session=r.session AND e.epoch=r.epoch)))",[parent],|r|r.get::<_,bool>(0))?{
        return Joined::confirmed_idle(tx,parent)
    }
    Ok(machine::view(tx, parent)?.is_none_or(|v| {
        !v.held
            && !v.unreachable
            && !v.uncertain_effect
            && !v.worker_fault
            && !v.crashed
            && !v.exited
    }))
}

pub(super) fn origin(tx: &Transaction<'_>, parent: &str, op: &str) -> Result<Option<CallOrigin>> {
    let Some(id) = op.strip_prefix("notice:") else {
        return Ok(None);
    };
    Ok(tx
        .query_row(
            "SELECT call,child FROM agent_calls WHERE caller=? AND call=? AND notice='queued'",
            (parent, id),
            |r| {
                Ok(CallOrigin {
                    call: r.get(0)?,
                    child: r.get(1)?,
                })
            },
        )
        .optional()?)
}

impl Joined {
    pub(super) fn is_notice(
        &self,
        parent: &str,
        id: &str,
        sender: &Principal,
        source: &Value,
        intake: Option<&Intake>,
    ) -> Result<bool> {
        let Some(call) = id.strip_prefix("command:notice:") else {
            return Ok(false);
        };
        let Principal::Agent(child) = sender else {
            return Ok(false);
        };
        let status = if intake.is_some_and(|i| i.id == id && i.notice.is_some()) {
            "owed"
        } else {
            "queued"
        };
        Ok(source["by"]=="agent" && self.db.read_with(|tx|Ok(tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM agent_calls WHERE caller=? AND call=? AND child=? AND notice=? AND notice_text=?)",
            (parent,call,child,status,source["text"].as_str().unwrap_or_default()),|r|r.get(0))?))?)
    }

    async fn queue_notice(&self, parent: &str, n: Notice) -> Result<()> {
        let reg = self.registration(parent)?;
        self.check_provider(&reg)?;
        ensure!(
            reg.owner.signed_in()
                && self.execution.is_none()
                && matches!((self.gate)(parent), StartGate::Open)
                && !self.blocked(parent)?
                && self.db.read_with(|tx| available(tx, parent))?,
            "caller held"
        );
        let req = Request::Prompt(Prompt {
            content: None,
            tag: PromptTag::Prompt,
            operation: format!("notice:{}", n.id),
            session: parent.into(),
            text: n.text.clone(),
            after_stop: None,
        });
        let by = Principal::Agent(n.child.clone());
        let _submission = self
            .entering(&by, &req)
            .map_err(|_| anyhow::anyhow!("busy"))?;
        self.accept_with(by, &req, None, Some(n)).await?;
        Ok(())
    }

    fn resting(&self, child: &str, prompt: &str) -> Result<Option<&'static str>> {
        let status = self.prompt_status(child, &command(prompt))?;
        let reg = self.registration(child)?;
        let summary = self.summary(child, &reg)?;
        if matches!(status, ledger::Status::Recorded(_, a::Outcome::Unknown(_)))
            || matches!(summary.start, Start::Unknown(_))
        {
            return Ok(Some("unclear"));
        }
        if matches!(
            status,
            ledger::Status::Recorded(_, a::Outcome::NotWritten(_))
        ) || matches!(summary.start, Start::Refused(_))
        {
            return Ok(Some("failed"));
        }
        if self.db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM service_dropped WHERE session=? AND id=?)",
                (child, command(prompt)),
                |r| r.get(0),
            )?)
        })? {
            return Ok(Some("stopped"));
        }
        if matches!((self.gate)(child), StartGate::AccountHold) {
            let manual = self.db.read_with(|tx| {
                let bytes: Option<Vec<u8>> = tx
                    .query_row(
                        "SELECT state FROM snapshots WHERE scope=?",
                        [&self.scope],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(bytes) = bytes else { return Ok(true) };
                let state = account_authority::State::read(&bytes).map_err(anyhow::Error::msg)?;
                Ok(state
                    .holds
                    .iter()
                    .any(|h| h.lift != account_authority::Lift::Time))
            })?;
            if manual {
                return Ok(Some("needs_person"));
            }
        }
        Ok((self.blocked(child)?
            || summary.issue.is_some_and(|i| {
                i.state == IssueState::Held
                    && !i.input_id.starts_with("worker:")
                    && i.input_id != "floor"
            }))
        .then_some("needs_person"))
    }

    pub(super) async fn call_notices(&self, now: u64) -> Result<()> {
        // One account sweep handles its own children, then its own parents.
        let mut after = 0u64;
        loop {
            let rows=self.db.read_with(|tx|{
                let mut stmt=tx.prepare("SELECT rowid,call,child,prompt FROM agent_calls WHERE account=? AND state='open' AND rowid>? ORDER BY rowid LIMIT 32")?;
                Ok(stmt.query_map((&self.scope,after),|r|Ok((r.get::<_,u64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?)))?.collect::<rusqlite::Result<Vec<_>>>()?)
            })?;
            if rows.is_empty() {
                break;
            }
            for (pos, id, child, prompt) in rows {
                after = pos;
                if let Ok(Some(state)) = self.resting(&child, &prompt) {
                    self.db.write_with(|tx| rest(tx, &id, state, now))?;
                    self.changed(&child);
                }
            }
        }
        let mut after = 0u64;
        loop {
            let rows=self.db.read_with(|tx|{
                let mut stmt=tx.prepare("SELECT rowid,call,caller,child,notice_text FROM agent_calls WHERE notice='owed' AND rowid>? ORDER BY rowid LIMIT 32")?;
                Ok(stmt.query_map([after],|r|Ok((r.get::<_,u64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?)))?.collect::<rusqlite::Result<Vec<_>>>()?)
            })?;
            if rows.is_empty() {
                break;
            }
            for (pos, id, parent, child, text) in rows {
                after = pos;
                if !self.owns(&parent)? {
                    continue;
                }
                let fence = self
                    .db
                    .read_with(|tx| calls::Fence::read(tx, &self.scope))?;
                // A refusal or uncertain reply leaves the ledger authoritative.
                if self
                    .queue_notice(
                        &parent,
                        Notice {
                            id,
                            child: child.clone(),
                            text,
                            fence,
                        },
                    )
                    .await
                    .is_ok()
                {
                    self.changed(&child);
                }
            }
        }
        Ok(())
    }
}
