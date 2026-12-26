//! The agents of the sessions whose state is with an actor. The main Store keeps their
//! rows of `sessions`, but those of `session_agents` are old.
use super::{
    BTreeMap, Ledger, LeftOut, Mark, Result, Store, bail, compare, owner_in, spawn_blocking,
};
use crate::{
    ledger_format::has_table,
    session_binding::rows::{Place, part},
    session_details::rows::{Agent, agents},
};
use anyhow::Context as _;
use rusqlite::Connection;

/// A session in the main Store, with its Machine, its account and its mark.
pub(in crate::store) type Known = (String, Option<String>, Option<String>, Option<String>);

/// The columns of [`Known`], as `FROM` them.
pub(in crate::store) const KNOWN: &str = "SELECT s.id,s.machine_id,s.provider_account_id,\
     CAST(m.value AS TEXT) FROM sessions s \
     LEFT JOIN settings m ON m.key='session_ledger:session:'||s.id";

/// Every session whose agents are in the ledger, with its Machine.
#[derive(Default)]
pub(in crate::store) struct Moved(BTreeMap<String, (Option<String>, Vec<Agent>)>);

impl Moved {
    pub(in crate::store) fn agents(&self, session: &str) -> Option<&[Agent]> {
        self.0.get(session).map(|(_, agents)| agents.as_slice())
    }

    /// The agents of this account, each with its session and its Machine.
    pub(in crate::store) fn of_account<'a>(
        &'a self,
        account: &'a str,
    ) -> impl Iterator<Item = (&'a String, &'a Option<String>, &'a Agent)> {
        let all = self.0.iter().flat_map(|(session, (machine, agents))| {
            agents.iter().map(move |agent| (session, machine, agent))
        });
        all.filter(move |(.., agent)| agent.account.as_deref() == Some(account))
    }
}

impl Store {
    /// Give it the open ledger. Until then nobody knows the agents of a session with a
    /// mark.
    pub fn connect_moved_agents(&self, ledger: &Ledger) {
        let _ = self.moved.sessions.ledger.set(ledger.clone());
    }

    /// Those of these sessions whose agents are in the ledger. Whoever decides by them
    /// calls it in his transaction, after he has taken the lock of the owner's account
    /// registry: whoever changes an agent there holds that lock as well.
    ///
    /// # Errors
    /// When it is not certain who has the agents of one of them, or they cannot be read.
    pub(in crate::store) async fn moved_agents(&self, known: Vec<Known>) -> Result<Moved> {
        let Some(ledger) = self.moved.sessions.ledger.get().cloned() else {
            if let Some((id, ..)) = known.iter().find(|(.., mark)| mark.is_some()) {
                bail!("the agents of session {id} are unknown, because the ledger is not open");
            }
            return Ok(Moved::default());
        };
        spawn_blocking(move || {
            let cas = ledger.cas().clone();
            ledger.read(|db| {
                if !has_table(db, "core_session_parts")? {
                    return Ok(Moved::default());
                }
                let mut moved = BTreeMap::new();
                for (id, machine, account, mark) in known {
                    if !is_there(db, &id, mark.as_deref())
                        .with_context(|| format!("find the agents of session {id}"))?
                    {
                        continue;
                    }
                    let mut all = agents(db, &cas, &id)
                        .with_context(|| format!("read the agents of session {id}"))?;
                    if all.is_empty() {
                        all.push(Agent {
                            agent_no: 1,
                            active: true,
                            provider: String::new(),
                            account,
                            exit: None,
                        });
                    }
                    moved.insert(id, (machine, all));
                }
                Ok(Moved(moved))
            })
        })
        .await?
        .context("read the agents of the moved sessions")
    }
}

/// Whether the ledger has the agents of the session.
fn is_there(db: &Connection, session: &str, mark: Option<&str>) -> Result<bool> {
    if part(db, session)?.place != Place::Main {
        return Ok(true);
    }
    let Some(mark) = mark else {
        return Ok(false);
    };
    // Only a ledger that agrees with the mark can say that the main Store has them.
    let mark: Mark = serde_json::from_str(mark)?;
    let owner = owner_in(db, session)?.map(|(owner, _)| owner);
    match compare(Some(&mark), owner).left_out {
        Some(LeftOut::Unavailable(reason)) => bail!(reason),
        _ => Ok(false),
    }
}
