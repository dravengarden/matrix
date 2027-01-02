//! The model and effort with which a session begins. Every road on which another session
//! begins it asks here, so none can have a rule of its own.
use super::super::{calls, options, profiles};
use super::*;
use crate::generated::{Create, Fork};
use anyhow::Context;
use serde_json::Value;

pub(in crate::join) enum Beginning<'a> {
    /// It is not stored yet. The second part is what it copies or continues.
    New(&'a Create, Option<&'a Fork>),
    /// It waits for its first worker.
    Stored(&'a str),
}

/// Nothing means the usual one of the provider.
#[derive(Default)]
struct Uses {
    model: Option<String>,
    effort: Option<String>,
}

impl Uses {
    /// What is missing here comes from `next`.
    fn or(self, next: Self) -> Self {
        Self {
            model: self.model.or(next.model),
            effort: self.effort.or(next.effort),
        }
    }
}

impl Beginning<'_> {
    /// Each is what is named, else the one of the saved agent, else the one of
    /// the source.
    fn uses(&self, tx: &Transaction<'_>, owner: Option<&str>) -> Result<Uses> {
        let (c, fork) = match *self {
            Self::New(c, fork) => (c, fork),
            Self::Stored(session) => return stored(tx, session),
        };
        let mut uses = Uses {
            model: c.model.clone(),
            effort: c.effort.clone(),
        };
        let mut fixed = false;
        if let Some(agent) = &c.agent {
            let agent = profiles::current(tx, owner.unwrap_or_default(), agent)?;
            let (_, _, model, effort) = agent.runs();
            uses = uses.or(Uses { model, effort });
            fixed = !agent.overridable();
        }
        let Some(fork) = fork else { return Ok(uses) };
        let linked = (fork.target.as_ref()).filter(|t| t.linked == Some(true));
        if let Some(t) = linked
            && (fixed || t.inherit == Some(false) || provider_of(tx, &fork.source)? != c.provider)
        {
            return Ok(uses);
        }
        Ok(uses.or(stored(tx, &fork.source)?))
    }

    /// The code, if the session would run what only a person starts.
    pub(super) fn for_a_person(
        &self,
        tx: &Transaction<'_>,
        owner: Option<&str>,
        provider: &str,
    ) -> Result<Option<&'static str>> {
        // The other providers have nothing of this kind, so nothing is read.
        if !matches!(provider, "claude-code" | "codex") {
            return Ok(None);
        }
        if let Self::Stored(session) = *self
            && chosen_by_person(tx, session)?
        {
            return Ok(None);
        }
        let uses = self.uses(tx, owner)?;
        if let Self::Stored(session) = *self
            && let Some(allowed) = calls::asks::allowed(tx, session)?
            && uses.model.as_deref() == Some(allowed.model)
            && uses.effort.as_deref() == Some(allowed.effort)
        {
            return Ok(None);
        }
        Ok(persons_choice(
            provider,
            uses.model.as_deref(),
            uses.effort.as_deref(),
        ))
    }
}

/// Astra efforts that never need the approval of a person.
const OPEN_EFFORTS: &[&str] = &["low", "medium", "high", "default", "none", "minimal"];

/// The code for what a person alone starts, as in the old service: Fable, and
/// Astra with an effort above high.
pub(in crate::join) fn persons_choice(
    provider: &str,
    model: Option<&str>,
    effort: Option<&str>,
) -> Option<&'static str> {
    match provider {
        "claude-code" => model
            .is_some_and(|m| m.to_ascii_lowercase().contains("fable"))
            .then_some(FABLE),
        // The size of the context follows the name, as in the old rule.
        // Without a model Codex takes its default, which is Astra.
        "codex" => (model.is_none_or(|m| m.split('[').next().unwrap_or(m).ends_with("-astra"))
            && effort.is_some_and(|e| !OPEN_EFFORTS.contains(&e)))
        .then_some(ASTRA),
        _ => None,
    }
}

const FABLE: &str = "fable_explicit_user_request_required";
const ASTRA: &str = "astra_max_approval_required";

/// The reason for a code of `persons_choice`.
pub(super) fn reason(code: &str) -> Option<&'static str> {
    match code {
        FABLE => Some("Only a person starts Fable, so nothing was started"),
        ASTRA => {
            Some("Only a person starts Astra with an effort above high, so nothing was started")
        }
        _ => None,
    }
}

fn provider_of(tx: &Transaction<'_>, session: &str) -> Result<String> {
    Ok(Joined::registration_in(tx, session)?
        .context("unknown session")?
        .provider)
}

fn stored(tx: &Transaction<'_>, session: &str) -> Result<Uses> {
    let options = options::desired(tx, session, false, "service_options")?;
    let text = |name: &str| options.get(name).and_then(Value::as_str).map(str::to_owned);
    Ok(Uses {
        model: text("model"),
        effort: text("reasoning_effort"),
    })
}

/// A person changed the model or the effort after the session was made. That choice stands.
fn chosen_by_person(tx: &Transaction<'_>, session: &str) -> Result<bool> {
    let mut stmt = tx.prepare("SELECT principal FROM service_reviews WHERE session=?")?;
    let mut rows = stmt.query([session])?;
    while let Some(row) = rows.next()? {
        // Receipts of other kinds are written in another way.
        let Ok(record) = serde_json::from_slice::<Value>(&row.get::<_, Vec<u8>>(0)?) else {
            continue;
        };
        if record[0] == "set_option"
            && matches!(
                record[2]["option"].as_str(),
                Some("model" | "effort" | "reasoning_effort")
            )
            && serde_json::from_value::<Principal>(record[1].clone())?.signed_in()
        {
            return Ok(true);
        }
    }
    Ok(false)
}
