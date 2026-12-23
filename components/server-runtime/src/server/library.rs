//! The `library` actor, one per Home. For now it keeps the two orders of the
//! sidebar once they are in the Home ledger; the Hub still decides them.
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Weak},
    time::Duration,
};

use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use super::home_admission_http::HomeAdmissionHttpService;
use crate::actor_ledger::{Connection, CoreTx};
use crate::actor_runtime::{ActorCall, ActorInput, CoreRows, Decision, RustActor};
use crate::core::Hub;
use crate::session_folders::SessionFolders;
use crate::store::Store;
use crate::store::library::{
    LibraryCommands, folders,
    rows::{self, Command, LibraryTables, Reply},
};

const LIBRARY: &str = "library";

/// The lists are rows, because one can be larger than a state may be.
#[derive(Default, Serialize, Deserialize)]
pub struct Library {
    /// Committed changes since the move.
    writes: u64,
}

/// What a command needs of the rows.
pub enum Facts {
    None,
    /// The list that the command replaces.
    Order(Option<String>),
    Folders(SessionFolders),
}

/// Only this actor writes the rows, and a turn commits only on the state it
/// has read. So the facts still hold.
fn write(rows: impl FnOnce(&CoreTx<'_, LibraryTables>) -> Result<()> + Send + 'static) -> CoreRows {
    Box::new(move |home, _| home.core::<LibraryTables, _>(rows))
}

pub struct LibraryActor;

impl RustActor for LibraryActor {
    const COMPONENT: &'static str = LIBRARY;
    const PREFIX: &'static str = LIBRARY;
    type State = Library;
    type Command = Command;
    type Facts = Facts;
    type Reply = Reply;

    fn facts(
        &self,
        db: &Connection,
        _: ActorCall<'_>,
        input: &ActorInput<Command>,
    ) -> Result<Facts> {
        Ok(match input {
            ActorInput::Command(Command::SetOrder { key, .. }) => {
                Facts::Order(rows::order(db, key)?)
            }
            ActorInput::Command(Command::Folders(_)) => Facts::Folders(folders::read(db)?.tree()?),
            _ => Facts::None,
        })
    }

    fn apply(
        &self,
        call: ActorCall<'_>,
        state: Option<Library>,
        input: ActorInput<Command>,
        facts: Facts,
    ) -> Result<Decision<Library, Reply>> {
        ensure!(call.actor == LIBRARY, "a Home has one library");
        let ActorInput::Command(command) = input else {
            bail!("the library takes no messages");
        };
        let library = Library {
            writes: state.unwrap_or_default().writes + 1,
        };
        let mut decision = Decision::change(library, Reply::Stored);
        decision.rows = Some(match (command, facts) {
            (Command::SetOrder { key, keys }, Facts::Order(stored)) => {
                let value = serde_json::to_string(&keys)?;
                if stored.as_ref() == Some(&value) {
                    return Ok(Decision::keep(Reply::Unchanged));
                }
                write(move |tx| rows::set_order(tx, &key, &value))
            }
            (Command::Folders(change), Facts::Folders(tree)) => {
                let written = folders::decide(tree, &change)?;
                let now = chrono::Utc::now().timestamp_millis();
                write(move |tx| folders::write(tx, &written, now))
            }
            (Command::Forget { sessions }, _) => write(move |tx| {
                sessions
                    .iter()
                    .try_for_each(|session| folders::forget(tx, session).map(drop))
            }),
            _ => bail!("the library read something else"),
        });
        Ok(decision)
    }
}

/// The library of an open Home. Its owner decides when it closes.
struct Commands(Weak<HomeAdmissionHttpService>);

impl LibraryCommands for Commands {
    fn command(&self, command: Command) -> Pin<Box<dyn Future<Output = Result<Reply>> + Send>> {
        let home = self.0.upgrade();
        Box::pin(async move {
            let home = home.context("the Home has closed")?;
            // Each attempt is new for the ledger: a whole list replaces the
            // last one, so repeating it changes nothing.
            let op_id = format!("library-{:032x}", rand::random::<u128>());
            let command = serde_json::to_value(command)?;
            let turn = home.command(LIBRARY, LIBRARY, &op_id, command).await?;
            Ok(serde_json::from_value(
                turn.reply.context("the library gave no answer")?,
            )?)
        })
    }

    fn closed(&self) -> bool {
        self.0.strong_count() == 0
    }
}

pub fn commands(home: &Arc<HomeAdmissionHttpService>) -> Arc<dyn LibraryCommands> {
    Arc::new(Commands(Arc::downgrade(home)))
}

/// Connect the Store to the library. After a failure, orders are written where
/// they are, or stay pending; nothing is guessed.
pub async fn start(store: Option<&Store>, home: &Arc<HomeAdmissionHttpService>) {
    let (Some(store), Some(ledger)) = (store, home.ledger().await) else {
        return;
    };
    if let Err(error) = store.connect_library(&ledger, commands(home)).await {
        tracing::error!(
            error = format!("{error:#}"),
            "the sidebar orders are not connected to the Home"
        );
    }
}

/// Before the Home closes: hand it the orders that still wait in the write
/// queue. The queue itself is emptied only afterwards.
pub async fn settle(store: Option<&Store>, hub: &Hub) {
    let Some(store) = store else {
        return;
    };
    if !store.library_is_home().await {
        return;
    }
    if let Some(barrier) = hub.store_barrier() {
        let _ = tokio::time::timeout(Duration::from_secs(5), barrier).await;
    }
    if !store.settle_library().await {
        tracing::warn!("the last sidebar order was not stored");
    }
}

#[cfg(test)]
pub(super) mod tests;
