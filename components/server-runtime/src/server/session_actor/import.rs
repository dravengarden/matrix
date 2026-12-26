//! The move of a session from the Hub to its actor, and the way back
//! (`chg-n24pzc-hub-sunset`). Neither sends, starts or stops anything. Nothing
//! outside tests moves a session yet.
//!
//! [`moves`] has the steps in their order, [`build`] makes the state, and
//! [`back`] makes the rows of the main Store. Here is what the actor does in
//! the two commits that decide.
use std::collections::BTreeSet;

use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Known, Reply, SessionActor, Text, done, load, shown, timers};
use crate::{
    actor_ledger::prompts_held,
    actor_runtime::{CoreRows, Decision},
    matrix_session_rules::{
        session::{Session, State},
        snapshot,
    },
    session_import::{self, Ids, Refusal, Transfer},
    session_rows::{self as rows, Body, PromptKey, SessionTables, Stage},
};

pub mod at_rest;
pub mod back;
pub mod births;
pub mod build;
pub mod moves;
#[cfg(test)]
pub mod rehearsal;
#[cfg(test)]
pub(in crate::server) mod tests;

/// Why a session stays where it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stays(pub Vec<Refusal>);

impl Stays {
    /// Nothing, if there is no reason.
    fn check(reasons: impl IntoIterator<Item = Refusal>) -> Result<(), Self> {
        let reasons: BTreeSet<_> = reasons.into_iter().collect();
        if reasons.is_empty() {
            return Ok(());
        }
        Err(Self(reasons.into_iter().collect()))
    }
}

impl std::fmt::Display for Stays {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let reasons: Vec<_> = self.0.iter().map(Refusal::to_string).collect();
        write!(f, "the session cannot move: {}", reasons.join(", "))
    }
}

impl std::error::Error for Stays {}

/// Everything that the actor takes over.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Import {
    /// The number of this move.
    pub generation: u64,
    /// Only the first commit of a keyed birth consumes its reservation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    birth: Option<String>,
    pub state: State,
    pub texts: Vec<(String, Text)>,
    pub ids: Ids,
    pub transfers: Vec<Transfer>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "to", rename_all = "snake_case")]
pub enum Move {
    Actor(Box<Import>),
    /// The main Store has the rows of exactly this state.
    Hub {
        state: Box<State>,
    },
}

impl SessionActor {
    pub(super) fn moves(
        &self,
        id: &str,
        now_ms: i64,
        state: Option<Value>,
        step: Move,
        known: &Known,
    ) -> Result<Decision<Value, Reply>> {
        match step {
            Move::Actor(import) => {
                ensure!(known.generation.is_none(), "an actor has this session");
                self.takes(id, now_ms, *import)
            }
            Move::Hub { state: stored } => {
                let generation = known.generation.context("the Hub has this session")?;
                let state = load(state)?;
                ensure!(state == *stored, "the session has changed since");
                Stays::check(back::refusals(&state))?;
                Stays::check(back::holds_prompts(known.prompts_held))?;
                self.leaves(id, now_ms, generation, &state)
            }
        }
    }

    fn takes(&self, id: &str, now_ms: i64, import: Import) -> Result<Decision<Value, Reply>> {
        let Import {
            generation,
            birth,
            mut state,
            texts,
            ids,
            transfers,
        } = import;
        if let Some(trash) = self.hub.as_ref().and_then(|hub| hub.trash_facts(id)) {
            state.in_trash(trash);
        }
        let bodies = texts.iter().map(|(item, text)| {
            let json = serde_json::to_string(text)?;
            Ok((item.clone(), Body::stage(&self.cas, json)?))
        });
        let bodies = bodies.collect::<Result<Vec<_>>>()?;
        let wakes = build::wakes(&state, generation, now_ms)?;
        let encoded = snapshot::encode::<Session>(&state)?;
        let shown: shown::Texts = texts.iter().cloned().collect();
        let after = self.show(id, Some(generation), &state, shown, Vec::new());
        let mut decision = Decision::change(serde_json::from_slice(&encoded)?, done());
        decision.wakes = wakes;
        let (hub, session) = (self.hub.clone(), id.to_owned());
        decision.after = after.map(|show| {
            let and_forget = move || {
                show();
                if let Some(hub) = hub {
                    hub.left_for_actor(&session);
                }
            };
            Box::new(and_forget) as crate::actor_runtime::AfterCommit
        });
        let (cas, id) = (self.cas.clone(), id.to_owned());
        let write: CoreRows = Box::new(move |home, _| {
            home.core::<SessionTables, _>(|tx| {
                rows::take(tx, &id)?;
                if let Some(digest) = &birth {
                    ensure!(generation == 1, "a birth is the first move");
                    crate::store::session_marks::births::keyed::seal(tx, &id, digest)?;
                }
                ensure!(
                    rows::generation(tx, &id)? == Some(generation),
                    "the session has moved in between"
                );
                ensure!(rows::item_ids(tx, &id)?.is_empty(), "old texts are left");
                for (item, body) in bodies {
                    rows::put_item(tx, &id, &item, body)?;
                }
                session_import::write_ids(tx, &id, &ids, now_ms)?;
                session_import::write_transfers(tx, &id, &transfers)?;
                session_import::check_written(tx, &id, &ids, &transfers)?;
                let stored = rows::item_ids(tx, &id)?;
                ensure!(stored.len() == texts.len(), "the texts differ");
                for (item, text) in &texts {
                    let json = rows::item(tx, &cas, &id, item)?;
                    let stored: Text = serde_json::from_str(&json.context("a text is missing")?)?;
                    ensure!(stored == *text, "the texts differ");
                }
                Ok(())
            })
        });
        decision.rows = Some(write);
        Ok(decision)
    }
}

impl SessionActor {
    /// The actor stays behind without prompts, and refuses every command.
    fn leaves(
        &self,
        id: &str,
        now_ms: i64,
        generation: u64,
        state: &State,
    ) -> Result<Decision<Value, Reply>> {
        let empty = State::new(state.identity.clone(), state.status);
        let empty = snapshot::encode::<Session>(&empty)?;
        let mut decision = Decision::change(serde_json::from_slice(&empty)?, done());
        let unconfirmed = state.sent.as_ref().map(|sent| sent.epoch);
        let payer = self.payer(id);
        let id = id.to_owned();
        let write: CoreRows = Box::new(move |home, _| {
            home.core::<SessionTables, _>(|tx| {
                // Another session of the account may have used it up since the decision.
                Stays::check(back::holds_prompts(prompts_held(tx, &payer)?))?;
                ensure!(
                    rows::generation(tx, &id)? == Some(generation),
                    "the session has moved in between"
                );
                if let Some(epoch) = unconfirmed {
                    let key = PromptKey {
                        session: &id,
                        generation,
                        epoch,
                    };
                    rows::set_prompt(tx, key, Stage::Parked, None, now_ms)?;
                }
                session_import::back::hand_over(tx, &id)
            })
        });
        decision.rows = Some(write);
        Ok(decision)
    }
}
