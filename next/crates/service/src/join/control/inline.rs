//! The result of a watched message in the answer to its sender. The notice
//! stays owed until the sender has seen that answer and went on with its turn.
use super::*;

/// Where the turn of the sender stood when it got the answer.
pub(crate) struct Offered {
    watch: String,
    caller: String,
    epoch: Option<String>,
    seq: u64,
}

#[cfg(test)]
impl Offered {
    pub(in crate::join) fn after(caller: &str, epoch: &str, seq: u64) -> Self {
        Self {
            watch: String::new(),
            caller: caller.into(),
            epoch: Some(epoch.into()),
            seq,
        }
    }
}

/// Whether the sender went on after the answer. `None` is not known yet.
fn went_on(event: &Value) -> Option<bool> {
    match event["event"].as_str()? {
        "turn_ended" => Some(matches!(
            event["stop_reason"].as_str(),
            Some("end_turn" | "EndTurn")
        )),
        "exit" => Some(false),
        "update" => match event["update"]["sessionUpdate"].as_str()? {
            "agent_message_chunk" | "agent_thought_chunk" | "tool_call" => Some(true),
            _ => None,
        },
        _ => None,
    }
}

impl Joined {
    /// Whether the watched message ended. Then its receipt has the result.
    pub(crate) fn inline_result(&self, operation: &str, watch: &str) -> Result<Option<Offered>> {
        let w = self.db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT call,caller,child,prompt,created_ms FROM agent_watches
                 WHERE call=? AND (state='open' OR notice='owed')",
                [watch],
                |r| {
                    Ok(Watch {
                        id: r.get(0)?,
                        caller: r.get(1)?,
                        child: r.get(2)?,
                        prompt: r.get(3)?,
                        created: r.get(4)?,
                    })
                },
            )?)
        })?;
        let service = self.select_account(&Request::Info(Info {
            tag: InfoTag::Info,
            session: w.child.clone(),
        }))?;
        let Some(outcome) = service.outcome_of(&w)? else {
            return Ok(None);
        };
        let text = format!(
            "{}\nThis result may already have been returned inline to your call {operation}; ignore it if you saw it.",
            notice_text(&w.child, &self.title_of(&w.child)?, &w.prompt, &outcome)
        );
        let (code, reason, reply) = match &outcome {
            Outcome::Finished(reason, reply) => ("finished", Some(&**reason), Some(reply.inline())),
            Outcome::Stopped(status) => ("stopped", Some(*status), None),
            Outcome::Ended => ("ended", None, None),
            Outcome::Withdrawn => ("withdrawn", None, None),
            Outcome::Drafted => ("held_as_draft", None, None),
        };
        let result = json!({"outcome":code,"stop_reason":reason,"reply_tail":reply,
            "read":read_hint(&w.child),"pending_work":null});
        let offered = self.db.write_with(|tx| {
            ensure!(
                tx.execute(
                    "UPDATE agent_watches SET state='ended',notice='owed',notice_text=?
                     WHERE call=? AND (state='open' OR notice='owed')",
                    (&text, &w.id),
                )? == 1,
                "already told"
            );
            tx.execute(
                "UPDATE agent_watches SET notice='dropped' WHERE call=? AND notice='owed'",
                [format!("{}-idle", w.id)],
            )?;
            let raw: String = tx.query_row(
                "SELECT receipt FROM agent_operations WHERE caller=? AND operation=?",
                (&w.caller, operation),
                |r| r.get(0),
            )?;
            let mut receipt: Value = serde_json::from_str(&raw)?;
            // The answer of a creation keeps its own body.
            if let Some(created) = receipt.get("result") {
                receipt["created"] = created.clone();
            }
            receipt["next"] = json!("Read the result in this receipt.");
            receipt["result"] = result;
            receipt["notify"] = json!("delivered_inline");
            tx.execute(
                "UPDATE agent_operations SET receipt=? WHERE caller=? AND operation=?",
                (receipt.to_string(), &w.caller, operation),
            )?;
            let at = tx
                .query_row(
                    "SELECT e.epoch,e.seq FROM transcript_events e JOIN service_runs r USING(session)
                     WHERE session=? AND e.epoch=r.worker ORDER BY e.seq DESC LIMIT 1",
                    [&w.caller],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let (epoch, seq) = at.unwrap_or_default();
            Ok(Offered {
                watch: w.id.clone(),
                caller: w.caller.clone(),
                epoch,
                seq,
            })
        })?;
        self.changed(&w.child);
        Ok(Some(offered))
    }

    /// Drops the notice once the sender went on after the answer. True says
    /// that there is nothing more to wait for.
    pub(crate) fn inline_seen(&self, offered: &Offered) -> Result<bool> {
        let (owed, seen) = self.db.read_with(|tx| {
            let owed = tx
                .prepare("SELECT 1 FROM agent_watches WHERE call=? AND notice='owed'")?
                .exists([&offered.watch])?;
            let mut stmt = tx.prepare(
                "SELECT frame FROM transcript_events WHERE session=? AND epoch=? AND seq>? ORDER BY seq LIMIT 500",
            )?;
            let mut rows = stmt.query((&offered.caller, &offered.epoch, offered.seq))?;
            while let Some(row) = rows.next()? {
                let Ok(raw) = serde_json::from_str::<Value>(row.get_ref(0)?.as_str()?) else {
                    continue;
                };
                if let Some(seen) = went_on(&raw["frame"]["event"]) {
                    return Ok((owed, Some(seen)));
                }
            }
            Ok((owed, None))
        })?;
        if owed && seen == Some(true) {
            self.db.write_with(|tx| {
                Ok(tx.execute(
                    "UPDATE agent_watches SET notice='dropped' WHERE call=? AND notice='owed'",
                    [&offered.watch],
                )?)
            })?;
        }
        Ok(!owed || seen.is_some())
    }
}
