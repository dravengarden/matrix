//! Agent API calls use the same account checks, child and receipt transaction
//! as the installed gateway. The wire request cannot supply a parent.
use super::*;

#[derive(Debug)]
pub struct Start {
    pub image: Option<images::Pin>,
    pub provider: String,
    pub purpose: String,
    pub instruction: String,
    pub child: Option<String>,
    pub title: String,
    pub preset: Option<String>,
    pub risk: Option<String>,
    pub reason: Option<String>,
    pub notify: bool,
}
impl Start {
    pub(super) fn request(&self, root: &Joined, parent: &str, source: &str) -> Result<CallStart> {
        let review = self.purpose != "analysis" && self.image.is_none();
        let provider = if self.provider == "auto" && (!review || !root.review_routing) {
            root.preferred_target(parent)?
                .unwrap_or_else(|| source.into())
        } else {
            self.provider.clone()
        };
        ensure!(
            matches!(provider.as_str(), "codex" | "antigravity" | "auto")
                && !root.person_only_account(&provider),
            "provider refused"
        );
        Ok(CallStart {
            provider,
            account: self.image.as_ref().map(|p| p.account.clone()),
            project: None,
            purpose: if review {
                CallPurpose::Review
            } else {
                CallPurpose::Task
            },
            text: self.instruction.clone(),
            title: self.title.clone(),
            preset: self.preset.clone(),
            base: None,
            commit: None,
            risk: self.risk.clone(),
            reason: if review && self.risk.is_some() {
                self.reason.clone()
            } else {
                None
            },
        })
    }
}

pub async fn start(
    root: &Joined,
    parent: &str,
    ask: Start,
    action: &str,
    args: Value,
    op: String,
    limits: Limits,
) -> Result<Value> {
    let digest = format!(
        "{}:{}:{}",
        if ask.notify { "notify" } else { "silent" },
        ask.purpose,
        digest((action, &args))?
    );
    let action = if ask.child.is_some() {
        "calls.continue"
    } else {
        "calls.start"
    };
    invoke_as(
        root,
        (Principal::Agent(parent.into()), parent.into()),
        action,
        args,
        Some(op),
        limits,
        Plan::Managed(Box::new(ask), digest),
    )
    .await
}

