//! The model with which a session begins. Every road on which another session
//! begins it asks here, so none can have a rule of its own.
use super::super::{options, profiles};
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

impl Beginning<'_> {
    /// What is named, else the one of the saved agent, else the one of the
    /// source. Nothing means the usual one of the provider.
    fn model(&self, tx: &Transaction<'_>, owner: Option<&str>) -> Result<Option<String>> {
        let (c, fork) = match *self {
            Self::New(c, fork) => (c, fork),
            Self::Stored(session) => return stored(tx, session),
        };
        if c.model.is_some() {
            return Ok(c.model.clone());
        }
        let mut fixed = false;
        if let Some(agent) = &c.agent {
            let agent = profiles::current(tx, owner.unwrap_or_default(), agent)?;
            let (_, _, model, _) = agent.runs();
            if model.is_some() {
                return Ok(model);
            }
            fixed = !agent.overridable();
        }
        let Some(fork) = fork else { return Ok(None) };
        let linked = (fork.target.as_ref()).filter(|t| t.linked == Some(true));
        if let Some(t) = linked
            && (fixed || t.inherit == Some(false) || provider_of(tx, &fork.source)? != c.provider)
        {
            return Ok(None);
        }
        stored(tx, &fork.source)
    }

    /// Whether the session would run what only a person starts.
    pub(super) fn for_a_person(
        &self,
        tx: &Transaction<'_>,
        owner: Option<&str>,
        provider: &str,
    ) -> Result<bool> {
        if let Self::Stored(session) = *self
            && chosen_by_person(tx, session)?
        {
            return Ok(false);
        }
        // The other providers have no such model, so nothing is read for them.
        Ok(provider == "claude-code" && persons_model(provider, self.model(tx, owner)?.as_deref()))
    }
}

/// Fable is started by a person alone, as in the old service.
pub(in crate::join) fn persons_model(provider: &str, model: Option<&str>) -> bool {
    provider == "claude-code" && model.is_some_and(|m| m.to_ascii_lowercase().contains("fable"))
}

fn provider_of(tx: &Transaction<'_>, session: &str) -> Result<String> {
    Ok(Joined::registration_in(tx, session)?
        .context("unknown session")?
        .provider)
}

fn stored(tx: &Transaction<'_>, session: &str) -> Result<Option<String>> {
    let options = options::desired(tx, session, false, "service_options")?;
    Ok((options.get("model"))
        .and_then(Value::as_str)
        .map(str::to_owned))
}

/// A person changed the model after the session was made. That choice stands.
fn chosen_by_person(tx: &Transaction<'_>, session: &str) -> Result<bool> {
    let mut stmt = tx.prepare("SELECT principal FROM service_reviews WHERE session=?")?;
    let mut rows = stmt.query([session])?;
    while let Some(row) = rows.next()? {
        // Receipts of other kinds are written in another way.
        let Ok(record) = serde_json::from_slice::<Value>(&row.get::<_, Vec<u8>>(0)?) else {
            continue;
        };
        if record[0] == "set_option"
            && record[2]["option"] == "model"
            && serde_json::from_value::<Principal>(record[1].clone())?.signed_in()
        {
            return Ok(true);
        }
    }
    Ok(false)
}
