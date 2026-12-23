//! The actor of one owner's catalog, `catalog:<user>`: agents, what they may
//! use, and routes. It decides every change once the catalog is in the Home
//! ledger; its rows are written in the commit of its turn. The rules are those
//! of the SQL tables, see `store/agents/home/change.rs`.
//!
//! No Home runs it yet, and the main Store has the catalog.
use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};

use crate::actor_ledger::Connection;
use crate::actor_runtime::{ActorCall, ActorInput, Decision, RustActor};
use crate::store::agents::home::{
    Command, Reply, decide,
    rows::{CatalogTables, Rows},
};

const PREFIX: &str = "catalog:";

/// The rows are the catalog. This makes every change of them a new revision
/// of the actor, so a turn that read older rows cannot commit.
#[derive(Default, Serialize, Deserialize)]
pub struct Catalog {
    /// Committed changes since the import.
    writes: u64,
}

pub struct CatalogActor;

impl RustActor for CatalogActor {
    const COMPONENT: &'static str = "catalog";
    const PREFIX: &'static str = PREFIX;
    type State = Catalog;
    type Command = Command;
    type Facts = Rows;
    type Reply = Reply;

    fn facts(
        &self,
        db: &Connection,
        call: ActorCall<'_>,
        input: &ActorInput<Command>,
    ) -> Result<Rows> {
        match input {
            ActorInput::Command(_) => Rows::read(db, owner(call)?),
            ActorInput::Delivered(_) => bail!("a catalog takes no messages"),
        }
    }

    fn apply(
        &self,
        call: ActorCall<'_>,
        state: Option<Catalog>,
        input: ActorInput<Command>,
        before: Rows,
    ) -> Result<Decision<Catalog, Reply>> {
        let ActorInput::Command(command) = input else {
            bail!("a catalog takes no messages")
        };
        let owner = owner(call)?.to_owned();
        let (reply, after) = decide(&owner, &before, &command);
        let Some(after) = after else {
            return Ok(Decision::keep(reply));
        };
        let writes = state.unwrap_or_default().writes + 1;
        let mut decision = Decision::change(Catalog { writes }, reply);
        decision.rows = Some(Box::new(move |home, _| {
            home.core::<CatalogTables, _>(|tx| after.store(&before, tx, &owner))
        }));
        Ok(decision)
    }
}

fn owner(call: ActorCall<'_>) -> Result<&str> {
    call.actor
        .strip_prefix(PREFIX)
        .filter(|owner| !owner.is_empty())
        .context("not a catalog")
}

#[cfg(test)]
mod tests;
