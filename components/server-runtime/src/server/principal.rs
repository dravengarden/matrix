//! The actor of one user, `principal:<user>`. It decides every change of the
//! user's preferences once they are in the Home ledger; its rows are written
//! in the commit of its turn. The rules are in `store/preferences/rules.rs`.
//! It also keeps what the user has seen of tasks and the user's notification
//! deliveries, and asks for each push.
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Weak},
};

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};

use super::home_admission_http::HomeAdmissionHttpService;
use crate::actor_ledger::{Connection, EffectClass};
use crate::actor_runtime::{ActorCall, ActorInput, Decision, Delivered, NewEffect, RustActor};
use crate::store::Store;
use crate::store::preferences::{
    rows::{self, Command, Facts, PreferenceTables, Reply},
    rules::{Decided, decide},
    session_supervisor::{SESSION_SUPERVISOR_SCOPE, edited},
    source::PreferenceCommands,
};
use crate::store::task_notifications::{
    acknowledgements::{self, AcknowledgementCommands, AcknowledgementTables},
    ledger::{self, NotificationTables, Outcome},
};

pub(super) const COMPONENT: &str = "principal";
const PREFIX: &str = "principal:";
/// The effect that sends one push.
pub(super) const PUSH: &str = "push";

/// The documents are rows, because one can be larger than a state may be.
#[derive(Default, Serialize, Deserialize)]
pub struct Principal {
    /// Committed changes since the move.
    writes: u64,
}

/// Commands of all domains are distinct by their `do`.
#[derive(Deserialize)]
#[serde(untagged)]
pub enum PrincipalCommand {
    Preferences(Command),
    Notifications(ledger::Command),
    Acknowledgements(acknowledgements::Command),
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum PrincipalReply {
    Preferences(Reply),
    Done,
}

/// What the host reports of a push.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pushed {
    effect_id: String,
    outcome: String,
    #[serde(default)]
    result: serde_json::Value,
}

pub struct PrincipalActor;

impl RustActor for PrincipalActor {
    const COMPONENT: &'static str = COMPONENT;
    const PREFIX: &'static str = PREFIX;
    type State = Principal;
    type Command = PrincipalCommand;
    type Facts = Option<Facts>;
    type Reply = PrincipalReply;

    fn facts(
        &self,
        db: &Connection,
        call: ActorCall<'_>,
        input: &ActorInput<PrincipalCommand>,
    ) -> Result<Option<Facts>> {
        let ActorInput::Command(PrincipalCommand::Preferences(command)) = input else {
            return Ok(None);
        };
        match command {
            Command::Write(write) => {
                let operation = Some(write.operation.as_str());
                rows::facts(db, owner(call)?, &write.change.scope, operation).map(Some)
            }
            Command::OptIn(_) => {
                rows::facts(db, owner(call)?, SESSION_SUPERVISOR_SCOPE, None).map(Some)
            }
            Command::Settled { .. } => Ok(None),
        }
    }

    fn apply(
        &self,
        call: ActorCall<'_>,
        state: Option<Principal>,
        input: ActorInput<PrincipalCommand>,
        facts: Option<Facts>,
    ) -> Result<Decision<Principal, PrincipalReply>> {
        let owner = owner(call)?.to_owned();
        match input {
            ActorInput::Command(PrincipalCommand::Preferences(command)) => {
                preferences(owner, state, command, facts)
            }
            ActorInput::Command(PrincipalCommand::Notifications(command)) => {
                Ok(notification(owner, call.op_id, command))
            }
            ActorInput::Command(PrincipalCommand::Acknowledgements(command)) => {
                let mut decision = Decision::keep(PrincipalReply::Done);
                decision.rows = Some(Box::new(move |home, _| {
                    home.core::<AcknowledgementTables, _>(|tx| {
                        acknowledgements::store(tx, &owner, &command)
                    })
                }));
                Ok(decision)
            }
            ActorInput::Delivered(Delivered::Effect { payload }) => pushed(owner, payload),
            ActorInput::Delivered(_) => bail!("a principal takes no messages"),
        }
    }
}

/// Take an occurrence, or claim deliveries together with the effect that sends
/// them.
fn notification(
    owner: String,
    op_id: &str,
    command: ledger::Command,
) -> Decision<Principal, PrincipalReply> {
    let mut decision = Decision::keep(PrincipalReply::Done);
    decision.rows = Some(match command {
        ledger::Command::Push {
            endpoint,
            dedupe_keys,
        } => {
            let push = format!("push/{op_id}");
            decision.effects = vec![NewEffect {
                effect_id: push.clone(),
                // A repeat is wanted: the promise is at least once.
                class: EffectClass::Idempotent,
                payload: serde_json::json!({"kind": PUSH}),
            }];
            Box::new(move |home, _| {
                home.core::<NotificationTables, _>(|tx| {
                    ledger::claim(tx, &owner, &endpoint, &dedupe_keys, &push)
                })
            })
        }
        take @ ledger::Command::Take { .. } => Box::new(move |home, _| {
            home.core::<NotificationTables, _>(|tx| ledger::take(tx, &owner, &take))
        }),
    });
    decision
}

