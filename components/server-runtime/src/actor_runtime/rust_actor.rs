//! Actors whose rules are Rust. They use the same turns, queue and effects as
//! a Pack, but need no worker process. The rules stay in a pure crate; the
//! type that implements `RustActor` only connects them to the host.
use std::panic::{AssertUnwindSafe, catch_unwind};

use anyhow::{Context as _, Result, anyhow};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use super::{
    ActorRuntimeHost, ActorSnapshot, CoreRows, Turn,
    envelope::{Intent, Outgoing, Proposal, Timer},
    names,
};
use crate::actor_ledger::{Connection, EffectClass, Ledger};

/// Which turn this is. `now_ms` is the only clock an actor may use.
#[derive(Clone, Copy, Debug)]
pub struct ActorCall<'a> {
    pub actor: &'a str,
    pub owner_scope: &'a str,
    pub op_id: &'a str,
    pub now_ms: i64,
}

/// What the ledger itself delivers. No caller can claim to be the ledger.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(tag = "type")]
pub enum Delivered {
    #[serde(rename = "matrix.message")]
    Message { from: String, payload: Value },
    #[serde(rename = "matrix.wake", rename_all = "camelCase")]
    Wake { at_ms: i64, payload: Value },
    /// The outcome of an effect this actor asked for.
    #[serde(rename = "matrix.effect")]
    Effect { payload: Value },
    /// A message of this actor that nobody can receive.
    #[serde(rename = "matrix.undelivered")]
    Undelivered {
        recipient: String,
        reason: String,
        payload: Value,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum ActorInput<C> {
    Command(C),
    Delivered(Delivered),
}

/// An effect the host runs after the commit, through its `EffectHandlers`.
#[derive(Clone, Debug, PartialEq)]
pub struct NewEffect {
    pub effect_id: String,
    pub class: EffectClass,
    /// Its `kind` selects the handler.
    pub payload: Value,
}

/// What one turn changes. All of it commits together, or none of it.
pub struct Decision<S, R> {
    /// None keeps the state.
    pub state: Option<S>,
    pub reply: R,
    /// For the history only.
    pub events: Vec<Value>,
    /// Recipient and payload.
    pub messages: Vec<(String, Value)>,
    /// Due time and payload.
    pub wakes: Vec<(i64, Value)>,
    pub effects: Vec<NewEffect>,
    /// Runs in the commit itself, so it can refuse what has changed since
    /// `facts` were read.
    pub rows: Option<CoreRows>,
    /// Runs once the turn is stored, before the actor's next one. A crash can
    /// lose it, so it may only show what is stored.
    pub after: Option<AfterCommit>,
}

/// See [`Decision::after`].
pub type AfterCommit = Box<dyn FnOnce() + Send>;

impl<S, R> Decision<S, R> {
    pub fn keep(reply: R) -> Self {
        Self {
            state: None,
            reply,
            events: Vec::new(),
            messages: Vec::new(),
            wakes: Vec::new(),
            effects: Vec::new(),
            rows: None,
            after: None,
        }
    }

    pub fn change(state: S, reply: R) -> Self {
        Self {
            state: Some(state),
            ..Self::keep(reply)
        }
    }
}

pub trait RustActor: Send + Sync + 'static {
    /// Recorded with each actor, and the name its effect handlers go by.
    const COMPONENT: &'static str;
    /// Every actor whose name starts with this belongs to this component,
    /// and no other actor does.
    const PREFIX: &'static str;
    type State: Serialize + DeserializeOwned;
    type Command: DeserializeOwned;
    type Facts;
    type Reply: Serialize;

    /// Read what the rules need besides the actor's own state. It is
    /// committed, but can be out of date by the commit of this turn.
    fn facts(
        &self,
        db: &Connection,
        call: ActorCall<'_>,
        input: &ActorInput<Self::Command>,
    ) -> Result<Self::Facts>;

    /// Decide, without side effects. `state` is None before the first change.
    /// An error refuses the input and writes nothing.
    fn apply(
        &self,
        call: ActorCall<'_>,
        state: Option<Self::State>,
        input: ActorInput<Self::Command>,
        facts: Self::Facts,
    ) -> Result<Decision<Self::State, Self::Reply>>;
}

pub(super) struct Evaluated {
    pub proposal: Proposal,
    pub reply: Value,
    pub rows: Option<CoreRows>,
    pub after: Option<AfterCommit>,
}

pub(super) trait Evaluate: Send + Sync {
    /// Blocking. `delivered` is true only for entries of the ledger's queue.
    fn evaluate(
        &self,
        ledger: &Ledger,
        snapshot: &ActorSnapshot,
        call: ActorCall<'_>,
        input: &Value,
        delivered: bool,
    ) -> Result<Evaluated>;
}

impl<A: RustActor> Evaluate for A {
    fn evaluate(
        &self,
        ledger: &Ledger,
        snapshot: &ActorSnapshot,
        call: ActorCall<'_>,
        input: &Value,
        delivered: bool,
    ) -> Result<Evaluated> {
        // Never fall back to an empty state: the next commit would lose the
        // one that a newer release wrote.
        let state = match &snapshot.state {
            Value::Null => None,
            state => Some(A::State::deserialize(state).context("unreadable actor state")?),
        };
        let input = if delivered {
            ActorInput::Delivered(Delivered::deserialize(input)?)
        } else {
            ActorInput::Command(A::Command::deserialize(input).context("invalid command")?)
        };
        // A panic must count as this input's own failure, or the queue would
        // offer it for ever.
        let decision = catch_unwind(AssertUnwindSafe(|| {
            let facts = ledger.read(|db| self.facts(db, call, &input))?;
            self.apply(call, state, input, facts)
        }))
        .unwrap_or_else(|_| Err(anyhow!("actor panicked")))?;
        Ok(Evaluated {
            reply: serde_json::to_value(decision.reply)?,
            rows: decision.rows,
            after: decision.after,
            proposal: Proposal {
                actor_id: snapshot.actor_id.clone(),
                expected_version: snapshot.version,
                op_id: call.op_id.to_owned(),
                state: decision.state.map(serde_json::to_value).transpose()?,
                events: decision.events,
                messages: decision
                    .messages
                    .into_iter()
                    .map(|(recipient, payload)| Outgoing { recipient, payload })
                    .collect(),
                wakes: decision
                    .wakes
                    .into_iter()
                    .map(|(at_ms, payload)| Timer { at_ms, payload })
                    .collect(),
                effects: decision.effects.into_iter().map(Intent::from).collect(),
                reservations: Vec::new(),
                resources: Vec::new(),
                objects: Vec::new(),
            },
        })
    }
}

/// One Rust component of a Home.
pub(super) struct RustSlot {
    pub component: &'static str,
    prefix: &'static str,
    pub actor: std::sync::Arc<dyn Evaluate>,
}

impl<B, E> ActorRuntimeHost<B, E> {
    /// Add a component before the Home serves. Its actors work without any
    /// Pack generation.
    ///
    /// # Panics
    /// If its name or its actors' names overlap with another component, or
    /// `names` does not list them.
    #[must_use]
    pub fn with_rust_actor<A: RustActor>(mut self, actor: A) -> Self {
        let taken = self.slots.iter().any(|slot| slot.component == A::COMPONENT)
            || self.rust.iter().any(|slot| {
                slot.component == A::COMPONENT
                    || slot.prefix.starts_with(A::PREFIX)
                    || A::PREFIX.starts_with(slot.prefix)
            });
        assert!(
            !taken && !A::COMPONENT.is_empty() && !A::PREFIX.is_empty(),
            "Rust actor {} overlaps another component",
            A::COMPONENT
        );
        assert!(names::actors().contains(&A::PREFIX), "an unlisted name");
        self.rust.push(RustSlot {
            component: A::COMPONENT,
            prefix: A::PREFIX,
            actor: std::sync::Arc::new(actor),
        });
        self
    }

    /// The Rust component that `actor` belongs to by its name.
    pub(super) fn rust_owner(&self, actor: &str) -> Option<&RustSlot> {
        self.rust.iter().find(|slot| actor.starts_with(slot.prefix))
    }

    /// The Rust slot for `turn`, or None if a Pack evaluates it. Only a caller
    /// that names the component, or the queue, reaches a Rust actor.
    pub(super) fn rust_slot(&self, turn: &Turn<'_>) -> Result<Option<&RustSlot>> {
        let owner = self.rust_owner(turn.actor);
        let named = |slot: &RustSlot| turn.component == Some(slot.component);
        let allowed = match owner {
            Some(slot) => turn.delivery.is_some() || named(slot),
            None => !self.rust.iter().any(named),
        };
        anyhow::ensure!(allowed, "component mismatch");
        Ok(owner)
    }
}