impl Row {
    pub(super) fn managed_purpose(&self) -> &str {
        self.digest
            .split(':')
            .nth(1)
            .unwrap_or(if self.purpose == "task" {
                "analysis"
            } else {
                "review"
            })
    }
    pub(super) fn continuation(root: &Joined, parent: &str, start: &Start) -> Result<CallContinue> {
        let child = start.child.as_ref().context("missing child")?;
        let row = root.db.read_with(|tx| {
            Ok(tx.query_row(
                &format!("{SELECT}AND child=? ORDER BY rowid DESC LIMIT 1"),
                (parent, child),
                Self::read,
            )?)
        })?;
        // A picture can be drawn first and then edited in the same conversation.
        ensure!(
            (row.managed_purpose() == start.purpose
                || (start.image.is_some() && images::is_image(row.managed_purpose())))
                && row.digest.contains(':'),
            "wrong child purpose"
        );
        let provider = root.registration(child)?.provider;
        ensure!(
            start.provider == "auto" || start.provider == provider,
            "wrong child provider"
        );
        Ok(CallContinue {
            call: row.id,
            text: start.instruction.clone(),
        })
    }
    pub(super) fn summary(&self, root: &Joined) -> Result<Value> {
        let view = self.view(root)?;
        let provider = root.registration(&self.child)?.provider;
        let ((op, created, ended, notice, stopping), set, (began, last), machine) =
            root.db.read_with(|tx| {
                let row: (String, u64, Option<u64>, String, bool) = tx.query_row(
                    "SELECT operation,created_ms,ended_ms,notice,cancel_operation IS NOT NULL
                     FROM agent_calls WHERE call=?",
                    [&self.id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )?;
                // The first and the last event of the turn of this prompt.
                let turn: (Option<u64>, Option<String>) = tx
                    .query_row(
                        "SELECT (SELECT f.changed FROM service_begin b JOIN service_frames f
                            ON f.session=b.session AND f.epoch=b.worker AND f.seq=b.position
                            WHERE b.attempt=o.attempt),
                         (SELECT t.frame FROM service_end e JOIN transcript_events t
                            ON t.session=e.session AND t.epoch=e.worker AND t.seq=e.position
                            WHERE e.attempt=o.attempt)
                         FROM service_ops o WHERE o.session=? AND o.id=?",
                        (&self.child, command(&self.prompt)),
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?
                    .unwrap_or_default();
                let machine: Option<String> = tx
                    .query_row(
                        "SELECT machine FROM service_projects WHERE session=?",
                        [&self.child],
                        |r| r.get(0),
                    )
                    .optional()?;
                Ok((row, configuration(tx, &self.child)?, turn, machine))
            })?;
        let usage = last
            .and_then(|frame| serde_json::from_str::<Value>(&frame).ok())
            .map(|frame| frame["frame"]["event"]["usage"].clone());
        let state = match self.state.as_str() {
            "open" if view["approval_waiting"] == true => "waiting_input",
            "open" if view["reason"].is_string() => "queued",
            "open" => "running",
            "finished" => "completed",
            "stopped" => "cancelled",
            "failed" => "failed",
            _ => "waiting_input",
        };
        let mut value = json!({"call_id":self.id,"request_id":op,"child_session_id":self.child,"state":state,"purpose":self.managed_purpose(),
      "provider":provider,"access":"read-only","created_at_ms":created,"started_at_ms":began,
      "updated_at_ms":ended.or(began).unwrap_or(created),"finished_at_ms":ended,
      "provider_account_id":self.account,"runtime_machine_id":machine,
      "preset":route_review::preset_of(&provider,&set),"configuration":set,
      "has_result":self.state=="finished","usage":usage,"cancel_requested":stopping});
        if state == "queued" {
            value["waiting"] = json!({"reason":view["reason"],"since_ms":created});
        }
        if let Some(code) = view.get("error") {
            value["error"] = json!({"code":code});
        }
        if images::is_image(self.managed_purpose()) {
            images::project(root, &self.id, &mut value)?;
        }
        if self.digest.starts_with("notify:") {
            value["notice_delivery"] = json!(notice);
        }
        Ok(value)
    }
}

pub fn summary(root: &Joined, parent: &str, id: &str) -> Result<Value> {
    lookup(root, parent, id)?
        .context("unknown call")?
        .summary(root)
}

pub fn page(root: &Joined, parent: &str, before: Option<&str>, limit: usize) -> Result<Value> {
    let before = before
        .map(|id| lookup(root, parent, id)?.context("unknown call"))
        .transpose()?
        .map_or(i64::MAX, |r| r.position as i64);
    let rows = root.db.read_with(|tx| {
        let mut q = tx.prepare(&format!("{SELECT}AND rowid<? ORDER BY rowid DESC LIMIT ?"))?;
        Ok(q.query_map((parent, before, limit), Row::read)?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    })?;
    let next = rows.get(limit - 1).map(|r| &r.id);
    let calls = rows
        .iter()
        .map(|r| r.summary(root))
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({"calls":calls,"next_before":next}))
}

pub(super) fn answer(root: &Joined, row: &Row, offset: u64) -> Result<Value> {
    let mut value = row.summary(root)?;
    if images::is_image(row.managed_purpose()) {
        return Ok(value);
    }
    if let Some(id) = row.attempt(root)?
        && let Some(mut a) = root.final_answer(&row.child, &id, offset, reply::PAGE)?
    {
        if a.next != 0 {
            let more = root
                .final_answer(&row.child, &id, a.next, MOST_CHARS - reply::PAGE)?
                .context("answer changed")?;
            ensure!(a.total == more.total, "answer changed");
            a.text.push_str(&more.text);
        }
        value["result"] = json!({"text":a.text});
        value["total"] = json!(a.total);
    }
    Ok(value)
}

/// The options that the worker of this session has or gets next.
pub(in crate::join) fn configuration(
    tx: &rusqlite::Transaction<'_>,
    session: &str,
) -> Result<serde_json::Map<String, Value>> {
    let mut stmt = tx.prepare("SELECT name,desired FROM service_options WHERE session=?")?;
    let rows = stmt.query_map([session], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    rows.map(|row| {
        let (name, value) = row?;
        Ok((name, serde_json::from_str(&value)?))
    })
    .collect()
}

#[derive(Debug)]
pub struct TurnLimit {
    pub limit: u64,
    pub used: u64,
}
impl std::fmt::Display for TurnLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("turn limit")
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_delivered_owner_turn_reopens_the_budget() -> Result<()> {
        let mut db = rusqlite::Connection::open_in_memory()?;
        let tx = db.transaction()?;
        agent_defaults::install(&tx)?;
        tx.execute_batch(
            "CREATE TABLE agent_calls(caller,state);
      CREATE TABLE service_begin(session,attempt);
      CREATE TABLE service_ops(session,attempt,principal,id);",
        )?;
        let ask = || agent_defaults::admit(&tx, "person", "codex", "n-a", "codex", 3);
        for _ in 0..32 {
            ask()?;
        }
        assert!(ask().unwrap_err().is::<ToolLimit>());
        for (attempt, id) in [("a", "command:notice:n"), ("b", "command:owner")] {
            tx.execute(
                "INSERT INTO service_ops VALUES('n-a',?,?,?)",
                (
                    attempt,
                    serde_json::to_vec(&Principal::Person("person".into()))?,
                    id,
                ),
            )?;
            assert!(ask().is_err());
            tx.execute("INSERT INTO service_begin VALUES('n-a',?)", [attempt])?;
            if attempt == "a" {
                assert!(ask().is_err());
            }
        }
        ask()?;
        Ok(())
    }
}
