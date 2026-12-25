//! What the notices of a session were told of its handoffs. The actor keeps it, and
//! its number is the only one that there is.
use anyhow::Result;
use serde::Deserialize;

use super::ledger::NoticeTables;
use crate::{
    actor_ledger::Connection,
    store::{Store, ledger_place::Source},
};

/// The last handoff of `session` that its notices know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Told {
    pub session: String,
    pub by: Option<String>,
    pub revision: u64,
}

/// For the notices of a session that the Hub has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Handoff {
    /// This session has the work now. None: a person goes on in the old one.
    Replaced { by: Option<String>, revision: u64 },
    /// It is to be purged.
    Drain { revision: u64 },
}

#[derive(Deserialize)]
struct Stored {
    state: Option<State>,
}

#[derive(Deserialize)]
struct State {
    #[serde(default)]
    handoff: Option<Last>,
}

#[derive(Deserialize)]
struct Last {
    by: Option<String>,
    revision: u64,
}

fn all(db: &Connection) -> Result<Vec<Told>> {
    let mut rows = db.prepare(
        "SELECT substr(actor, 9), state FROM actors
         WHERE actor >= 'notices:' AND actor < 'notices;'",
    )?;
    let rows = rows.query_map([], |row| Ok((row.get(0)?, row.get::<_, Vec<u8>>(1)?)))?;
    let mut all = Vec::new();
    for row in rows {
        let (session, state) = row?;
        let stored: Stored = serde_json::from_slice(&state)?;
        let last = stored.state.and_then(|state| state.handoff);
        all.extend(last.map(|last| Told {
            session,
            by: last.by,
            revision: last.revision,
        }));
    }
    Ok(all)
}

impl Store {
    /// Whether the main Store certainly has the notices. While they move, or when
    /// the ledger cannot be read, it is not certain.
    #[must_use]
    pub fn notices_are_in_main(&self) -> bool {
        let source = self.moved.notices.place.source();
        source.is_some_and(|source| matches!(*source, Source::Main))
    }

    /// Every handoff that the notices know. None while the main Store has them.
    ///
    /// # Errors
    /// When the ledger has them, and cannot be read.
    pub async fn told_handoffs(&self) -> Result<Option<Vec<Told>>> {
        let stay = self.stay::<NoticeTables>().await?;
        match stay.home() {
            Some(home) => Ok(Some(home.read::<NoticeTables, _>(all).await?)),
            None => Ok(None),
        }
    }
}
