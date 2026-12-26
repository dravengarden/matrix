//! A release belongs to the session. Its binding, lifecycle and stop intent
//! commit together. No Home installs a lane or a stop handler in this release.
use std::sync::Arc;

use anyhow::{Context as _, Result, ensure};
use cowboy::session_binding::{Binding, Release, Stored};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Command, Known, Reply, SessionActor, State, done, session};
use crate::{
    actor_ledger::{Connection, EffectClass},
    actor_runtime::{ActorCall, ActorInput, CoreRows, Decision, Delivered, NewEffect},
    matrix_session_rules::{Now, session::Session, snapshot},
    session_rows::{self, SessionTables, Tx},
};

mod rules;

/// Provisional only. No released reader or writer claims it.
pub const FORMAT: u32 = 1027;

/// Supplied by the binding owner. Read only from a fenced, moved binding.
/// A missing generation, uncertain history or mismatched main Store must fail
/// closed. No data from the command establishes eligibility or login carry.
pub trait Lane: Send + Sync {
    /// None for a session outside this lane. A candidate has passed installed
    /// generation, delegation, launch, account and compatibility checks.
    fn read(&self, db: &Connection, session: &str) -> Result<Option<View>>;

    /// Write only this revision in this transaction. Reserve the Machine
    /// exclusively while a rollback record exists, releasing it on settlement.
    /// Return must carry the resulting binding back before giving up ownership.
    fn write(&self, tx: &Tx<'_>, session: &str, before: &View, next: &Binding) -> Result<()>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct View {
    pub part: u64,
    pub stored: Stored,
    /// All agents, including retired ones.
    pub providers: Vec<String>,
    pub machine: String,
    pub worker: Worker,
    pub portable: bool,
    pub named: bool,
    pub candidate: Option<Candidate>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Worker {
    Absent,
    Idle {
        epoch: String,
        version: String,
        digest: String,
    },
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub release: Release,
    /// Verified for this session and this exact candidate.
    pub carried_login: Option<i64>,
}

/// An explicit owner command, never a timer or a scan. The actor selects
/// the release from its own facts, not from a caller's behavior document.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub generation: u64,
    pub part: u64,
    pub revision: i64,
    pub action: Action,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Pin { version: String, digest: String },
    Reload { version: String, digest: String },
    Attempt { operation: String },
    Undo { operation: String },
    Accept { operation: String },
}

pub(super) enum Step {
    Request(Request),
    Answer { effect: String, refused: bool },
}

pub(super) fn answer(id: &str, input: &ActorInput<Command>) -> Option<Step> {
    let ActorInput::Delivered(Delivered::Effect { payload }) = input else {
        return None;
    };
    let effect = payload.get("effectId")?.as_str()?;
    if !effect.starts_with(&format!("session/{id}/reload/")) {
        return None;
    }
    let refused = payload["outcome"] == "not_applied" && payload["result"]["refusedStop"] == effect;
    Some(Step::Answer {
        effect: effect.to_owned(),
        refused,
    })
}

impl SessionActor {
    #[must_use]
    pub fn with_releases(mut self, lane: Arc<dyn Lane>) -> Self {
        self.releases = Some(lane);
        self
    }

    pub(super) fn release_view(&self, db: &Connection, id: &str) -> Result<Option<Box<View>>> {
        let Some(lane) = &self.releases else {
            return Ok(None);
        };
        Ok(lane.read(db, id)?.map(Box::new))
    }

    pub(super) fn release(
        &self,
        call: ActorCall<'_>,
        state: Option<Value>,
        known: Known,
        step: Step,
    ) -> Result<Decision<Value, Reply>> {
        let id = session(call.actor)?;
        let (Some(generation), Some(before)) = (known.generation, known.release) else {
            ensure!(matches!(step, Step::Answer { .. }), "no moved binding");
            return Ok(Decision::keep(done()));
        };
        let state = self.before(id, state)?;
        let Some(plan) = before.decide(&state, step, generation, call)? else {
            return Ok(Decision::keep(done()));
        };
        let mut decision = Decision::keep(done());
        if let Some(command) = plan.lifecycle {
            let now = Now::from_unix_ms(call.now_ms);
            let state = rules::lifecycle(&state, command, now)?;
            decision.state = Some(serde_json::from_slice(&snapshot::encode::<Session>(
                &state,
            )?)?);
            decision.after = self.show(id, Some(generation), &state, known.texts, Vec::new());
        }
        if let Some(stop) = plan.stop {
            decision.effects.push(NewEffect {
                effect_id: stop.command.clone(),
                class: EffectClass::Unverifiable,
                payload: json!({
                    "kind": "session.stop_for_reload", "session": id,
                    "machine": before.machine, "epoch": stop.epoch,
                    "generation": generation, "part": before.part,
                    "operation": stop.operation, "command": stop.command,
                }),
            });
        }
        decision.rows = Some(self.commit_release(id, generation, before, plan.next)?);
        Ok(decision)
    }

    pub(super) fn stop_reload(
        &self,
        id: &str,
        input: &ActorInput<Command>,
        known: &Known,
    ) -> Result<Option<CoreRows>> {
        use crate::matrix_session_rules::session::Command as Rule;
        let ActorInput::Command(Command::Decide {
            rule: Rule::AskStop { .. },
            ..
        }) = input
        else {
            return Ok(None);
        };
        let Some(before) = known.release.as_ref().filter(|view| view.pending()) else {
            return Ok(None);
        };
        let generation = known.generation.context("no owner")?;
        let next = before.halt(generation)?;
        Ok(Some(self.commit_release(
            id,
            generation,
            before.clone(),
            next,
        )?))
    }

    fn commit_release(
        &self,
        id: &str,
        generation: u64,
        before: Box<View>,
        next: Binding,
    ) -> Result<CoreRows> {
        let lane = self.releases.clone().context("no binding lane")?;
        let id = id.to_owned();
        Ok(Box::new(move |home, _| {
            home.core::<SessionTables, _>(|tx| {
                ensure!(
                    session_rows::generation(tx, &id)? == Some(generation),
                    "session moved"
                );
                ensure!(
                    lane.read(tx, &id)?.as_ref() == Some(&before),
                    "binding changed"
                );
                lane.write(tx, &id, &before, &next)
            })
        }))
    }
}
