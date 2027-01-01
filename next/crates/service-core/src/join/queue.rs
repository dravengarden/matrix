//! The actor revision orders edits against dispatch. The original submission
//! stays immutable for operation replay, even across multiple replacements.
use super::*;
use rusqlite::{OptionalExtension, Transaction};

pub(super) fn validate(edit: &Request, prior: &str, proposal: &a::Proposal) -> Result<()> {
    let mut state: Value = serde_json::from_str(prior)?;
    let order: Vec<Id> = serde_json::from_value(state["cursor"]["queue"].clone())?;
    let next = edit
        .edited_order(order)
        .context("not accepted: queue changed")?;
    state["cursor"]["queue"] = json!(next);
    let dropped = match edit {
        Request::Withdraw(x) => std::slice::from_ref(&x.prompt),
        Request::Clear(x) => &x.expected,
        _ => &[],
    };
    state["prompts"]
        .as_array_mut()
        .context("missing prompts")?
        .retain(|p| !dropped.iter().any(|id| p["id"] == *id));
    if let (Request::SendNow(x), Some(effect)) = (edit, proposal.effects.first()) {
        let sent: Value = serde_json::from_str(&effect.payload)?;
        ensure!(
            effect.kind == "write_prompt"
                && sent["prompt"]["prompt"] == x.prompt
                && serde_json::from_str::<Value>(&proposal.state)?["cursor"]["queue"]
                    == json!(next[1..]),
            "invalid queue edit"
        );
        return Ok(());
    }
    ensure!(
        proposal.effects.is_empty() && serde_json::from_str::<Value>(&proposal.state)? == state,
        "invalid queue edit"
    );
    Ok(())
}

pub(super) fn save(
    tx: &Transaction<'_>,
    session: &str,
    decision: &str,
    edit: &Request,
) -> Result<()> {
    // Binding a write effect sets attempt, even before the link claims it.
    let targets = match edit {
        Request::Withdraw(x) => std::slice::from_ref(&x.prompt),
        Request::Replace(x) => std::slice::from_ref(&x.prompt),
        Request::SendNow(x) => std::slice::from_ref(&x.prompt),
        Request::Clear(x) => x.expected.as_slice(),
        Request::Reorder(x) => x.expected.as_slice(),
        _ => bail!("invalid queue edit"),
    };
    for prompt in targets {
        let id = command(prompt);
        ensure!(tx.query_row("SELECT EXISTS(SELECT 1 FROM service_ops WHERE session=?1 AND id=?2
            AND attempt IS NULL AND NOT EXISTS(SELECT 1 FROM service_dropped WHERE session=?1 AND id=?2))",
            (session,&id),|r|r.get::<_,bool>(0))?,"not accepted: prompt already dispatched");
        match edit {
            Request::Withdraw(_) | Request::Clear(_) => {
                tx.execute(
                    "INSERT INTO service_dropped(session,id,decision) VALUES(?,?,?)",
                    (session, &id, decision),
                )?;
            }
            Request::Replace(_) => {
                ensure!(
                    calls_notice::origin(tx, session, prompt)?.is_none(),
                    "call notice text is fixed"
                );
                tx.execute(
                    "INSERT INTO service_replacements(session,id,decision) VALUES(?,?,?)
                ON CONFLICT(session,id) DO UPDATE SET decision=excluded.decision",
                    (session, &id, decision),
                )?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Whether another session took this prompt out of the queue.
pub(super) fn by_agent(tx: &Transaction<'_>, session: &str, id: &str) -> Result<bool> {
    let by: Option<Vec<u8>> = tx
        .query_row(
            "SELECT o.principal FROM service_dropped d JOIN service_ops o
             ON o.session=d.session AND o.id=d.decision WHERE d.session=? AND d.id=?",
            (session, id),
            |r| r.get(0),
        )
        .optional()?;
    Ok(by.is_some_and(|by| matches!(apart::read_principal(&by), Ok(Principal::Agent(_)))))
}

impl Joined {
    /// The prompt as it would be sent now.
    pub(super) fn prompt_body(
        &self,
        session: &str,
        id: &str,
        data: &Value,
    ) -> Result<Option<uploads::More>> {
        let Some(text) = data["first"]["text"]
            .as_str()
            .or_else(|| data["prompt"]["text"].as_str())
        else {
            return Ok(None);
        };
        let more = self.more(session, id, text)?;
        let text = self.effective_text(session, id, more.as_ref().map_or(text, |m| &m.text))?;
        Ok(Some(uploads::More {
            text,
            content: more.and_then(|m| m.content),
        }))
    }

    pub(super) fn effective_text(&self, session: &str, id: &str, original: &str) -> Result<String> {
        let decision: Option<String> = self.db.read_with(|tx| {
            Ok(tx
                .query_row(
                    "SELECT decision FROM service_replacements WHERE session=? AND id=?",
                    (session, id),
                    |r| r.get(0),
                )
                .optional()?)
        })?;
        let Some(decision) = decision else {
            return Ok(original.into());
        };
        let edit = self.message(session, &decision)?;
        ensure!(
            edit["tag"] == "replace"
                && edit["by"] == "person"
                && edit["prompt"].as_str() == id.strip_prefix("command:"),
            "wrong replacement"
        );
        Ok(edit["text"].as_str().context("missing replacement")?.into())
    }
}