fn pushed(
    owner: String,
    payload: serde_json::Value,
) -> Result<Decision<Principal, PrincipalReply>> {
    let pushed = Pushed::deserialize(payload)?;
    // Without a conclusive answer the deliveries are due again.
    let outcomes: Vec<(String, Outcome)> = if pushed.outcome == "applied" {
        serde_json::from_value(pushed.result)?
    } else {
        Vec::new()
    };
    let mut decision = Decision::keep(PrincipalReply::Done);
    decision.rows = Some(Box::new(move |home, _| {
        home.core::<NotificationTables, _>(|tx| {
            ledger::settle(tx, &owner, &pushed.effect_id, &outcomes)
        })
    }));
    Ok(decision)
}

fn preferences(
    owner: String,
    state: Option<Principal>,
    command: Command,
    facts: Option<Facts>,
) -> Result<Decision<Principal, PrincipalReply>> {
    let writes = state.unwrap_or_default().writes + 1;
    let write = match command {
        Command::OptIn(edit) => {
            let facts = facts.context("missing facts")?;
            let Some(next) = edited(facts.document.as_deref(), &edit)? else {
                return Ok(Decision::keep(PrincipalReply::Preferences(
                    Reply::Unchanged,
                )));
            };
            let encoded = serde_json::to_string(&next)?;
            let mut decision = Decision::change(
                Principal { writes },
                PrincipalReply::Preferences(Reply::Stored(next)),
            );
            decision.rows = Some(Box::new(move |home, _| {
                home.core::<PreferenceTables, _>(|tx| {
                    rows::store_document(tx, &owner, SESSION_SUPERVISOR_SCOPE, &encoded)
                })
            }));
            return Ok(decision);
        }
        Command::Write(write) => write,
        Command::Settled { operation } => {
            let mut decision = Decision::keep(PrincipalReply::Preferences(Reply::Settled));
            decision.rows = Some(Box::new(move |home, _| {
                home.core::<PreferenceTables, _>(|tx| rows::settled(tx, &owner, &operation))
            }));
            return Ok(decision);
        }
    };
    let facts = facts.context("missing facts")?;
    if facts.known_operation {
        return Ok(Decision::keep(PrincipalReply::Preferences(Reply::Stale)));
    }
    // The caller has decided the same on what it read, so another answer
    // here means that the document has changed since.
    let Decided::Store { next, privileged } =
        decide(facts.document.as_deref(), &write.change, write.authority)?
    else {
        return Ok(Decision::keep(PrincipalReply::Preferences(Reply::Stale)));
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
    let mut decision = Decision::change(
        Principal { writes },
        PrincipalReply::Preferences(Reply::Stored(next)),
    );
    decision.rows = Some(Box::new(move |home, _| {
        home.core::<PreferenceTables, _>(|tx| rows::store(tx, &owner, &write, &encoded))
    }));
    Ok(decision)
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

/// Give the user's actor one command that has no answer.
pub(super) async fn notify(
    home: &HomeAdmissionHttpService,
    owner: &str,
    command: impl Serialize,
) -> Result<()> {
    let actor = format!("{PREFIX}{owner}");
    let op_id = format!("notify-{:032x}", rand::random::<u128>());
    let command = serde_json::to_value(command)?;
    home.command(COMPONENT, &actor, &op_id, command).await?;
    Ok(())
}

impl AcknowledgementCommands for Principals {
    fn acknowledge(
        &self,
        owner: &str,
        command: acknowledgements::Command,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send>> {
        let (home, owner) = (self.0.upgrade(), owner.to_owned());
        Box::pin(async move {
            let home = home.context("the Home has closed")?;
            notify(&home, &owner, command).await
        })
    }
}

/// Find the acknowledgements, also when there is no Home. Until this has
/// succeeded nothing answers about them.
pub async fn connect_acknowledgements(
    store: Option<&Store>,
    home: Option<&Arc<HomeAdmissionHttpService>>,
) {
    let Some(store) = store else { return };
    let ledger = match home {
        Some(home) => home.ledger().await.map(|ledger| (home, ledger)),
        None => None,
    };
    let commands = ledger
        .as_ref()
        .map(|(home, ledger)| (ledger, acknowledgement_commands(home)));
    if let Err(error) = store.connect_acknowledgements(commands).await {
        tracing::error!(
            error = format!("{error:#}"),
            "task acknowledgements did not move to the Home, or cannot be read"
        );
    }
}

pub(super) fn acknowledgement_commands(
    home: &Arc<HomeAdmissionHttpService>,
) -> Arc<dyn AcknowledgementCommands> {
    Arc::new(Principals(Arc::downgrade(home)))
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
