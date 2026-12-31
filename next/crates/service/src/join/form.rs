//! A form asks for content instead of a mere choice. Its answer travels as
//! `accept` plus one JSON object. The Pack decides on the offered option only.
use super::*;
use rusqlite::{OptionalExtension, Transaction};

const ACCEPT: &str = "accept";

pub(super) struct Form {
    /// The agent marked a field as a credential.
    secret: bool,
}

impl Form {
    /// Lenient: an unreadable form remains a question with plain choices.
    pub(super) fn of(tool: &Value) -> Option<Self> {
        let form = &tool["_cowboy"]["elicitation"];
        if form["mode"] != "form" {
            return None;
        }
        let fields = form["requestedSchema"]["properties"].as_object();
        Some(Self {
            secret: fields
                .into_iter()
                .flat_map(|f| f.values())
                .any(|f| f["format"] == "password" || f["_meta"]["codex"]["isSecret"] == true),
        })
    }
}

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_answers(session TEXT NOT NULL,id TEXT NOT NULL,
        content TEXT NOT NULL,PRIMARY KEY(session,id)) STRICT;",
    )?;
    Ok(())
}
pub(super) fn save(tx: &Transaction<'_>, session: &str, id: &str, content: &str) -> Result<()> {
    tx.execute(
        "INSERT INTO service_answers VALUES(?,?,?)",
        (session, id, content),
    )?;
    Ok(())
}
pub(super) fn stored(tx: &Transaction<'_>, session: &str, id: &str) -> Result<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT content FROM service_answers WHERE session=? AND id=?",
            (session, id),
            |r| r.get(0),
        )
        .optional()?)
}

/// The worker's form of an answer. An older reader of the ledger can still
/// decode this action. No option ID contains a brace.
pub(super) fn join(option: String, content: Option<&str>) -> Result<String> {
    let Some(content) = content else {
        return Ok(option);
    };
    ensure!(option == ACCEPT, "unbound answer");
    check(content)?;
    Ok(format!("{option}:{content}"))
}
pub(super) fn split(option: &str) -> (&str, Option<&str>) {
    match option
        .strip_prefix(ACCEPT)
        .and_then(|x| x.strip_prefix(':'))
    {
        Some(content) if content.starts_with('{') => (ACCEPT, Some(content)),
        _ => (option, None),
    }
}

fn check(content: &str) -> Result<()> {
    ensure!(
        content.starts_with('{')
            && serde_json::from_str::<Value>(content).is_ok_and(|v| v.is_object()),
        "expected one JSON object"
    );
    Ok(())
}
pub(crate) fn validate(option: &str, content: &str) -> Result<(), Problem> {
    if option != ACCEPT {
        return Err(problem("answer", "only possible with accept", option));
    }
    check(content).map_err(|e| problem("answer", &e.to_string(), ""))
}

impl Joined {
    pub(super) fn check_form(&self, session: &str, x: &Approve, state: &Value) -> Result<()> {
        let attempt = state["cursor"]["attempt_id"]
            .as_str()
            .context("missing attempt")?;
        let form = self
            .recorded_question(session, attempt, x.sequence)?
            .form
            .context("not accepted: this request offers choices only, it takes no answer")?;
        ensure!(
            !form.secret,
            "not accepted: secret input is not supported here"
        );
        Ok(())
    }
}

// The worker echoes only "accept". Resolve that receipt against the
// person-authored form for this worker. Never guess between attempts.
pub(super) fn confirmed(
    tx: &Transaction<'_>,
    session: &str,
    worker: &str,
    frame: &str,
) -> Result<Option<String>> {
    if !frame.contains("permission_resolved") {
        return Ok(None);
    }
    let Ok(raw) = serde_json::from_str::<Value>(frame) else {
        return Ok(None);
    };
    let event = &raw["frame"]["event"];
    if event["event"] != "permission_resolved" || event["option_id"] != ACCEPT {
        return Ok(None);
    }
    let Some(id) = event["request_id"].as_str() else {
        return Ok(None);
    };
    let request = machine_link::question_key(id);
    let mut q = tx.prepare(
        "SELECT t.action, a.content, p.outcome FROM attempts p
         JOIN link_targets t ON t.id=p.attempt_id
         JOIN effects e ON e.effect_id=t.id JOIN log l ON l.receipt=e.receipt
         JOIN service_answers a ON a.session=p.destination AND a.id=l.input_id
         WHERE p.destination=? AND t.worker=? AND l.actor=?",
    )?;
    let mut rows = q.query((session, worker, key(session)))?;
    let mut content = None;
    while let Some(row) = rows.next()? {
        let machine_link::Action::Permission {
            request: asked,
            option,
            ..
        } = serde_json::from_slice(row.get_ref(0)?.as_blob()?)?
        else {
            continue;
        };
        if asked != request {
            continue;
        }
        if let Some(outcome) = row.get::<_, Option<Vec<u8>>>(2)?
            && matches!(
                a::decode::<a::Outcome>(&outcome)?,
                a::Outcome::NotWritten(_)
            )
        {
            continue;
        }
        let text: String = row.get(1)?;
        if split(&option).1 != Some(text.as_str()) || content.is_some() {
            return Ok(None);
        }
        content = Some(text);
    }
    Ok(content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_form_takes_content() {
        let tool = |mode: &str, field: Value| json!({"title":"t","_cowboy":{"elicitation":{"mode":mode,"requestedSchema":{"properties":{"q":field}}}}});
        let secret = |v: &Value| Form::of(v).map(|f| f.secret);
        assert_eq!(secret(&json!({"title":"t"})), None);
        assert_eq!(secret(&tool("url", json!({}))), None);
        assert_eq!(secret(&tool("form", json!({"type":"string"}))), Some(false));
        for field in [
            json!({"format":"password"}),
            json!({"_meta":{"codex":{"isSecret":true}}}),
        ] {
            assert_eq!(secret(&tool("form", field)), Some(true));
        }
    }

    #[test]
    fn content_joins_and_splits() -> Result<()> {
        let content = r#"{"q":"a:b\n\"界\""}"#;
        let joined = join(ACCEPT.into(), Some(content))?;
        assert_eq!(split(&joined), (ACCEPT, Some(content)));
        assert_eq!(split("accept"), ("accept", None));
        assert_eq!(split("apply_network_policy_amendment:0").1, None);
        assert!(join("decline".into(), Some(content)).is_err());
        for bad in ["", "[]", "{", "{}{}", " {}", "1"] {
            assert!(validate(ACCEPT, bad).is_err(), "{bad}");
        }
        assert!(validate("decline", "{}").is_err());
        assert!(validate(ACCEPT, "{}").is_ok());
        Ok(())
    }
}
