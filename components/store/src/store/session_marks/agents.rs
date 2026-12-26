//! The agents of the sessions whose state is with an actor. The main Store keeps their
//! rows of `sessions`, but those of `session_agents` are old.
use super::{
    BTreeMap, Ledger, LeftOut, Mark, Result, Store, bail, compare, ensure, owner_in, spawn_blocking,
};
use crate::{
    actor_ledger::LocalCas,
    ledger_format::has_table,
    session_binding::rows::{Place, part},
    session_details::rows::{Agent, agents},
    store::provider_accounts::revocation::valid_number,
};
use std::collections::BTreeSet;

use rusqlite::Connection;

/// A session in the main Store, with its Machine, its account and its mark.
pub(in crate::store) type Known = (String, Option<String>, Option<String>, Option<String>);

/// The columns of [`Known`], as `FROM` them.
pub(in crate::store) const KNOWN: &str = "SELECT s.id,s.machine_id,s.provider_account_id,\
     CAST(m.value AS TEXT) FROM sessions s \
     LEFT JOIN settings m ON m.key='session_ledger:session:'||s.id";

/// Who has the agents of some sessions.
#[derive(Default)]
pub(in crate::store) struct Moved {
    /// With its Machine and its agents, from the ledger.
    there: BTreeMap<String, (Option<String>, Vec<Agent>)>,
    /// Nobody can say it now.
    pub(in crate::store) unknown: BTreeSet<String>,
}

impl Moved {
    pub(in crate::store) fn agents(&self, session: &str) -> Option<&[Agent]> {
        self.there.get(session).map(|(_, agents)| agents.as_slice())
    }

    /// Something changes the agents of this session, so nobody can say them yet.
    pub(in crate::store) fn leave_open(&mut self, session: String) {
        self.there.remove(&session);
        self.unknown.insert(session);
    }

    /// Whether the main Store has them.
    pub(in crate::store) fn is_here(&self, session: &str) -> bool {
        !self.there.contains_key(session) && !self.unknown.contains(session)
    }

    /// The agents of this account that are in the ledger, each with its session and its
    /// Machine.
    pub(in crate::store) fn of_account<'a>(
        &'a self,
        account: &'a str,
    ) -> impl Iterator<Item = (&'a String, &'a Option<String>, &'a Agent)> {
        let all = self.there.iter().flat_map(|(session, (machine, agents))| {
            agents.iter().map(move |agent| (session, machine, agent))
        });
        all.filter(move |(.., agent)| agent.account.as_deref() == Some(account))
    }
}

impl Store {
    /// Give it the open ledger. Until then nobody knows the agents of a session with a
    /// mark.
    pub fn connect_moved_agents(&self, ledger: &Ledger) {
        let _ = self.moved.sessions.agents_ledger.set(ledger.clone());
    }

    /// Whoever decides by them calls it in his transaction, after he has taken the lock of
    /// the owner's account registry: whoever changes an agent in the ledger holds that lock
    /// as well.
    pub(in crate::store) async fn moved_agents(&self, known: Vec<Known>) -> Moved {
        // Marks can be missing then, so any session may have its agents elsewhere.
        if let Some(reason) = self.every_session_held() {
            tracing::warn!(reason, "the agents of all sessions are unknown");
            return Moved {
                there: BTreeMap::new(),
                unknown: known.into_iter().map(|(id, ..)| id).collect(),
            };
        }
        let marked = known.iter().filter(|(.., mark)| mark.is_some());
        let marked: BTreeSet<_> = marked.map(|(id, ..)| id.clone()).collect();
        let read = match self.moved.sessions.agents_ledger.get().cloned() {
            Some(ledger) => spawn_blocking(move || read(&ledger, known))
                .await
                .map_err(Into::into)
                .and_then(|read| read),
            None if marked.is_empty() => return Moved::default(),
            None => Err(anyhow::anyhow!("the ledger is not open")),
        };
        read.unwrap_or_else(|error| {
            let error = format!("{error:#}");
            tracing::warn!(error, "the agents of the moved sessions are unknown");
            Moved {
                there: BTreeMap::new(),
                unknown: marked,
            }
        })
    }
}

fn read(ledger: &Ledger, known: Vec<Known>) -> Result<Moved> {
    let cas = ledger.cas().clone();
    ledger.read(|db| {
        let mut moved = Moved::default();
        let has_parts = has_table(db, "core_session_parts")?;
        for (id, machine, account, mark) in known {
            let found = is_there(db, &id, mark.as_deref(), has_parts)
                .and_then(|there| there.then(|| numbered(db, &cas, &id)).transpose());
            match found {
                Ok(None) => {}
                Ok(Some(mut all)) => {
                    if all.is_empty() {
                        all.push(Agent {
                            agent_no: 1,
                            active: true,
                            provider: String::new(),
                            account,
                            exit: None,
                        });
                    }
                    moved.there.insert(id, (machine, all));
                }
                Err(error) => {
                    let error = format!("{error:#}");
                    tracing::warn!(session = %id, error, "the agents of a session are unknown");
                    moved.unknown.insert(id);
                }
            }
        }
        Ok(moved)
    })
}

/// Whether the ledger has the agents of the session. Only one that agrees with the mark can
/// say who has them.
fn is_there(db: &Connection, session: &str, mark: Option<&str>, has_parts: bool) -> Result<bool> {
    let there = has_parts && part(db, session)?.place != Place::Main;
    let mark: Option<Mark> = mark.map(serde_json::from_str).transpose()?;
    let owner = owner_in(db, session)?.map(|(owner, _)| owner);
    match compare(mark.as_ref(), owner).left_out {
        Some(LeftOut::Unavailable(reason)) => bail!(reason),
        Some(LeftOut::Moved { .. }) => Ok(there),
        None if there => bail!("the ledger has the agents of a session that is with the Hub"),
        None => Ok(false),
    }
}

/// All its agents.
fn numbered(db: &Connection, cas: &LocalCas, session: &str) -> Result<Vec<Agent>> {
    let all = agents(db, cas, session)?;
    ensure!(
        all.iter().all(|agent| valid_number(agent.agent_no)),
        "an agent without a valid number"
    );
    Ok(all)
}
