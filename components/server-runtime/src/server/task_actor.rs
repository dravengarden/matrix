//! The actor `task:<id>` (Stage 9 of `chg-n24pzc-hub-sunset`). It keeps one
//! background command or one standalone browser. Nothing outside tests adds it
//! to a Home yet.
//!
//! It never prompts. The end of a command goes to `notices:<session>`, which
//! hands it to the session once.
use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};

use crate::actor_ledger::Connection;
use crate::actor_runtime::{ActorCall, ActorInput, Decision, RustActor};

pub mod browsers;
pub mod commands;
pub mod starts;

pub const PREFIX: &str = "task:";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "task", rename_all = "snake_case")]
pub enum Command {
    Command(commands::Command),
    Browser(browsers::Command),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Reply {
    Command(Box<commands::Seen>),
    Browser(browsers::Answer),
    Refused {
        code: String,
        message: String,
    },
    /// There is no such task.
    Unknown,
}

pub struct TaskActor;

pub enum Facts {
    Command(commands::Facts),
    Browser(browsers::Facts),
}

type Decided = Decision<(), Reply>;

impl RustActor for TaskActor {
    const COMPONENT: &'static str = "tasks";
    const PREFIX: &'static str = PREFIX;
    /// All of it is in the rows.
    type State = ();
    type Command = Command;
    type Facts = Facts;
    type Reply = Reply;

    fn facts(
        &self,
        db: &Connection,
        call: ActorCall<'_>,
        input: &ActorInput<Command>,
    ) -> Result<Facts> {
        let (id, now) = (id(call)?, call.now_ms);
        Ok(match input {
            ActorInput::Command(Command::Browser(command)) => {
                Facts::Browser(browsers::facts(db, id, now, command)?)
            }
            input => Facts::Command(commands::facts(db, id, now, input)?),
        })
    }

    fn apply(
        &self,
        call: ActorCall<'_>,
        _: Option<()>,
        input: ActorInput<Command>,
        facts: Facts,
    ) -> Result<Decided> {
        let (id, now) = (id(call)?, call.now_ms);
        match (input, facts) {
            (ActorInput::Command(Command::Browser(command)), Facts::Browser(facts)) => {
                browsers::apply(id, now, command, facts)
            }
            (input, Facts::Command(facts)) => commands::apply(id, now, input, facts),
            _ => bail!("wrong facts"),
        }
    }
}

fn id(call: ActorCall<'_>) -> Result<&str> {
    let id = call.actor.strip_prefix(PREFIX).context("not a task")?;
    if id.is_empty() {
        bail!("a task without an ID");
    }
    Ok(id)
}
