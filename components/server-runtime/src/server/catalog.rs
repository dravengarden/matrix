//! The actor of one owner's catalog, `catalog:<user>`: agents, what they may
//! use, and routes. It decides every change once the catalog is in the Home
//! ledger; its rows are written in the commit of its turn. The rules are those
//! of the SQL tables, see `store/agents/home/change.rs`. Until a person moves
//! the catalog, nothing gives this actor a command.
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Weak},
};

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};

use super::home_admission_http::HomeAdmissionHttpService;
use crate::actor_ledger::Connection;
use crate::actor_runtime::{ActorCall, ActorInput, Decision, RustActor};
use crate::store::agents::home::{
    Order, Reply, Write, decide,
    place::CatalogCommands,
    rows::{self, CatalogTables, Rows},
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
    type Command = Order;
    /// Only a write needs the rows.
    type Facts = Option<Rows>;
    type Reply = Reply;

    fn facts(
        &self,
        db: &Connection,
        call: ActorCall<'_>,
        input: &ActorInput<Order>,
    ) -> Result<Option<Rows>> {
        match input {
            ActorInput::Command(Order::Write(_)) => Rows::read(db, owner(call)?).map(Some),
            ActorInput::Command(Order::Settled { .. } | Order::Finished) => Ok(None),
            ActorInput::Delivered(_) => bail!("a catalog takes no messages"),
        }
    }

    fn apply(
        &self,
        call: ActorCall<'_>,
        state: Option<Catalog>,
        input: ActorInput<Order>,
        before: Option<Rows>,
    ) -> Result<Decision<Catalog, Reply>> {
        let ActorInput::Command(order) = input else {
            bail!("a catalog takes no messages")
        };
        let owner = owner(call)?.to_owned();
        let state = state.unwrap_or_default();
        let write = match order {
            Order::Write(write) => write,
            Order::Finished => return Ok(Decision::keep(Reply::Settled)),
            Order::Settled { write } => {
                let mut decision = Decision::change(state, Reply::Settled);
                decision.rows = Some(Box::new(move |home, _| {
                    home.core::<CatalogTables, _>(|tx| rows::settle(tx, &owner, &write))
                }));
                return Ok(decision);
            }
        };
        let before = before.context("the actor has read no rows")?;
        let (reply, after) = decide(&owner, &before, &write.command);
        let Some(after) = after else {
            return Ok(Decision::keep(reply));
        };
        let writes = state.writes + 1;
        let mut decision = Decision::change(Catalog { writes }, reply);
        decision.rows = Some(Box::new(move |home, _| {
            home.core::<CatalogTables, _>(|tx| {
                after.store(&before, tx, &owner)?;
                rows::owe(tx, &owner, &write, &after)
            })
        }));
        Ok(decision)
    }
}

/// The catalogs of an open Home. Its owner decides when it closes.
struct Catalogs(Weak<HomeAdmissionHttpService>);

impl Catalogs {
    fn order(
        &self,
        owner: &str,
        order: Order,
    ) -> impl Future<Output = Result<Reply>> + Send + 'static {
        let (home, actor) = (self.0.upgrade(), format!("{PREFIX}{owner}"));
        async move {
            let home = home.context("the Home has closed")?;
            // Each attempt is new for the ledger. A repeated change is refused
            // by its rows, which it has changed already.
            let op_id = format!("catalog-{:032x}", rand::random::<u128>());
            let order = serde_json::to_value(order)?;
            let turn = home
                .command(CatalogActor::COMPONENT, &actor, &op_id, order)
                .await?;
            Ok(serde_json::from_value(
                turn.reply.context("the catalog gave no answer")?,
            )?)
        }
    }
}

impl CatalogCommands for Catalogs {
    fn write(
        &self,
        owner: &str,
        write: Write,
    ) -> Pin<Box<dyn Future<Output = Result<Reply>> + Send>> {
        Box::pin(self.order(owner, Order::Write(Box::new(write))))
    }

    fn settled(
        &self,
        owner: &str,
        write: &str,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send>> {
        let answer = self.order(
            owner,
            Order::Settled {
                write: write.into(),
            },
        );
        Box::pin(async { answer.await.map(drop) })
    }

    fn finished(&self, owner: &str) -> Pin<Box<dyn Future<Output = Result<()>> + Send>> {
        // An actor's lane goes to the next turn only after the commit, also
        // when the caller has gone. A turn that had to wait and whose caller
        // has gone never runs.
        let answer = self.order(owner, Order::Finished);
        Box::pin(async { answer.await.map(drop) })
    }
}

pub fn commands(home: &Arc<HomeAdmissionHttpService>) -> Arc<dyn CatalogCommands> {
    Arc::new(Catalogs(Arc::downgrade(home)))
}

fn owner(call: ActorCall<'_>) -> Result<&str> {
    call.actor
        .strip_prefix(PREFIX)
        .filter(|owner| !owner.is_empty())
        .context("not a catalog")
}

#[cfg(test)]
pub(super) mod tests;
