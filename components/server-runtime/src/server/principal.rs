//! The actor of one user, `principal:<user>`. It decides every change of the
//! user's preferences once they are in the Home ledger; its rows are written
//! in the commit of its turn. The rules are in `store/preferences/rules.rs`.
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
use crate::store::Store;
use crate::store::preferences::{
    rows::{self, Command, Facts, PreferenceTables, Reply},
    rules::{Decided, decide},
    session_supervisor::{SESSION_SUPERVISOR_SCOPE, edited},
    source::PreferenceCommands,
};

const COMPONENT: &str = "principal";
const PREFIX: &str = "principal:";

/// The documents are rows, because one can be larger than a state may be.
#[derive(Default, Serialize, Deserialize)]
pub struct Principal {
    /// Committed changes since the move.
    writes: u64,
}

pub struct PrincipalActor;

impl RustActor for PrincipalActor {
    const COMPONENT: &'static str = COMPONENT;
    const PREFIX: &'static str = PREFIX;
    type State = Principal;
    type Command = Command;
    type Facts = Option<Facts>;
    type Reply = Reply;

    fn facts(
        &self,
        db: &Connection,
        call: ActorCall<'_>,
        input: &ActorInput<Command>,
    ) -> Result<Option<Facts>> {
        match input {
            ActorInput::Command(Command::Write(write)) => {
                let operation = Some(write.operation.as_str());
                rows::facts(db, owner(call)?, &write.change.scope, operation).map(Some)
            }
            ActorInput::Command(Command::OptIn(_)) => {
                rows::facts(db, owner(call)?, SESSION_SUPERVISOR_SCOPE, None).map(Some)
            }
            _ => Ok(None),
        }
    }

    fn apply(
        &self,
        call: ActorCall<'_>,
        state: Option<Principal>,
        input: ActorInput<Command>,
        facts: Option<Facts>,
    ) -> Result<Decision<Principal, Reply>> {
        let owner = owner(call)?.to_owned();
        let writes = state.unwrap_or_default().writes + 1;
        let write = match input {
            ActorInput::Command(Command::OptIn(edit)) => {
                let facts = facts.context("missing facts")?;
                let Some(next) = edited(facts.document.as_deref(), &edit)? else {
                    return Ok(Decision::keep(Reply::Unchanged));
                };
                let encoded = serde_json::to_string(&next)?;
                let mut decision = Decision::change(Principal { writes }, Reply::Stored(next));
                decision.rows = Some(Box::new(move |home, _| {
                    home.core::<PreferenceTables, _>(|tx| {
                        rows::store_document(tx, &owner, SESSION_SUPERVISOR_SCOPE, &encoded)
                    })
                }));
                return Ok(decision);
            }
            ActorInput::Command(Command::Write(write)) => write,
            ActorInput::Command(Command::Settled { operation }) => {
                let mut decision = Decision::keep(Reply::Settled);
                decision.rows = Some(Box::new(move |home, _| {
                    home.core::<PreferenceTables, _>(|tx| rows::settled(tx, &owner, &operation))
                }));
                return Ok(decision);
            }
            ActorInput::Delivered(_) => bail!("a principal takes no messages"),
        };
        let facts = facts.context("missing facts")?;
        if facts.known_operation {
            return Ok(Decision::keep(Reply::Stale));
        }
        // The caller has decided the same on what it read, so another answer
        // here means that the document has changed since.
        let Decided::Store { next, privileged } =
            decide(facts.document.as_deref(), &write.change, write.authority)?
        else {
            return Ok(Decision::keep(Reply::Stale));
        };
        anyhow::ensure!(
            !privileged
                || write
                    .owed
                    .as_ref()
                    .is_some_and(|owed| owed.approval.is_some()),
            "a privileged change needs its approval"
        );
        let encoded = serde_json::to_string(&next)?;
        let mut decision = Decision::change(Principal { writes }, Reply::Stored(next));
        decision.rows = Some(Box::new(move |home, _| {
            home.core::<PreferenceTables, _>(|tx| rows::store(tx, &owner, &write, &encoded))
        }));
        Ok(decision)
    }
}

fn owner(call: ActorCall<'_>) -> Result<&str> {
    call.actor
        .strip_prefix(PREFIX)
        .filter(|owner| !owner.is_empty())
        .context("not a principal")
}

/// The principals of an open Home. Its owner decides when it closes.
struct Principals(Weak<HomeAdmissionHttpService>);

impl PreferenceCommands for Principals {
    fn command(
        &self,
        owner: &str,
        command: Command,
    ) -> Pin<Box<dyn Future<Output = Result<Reply>> + Send>> {
        let (home, actor) = (self.0.upgrade(), format!("{PREFIX}{owner}"));
        Box::pin(async move {
            let home = home.context("the Home has closed")?;
            // Each attempt is new for the ledger. The API's own operation ID
            // has its receipt among the rows, without a time limit.
            let op_id = format!("principal-{:032x}", rand::random::<u128>());
            let command = serde_json::to_value(command)?;
            let turn = home.command(COMPONENT, &actor, &op_id, command).await?;
            Ok(serde_json::from_value(
                turn.reply.context("the preference actor gave no answer")?,
            )?)
        })
    }
}

pub fn commands(home: &Arc<HomeAdmissionHttpService>) -> Arc<dyn PreferenceCommands> {
    Arc::new(Principals(Arc::downgrade(home)))
}

/// Connect the Store to the owners' actors. After a failure, reads and writes
/// go on where the preferences are, or fail; nothing is guessed.
pub async fn start(store: Option<&Store>, home: &Arc<HomeAdmissionHttpService>) {
    let (Some(store), Some(ledger)) = (store, home.ledger().await) else {
        return;
    };
    if let Err(error) = store.connect_preferences(&ledger, commands(home)).await {
        tracing::error!(
            error = format!("{error:#}"),
            "preferences not connected to the Home"
        );
    }
}

#[cfg(test)]
pub(super) mod tests;
