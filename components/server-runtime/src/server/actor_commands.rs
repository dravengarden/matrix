//! How the Controller gives a client's command to the actor that has the queue
//! of a session (Stage 7 of `chg-n24pzc-hub-sunset`), and what it hears back.
use std::sync::{Arc, OnceLock};

use futures::future::BoxFuture;

use crate::{
    core::ACTOR_REFUSAL,
    matrix_session_rules::session::{Command, Event, Origin, Refusal},
    prompt_origin::{DeliveryOrigin, RequestCaller},
};

/// One command. The same `op` again has no second effect.
pub struct ActorCommand {
    pub session: String,
    pub op: String,
    pub rule: Command,
    /// Text and content of the item that the command brings.
    pub text: Option<(String, Vec<serde_json::Value>)>,
    /// The ID of a Send now, whose wait a client may ask about.
    pub request: Option<String>,
    /// The Controller made the message ID, and makes it again for a retry.
    pub again: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Done {
        events: Vec<Event>,
        /// A prompt left with this command.
        sent: bool,
    },
    /// The actor took it before, and did nothing now. A Send now says whether
    /// it still waits.
    Repeated {
        waiting: Option<bool>,
    },
    Refused(Refusal),
    /// The actor cannot be reached, and it is certain that nothing is stored.
    NotStored,
    /// The actor cannot be reached, and nobody knows whether it is stored.
    Unknown,
}

pub trait ActorCommands: Send + Sync {
    fn give(&self, command: ActorCommand) -> BoxFuture<'_, Answer>;
}

/// The way to the actors, once there are any.
#[derive(Default)]
pub struct Source(OnceLock<Arc<dyn ActorCommands>>);

impl Source {
    pub fn install(&self, commands: Arc<dyn ActorCommands>) -> bool {
        self.0.set(commands).is_ok()
    }

    pub async fn give(&self, command: ActorCommand) -> Answer {
        match self.0.get() {
            Some(commands) => commands.give(command).await,
            None => Answer::NotStored,
        }
    }
}

#[must_use]
pub fn origin(from: DeliveryOrigin) -> Origin {
    match from {
        DeliveryOrigin::Owner => Origin::Owner,
        DeliveryOrigin::Automation => Origin::Automation,
        DeliveryOrigin::Peer { from_session } => Origin::Peer { from_session },
        own => Origin::controller(&own.to_prompt_origin().source),
    }
}

#[must_use]
pub fn by(caller: &RequestCaller) -> Origin {
    origin(DeliveryOrigin::from_caller(caller))
}

/// Shown when a command certainly did not get through.
pub const NOT_STORED: &str =
    "The queue of this session cannot be reached now. Nothing was changed; try again shortly.";
/// Shown when nobody knows. The client keeps its copy and asks again.
pub const UNKNOWN: &str = "It is not known whether the queue of this session took this. Matrix checks before it does it again.";

/// Why the actor refused, for a person.
#[must_use]
pub const fn reason(refusal: Refusal) -> &'static str {
    match refusal {
        Refusal::Trashed => "This session is in the Trash. Nothing was changed.",
        Refusal::Controlled => {
            "This conversation is controlled by its parent's call or by an Automation run."
        }
        Refusal::Missing => "this message no longer exists",
        Refusal::IdInUse => "This message id is already in use, or it needs a new one.",
        Refusal::StartsFail => {
            "The session failed, and this scheduled prompt cannot start it again by itself. The draft is kept; send it yourself or retry the session."
        }
        Refusal::Steered => {
            "this message is currently being delivered; try again once delivery settles"
        }
        Refusal::TooLate => "This prompt may have reached the agent already.",
        Refusal::NotCurrent
        | Refusal::NotUnconfirmed
        | Refusal::NotSought
        | Refusal::NotIdle
        | Refusal::Stays(_) => ACTOR_REFUSAL,
    }
}
