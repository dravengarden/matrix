//! How the Controller gives a client's command to the actor that has the queue
//! of a session (Stage 7 of `chg-n24pzc-hub-sunset`), and what it hears back.
use std::sync::{Arc, OnceLock};

use anyhow::Result;
use futures::future::BoxFuture;

use crate::{
    core::{ACTOR_REFUSAL, PAUSE_NEEDS_A_PERSON},
    matrix_session_rules::{
        session::{Ask, Command, Event, Origin, Refusal},
        transfer::{Reason, Record},
        work,
    },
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

/// What the other owner of a draft asks of a session.
pub struct Transfer {
    pub session: String,
    /// Never used for a second attempt.
    pub id: String,
    pub ask: Ask,
    /// Text and content of the draft that comes, or of the copy of the one that
    /// goes.
    pub text: Option<(String, Vec<serde_json::Value>)>,
}

/// A draft of one session for another.
pub struct Moved {
    pub from: String,
    pub draft: String,
    pub to: String,
    pub by: Origin,
}

/// A lease that has not ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenLease {
    pub session: String,
    pub work: String,
    pub state: work::LeaseState,
}

/// Why the automatic prompts of a session wait for its owner.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct HeldPrompts {
    pub id: i64,
    pub since_ms: i64,
    /// Those of all sessions on its account, and not only its own.
    pub account: bool,
}

pub trait ActorCommands: Send + Sync {
    fn give(&self, command: ActorCommand) -> BoxFuture<'_, Answer>;

    /// What the session answered to the transfer, now or before. After an error
    /// nobody knows whether it was stored; [`Ask::Answer`] makes it certain.
    /// None: the end of a transfer that the session never heard of.
    fn transfer(&self, transfer: Transfer) -> BoxFuture<'_, Result<Option<Record>>>;

    /// Move a draft between two actors. An error is that of the session that
    /// should take it.
    fn move_draft(self: Arc<Self>, draft: Moved) -> BoxFuture<'static, Result<Answer, Reason>>;

    /// End the moves between actors that an earlier process left open.
    fn settle_moves(&self) -> BoxFuture<'_, Result<()>>;

    /// Work for the session asks for something. None: the session took the same
    /// command before.
    fn work<'a>(
        &'a self,
        session: &'a str,
        command: work::Command,
    ) -> BoxFuture<'a, Result<Option<work::Answer>>>;

    /// What the session knows of its work. Nothing changes.
    fn look<'a>(&'a self, session: &'a str, items: work::Look)
    -> BoxFuture<'a, Result<work::Seen>>;

    /// The leases of this kind that have not ended, of all sessions: session, work
    /// and state.
    ///
    /// # Errors
    /// When the ledger cannot be read.
    fn open_leases(&self, kind: work::WorkKind) -> Result<Vec<OpenLease>>;

    /// The transfers of the library that have not ended, by session.
    ///
    /// # Errors
    /// When the ledger cannot be read.
    fn open_transfers(&self) -> Result<Vec<(String, String)>>;

    /// What holds the automatic prompts of the session until its owner lets them go
    /// on.
    fn held_prompts<'a>(&'a self, session: &'a str) -> BoxFuture<'a, Result<Vec<HeldPrompts>>>;

    /// End these holds of the session's automatic prompts. What is gone already, or
    /// holds something else, is left alone. Only a command of the owner may call this.
    fn release_prompts<'a>(
        &'a self,
        session: &'a str,
        holds: Vec<i64>,
    ) -> BoxFuture<'a, Result<()>>;
}

/// The way to the actors, once there are any.
#[derive(Default)]
pub struct Source(OnceLock<Arc<dyn ActorCommands>>);

impl Source {
    pub fn install(&self, commands: Arc<dyn ActorCommands>) -> bool {
        self.0.set(commands).is_ok()
    }

    /// None while no session belongs to an actor.
    #[must_use]
    pub fn actors(&self) -> Option<&Arc<dyn ActorCommands>> {
        self.0.get()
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
        Refusal::NeedsPerson => PAUSE_NEEDS_A_PERSON,
        Refusal::StartsFail => {
            "The session failed, and this automatic prompt cannot start it again by itself. It is kept; send it yourself or retry the session."
        }
        Refusal::Steered => {
            "this message is currently being delivered; try again once delivery settles"
        }
        Refusal::Held => "This draft is being moved. Try again shortly.",
        Refusal::Clear(refusal) => refusal.reason(),
        Refusal::Setting(refusal) => refusal.reason(),
        Refusal::WrapUp(refusal) => refusal.reason(),
        Refusal::TooLong => "This is more than a session keeps of its title and options.",
        Refusal::NotIdle => "Wait for the current turn to finish before you change this.",
        Refusal::TooLate => "This prompt may have reached the agent already.",
        Refusal::NotCurrent
        | Refusal::NotUnconfirmed
        | Refusal::NotSought
        | Refusal::Stays(_)
        | Refusal::Work(_) => ACTOR_REFUSAL,
    }
}

/// Why the other session did not take a draft. This one still has it.
#[must_use]
pub const fn not_moved(reason: Reason) -> &'static str {
    match reason {
        Reason::Trashed | Reason::Reserved => {
            "The other session is in the Trash, or on its way there. The draft was not moved."
        }
        Reason::Present => "The other session has this draft already. It was not moved.",
        Reason::Missing | Reason::Held | Reason::Changed | Reason::NeverTold => {
            "The other session did not take the draft. It was not moved; try again shortly."
        }
    }
}
