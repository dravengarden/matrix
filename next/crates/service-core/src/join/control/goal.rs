//! A native continuation has no separate Matrix command. Follow its worker
//! until a terminal report or a settled goal, without rereading older turns.
use super::*;

#[derive(Default, Clone)]
pub(in crate::join) struct Progress {
    cursor: u64,
    active: bool,
    running: Option<String>,
    completed: Option<String>,
    reply: GoalReply,
    last: Option<(String, Reply)>,
    terminal: bool,
    sealed: bool,
}

impl Progress {
    fn finish(&mut self, reason: String) {
        let text = self.reply.take_text();
        // The worker contract stays exact. Neither it nor the more
        // permissive notification rule may be evaluated on a prefix or tail.
        self.terminal = terminal_delegation_status(&text).is_some();
        self.last = Some((reason, tail(&text)));
    }

    fn observe(&mut self, e: &Value) {
        if e["event"] == "turn_ended" {
            let reason = e["stop_reason"].as_str().unwrap_or("end_turn").to_owned();
            if let Some(last) = &mut self.last {
                last.0 = reason;
            } else {
                self.finish(reason);
            }
        } else if e["event"] == "update" {
            let u = &e["update"];
            self.reply.observe(u);
            if !matches!(
                u["sessionUpdate"].as_str(),
                Some("session_info_update" | "cowboy_goal_update")
            ) {
                return;
            }
            let meta = &u["_meta"];
            match meta["cowboyGoal"]["status"].as_str() {
                Some("active") => self.active = true,
                Some("paused" | "blocked" | "limited" | "complete" | "cleared") => {
                    self.active = false
                }
                _ => {}
            }
            let turn = &meta["cowboyGoalTurn"];
            if let Some(id) = turn["turnId"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 128)
            {
                match turn["phase"].as_str() {
                    Some("started") if self.running.as_deref() != Some(id) => {
                        self.running = Some(id.into());
                        self.reply = GoalReply::default();
                    }
                    Some("completed")
                        if self.completed.as_deref() != Some(id)
                            && self.running.as_deref().is_none_or(|r| r == id) =>
                    {
                        self.running = None;
                        self.completed = Some(id.into());
                        let reason = turn["stopReason"].as_str().unwrap_or("end_turn");
                        self.finish(reason.into());
                    }
                    _ => {}
                }
            }
        }
        self.sealed =
            self.running.is_none() && self.last.is_some() && (!self.active || self.terminal);
    }
}

impl Joined {
    pub(super) fn goal_result(&self, w: &Watch, attempt: &str) -> Result<Option<Outcome>> {
        let mut progress = self
            .runtime
            .lock()
            .unwrap()
            .goals
            .remove(&w.id)
            .unwrap_or_default();
        let stopped = self.db.read_with(|tx| {
            let mut stmt = tx.prepare(
                "SELECT t.seq,t.frame FROM service_begin b JOIN transcript_events t
             ON t.session=b.session AND t.epoch=b.worker AND t.seq>max(b.position,?1)
             WHERE b.attempt=?2 AND b.session=?3 ORDER BY t.seq",
            )?;
            let mut rows = stmt.query((progress.cursor, attempt, &w.child))?;
            while let Some(row) = rows.next()? {
                let frame: Value = serde_json::from_str(row.get_ref(1)?.as_str()?)?;
                let e = &frame["frame"]["event"];
                match e["event"].as_str() {
                    Some("exit") => return Ok(Some("exited")),
                    Some("turn_started") => return Ok(Some("interrupted")),
                    _ => {}
                }
                progress.cursor = row.get(0)?;
                progress.observe(e);
                if progress.sealed {
                    break;
                }
            }
            Ok(None)
        })?;
        if let Some(reason) = stopped {
            return Ok(Some(Outcome::Stopped(reason)));
        }
        if progress.sealed {
            return Ok(Some(match progress.last {
                Some((reason, reply)) => Outcome::Finished(reason, reply),
                None => Outcome::Ended,
            }));
        }
        self.runtime
            .lock()
            .unwrap()
            .goals
            .insert(w.id.clone(), progress);
        Ok(None)
    }
}

// Same boundaries as the worker in components/wire/src/delegation_goal.rs.

/// Exact executor contract lines, not a quote of the contract or prose
/// mentioning a status. Use the same predicate at the worker and Controller.
#[must_use]
pub fn terminal_delegation_status(text: &str) -> Option<&'static str> {
    let mut fence = None;
    let mut status = None;
    for line in text.lines().map(str::trim) {
        if let Some(marker) = ["```", "~~~"]
            .into_iter()
            .find(|marker| line.starts_with(marker))
        {
            if fence == Some(marker) {
                fence = None;
            } else if fence.is_none() {
                fence = Some(marker);
            }
            continue;
        }
        if fence.is_some() {
            continue;
        }
        status = match line {
            "STATUS: done" => Some("done"),
            "STATUS: done_with_concerns" => Some("done_with_concerns"),
            "STATUS: blocked" => Some("blocked"),
            "STATUS: needs_context" => Some("needs_context"),
            _ => status,
        };
    }
    status
}

/// Forward collection of the final assistant message of one native turn.
/// Session metadata (including its reconciled goal), usage and thoughts are
/// not message boundaries. New tool calls and distinct assistant IDs are;
/// late updates to an already-started tool must not erase a final report.
#[derive(Debug, Clone, Default)]
pub struct GoalReply {
    text: String,
    message_id: Option<String>,
}

impl GoalReply {
    pub fn observe(&mut self, update: &Value) {
        match update["sessionUpdate"].as_str() {
            Some("agent_message_chunk") => {
                if let Some(id) = update["messageId"].as_str()
                    && self.message_id.as_deref() != Some(id)
                {
                    self.text.clear();
                    self.message_id = Some(id.to_owned());
                }
                if let Some(text) = update.pointer("/content/text").and_then(Value::as_str) {
                    self.text.push_str(text);
                }
            }
            Some("tool_call") => *self = Self::default(),
            _ => {}
        }
    }

    pub fn take_text(&mut self) -> String {
        std::mem::take(self).text
    }
}

#[test]
fn notification_urgency_does_not_complete_an_active_worker_goal() {
    let mut p = Progress {
        active: true,
        ..Progress::default()
    };
    p.reply.text = format!("Status: blocked - waiting\n{}", "字".repeat(2000));
    p.observe(&serde_json::json!({"event":"turn_ended"}));
    assert!(!p.sealed);
    p.observe(&serde_json::json!({"event":"update","update":{
        "sessionUpdate":"cowboy_goal_update","_meta":{"cowboyGoal":{"status":"paused"}}
    }}));
    assert!(p.sealed);
    let (_, reply) = p.last.unwrap();
    assert_eq!(reply.urgent, Some("STATUS: blocked"));
    assert!(reply.inline().starts_with("STATUS: blocked\n…"));
    assert_eq!(reply.inline().chars().count(), EXCERPT_CHARS + 1);
}
