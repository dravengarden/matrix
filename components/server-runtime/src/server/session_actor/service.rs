//! The actors of sessions as a part of the running Controller. A Home gets them
//! when it is opened with a Hub ([`super::super::home_admission_http`]), which
//! no release does yet.
use std::{collections::BTreeSet, sync::Arc};

use anyhow::{Context as _, Result};
use futures::future::BoxFuture;
use matrix_codeact_runtime::bluegreen_pool::PoolBackend;
use tokio::time::Instant;

use super::{
    Command,
    commands::Commands,
    dispatch::{KIND, Prompts},
    evidence::{Evidence, Sources},
    give,
    import::{Stays, moves::Moves},
    queue::{Queues, now_ms},
    reports::Reports,
};
use crate::{
    actor_ledger::WriteClass,
    actor_runtime::{ActorPackExecutor, ActorRuntimeHost, EffectHandlers},
    core::{Hub, SessionMark},
    matrix_session_rules::session::{Command as Rule, Context},
    runtime_router::RuntimeRouter,
    server::{
        AppState, actor_commands::ActorCommands as _, home_domains::Target,
        startup_tasks::controller_machine_settled,
    },
    session_rows::{self as rows, Gate, SessionTables},
    store::{Store, session_marks::births::Plan},
    transcript::import::Gate as TranscriptGate,
};

pub mod runs;

/// What the Controller asks of them, whatever the Home runs its Packs with.
pub trait SessionActors: Send + Sync {
    /// The step of a start that gives the sessions of actors back to the
    /// clients and Machines. Call it once, after the restore, and before the
    /// actors run and before anybody connects. The answer has to run the
    /// effects.
    ///
    /// Without a ledger that can be read, these sessions stay unavailable, and
    /// the Controller starts.
    fn begin<'a>(
        &'a self,
        state: &'a Arc<AppState>,
        effects: EffectHandlers,
        transcripts: TranscriptGate,
    ) -> BoxFuture<'a, EffectHandlers>;

    /// Move one session to its actor, or back to the Hub.
    ///
    /// # Errors
    /// When something fails that is no reason of the session. It is where the
    /// ledger says, and may be held until the next start.
    fn shift<'a>(
        &'a self,
        state: &'a AppState,
        gate: &'a Gate,
        session: &'a str,
        to: Target,
    ) -> BoxFuture<'a, Result<Shifted>>;

    /// Put the format of sessions in use, before anything says that one has an actor.
    ///
    /// # Errors
    /// When this release or host does not allow it, or the ledger does not take it.
    fn open_format<'a>(&'a self, gate: &'a Gate) -> BoxFuture<'a, Result<()>>;

    /// Bound to the same ledger as the session actor that takes the birth.
    fn birth_writer(&self, gate: &Gate) -> crate::store::session_marks::births::keyed::Writer;

    /// Give a new session to its actor, see [`Moves::give_birth`].
    ///
    /// # Errors
    /// [`Stays`], when it never will. After any other error call it again.
    fn give_birth<'a>(
        &'a self,
        state: &'a AppState,
        session: &'a str,
        plan: &'a Plan,
        transcripts: &'a TranscriptGate,
    ) -> BoxFuture<'a, Result<()>>;

    /// Every session that was with its actor at some time.
    ///
    /// # Errors
    /// When the ledger cannot be read.
    fn ever_moved(&self) -> Result<BTreeSet<String>>;
}

/// What a move of one session came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shifted {
    Moved,
    /// The session is where it should go.
    Already,
    /// For these reasons it stays for now.
    Stays(Vec<String>),
}

pub struct Service<B, E> {
    host: Arc<ActorRuntimeHost<B, E>>,
    scope: String,
}

impl<B: PoolBackend + 'static, E: ActorPackExecutor + 'static> Service<B, E> {
    #[must_use]
    pub const fn new(host: Arc<ActorRuntimeHost<B, E>>, scope: String) -> Self {
        Self { host, scope }
    }

    /// The actors to which a person left a held session pause before they do
    /// anything else. For each that did not, the reason comes back.
    async fn pause(&self, state: &AppState) -> Result<Vec<(String, String)>> {
        let Some(store) = &state.store else {
            return Ok(Vec::new());
        };
        #[cfg(any(test, feature = "test-support"))]
        crate::store::preferences::faults::hit("before the pauses are read")?;
        let asked = store.actors_to_pause().await;
        let mut failed = Vec::new();
        for (session, request) in asked.context("read which actors have to pause")? {
            // The same words for the same request: a repeat changes nothing, also
            // when a person has resumed since.
            let command = Command::Decide {
                rule: Rule::AfterHold,
                open: false,
                unread: false,
                context: Context::Open,
                text: None,
                request: None,
                again: false,
            };
            let op = format!("after_hold/{request}");
            // Not when the person asked: the ledger refuses a command that is a month
            // old, and a session may be held for longer.
            let op = (op.as_str(), now_ms());
            let paused = give(&self.host, &self.scope, &session, op, &command).await;
            if let Err(error) = paused {
                let error = format!("{error:#}");
                tracing::error!(session, error, "an actor could not pause");
                failed.push((session, format!("its actor could not pause: {error}")));
                continue;
            }
            // Until a person releases it. Said at each start, it changes nothing.
            if crate::store::session_marks::delivery_hold::is_restore_hold(&request) {
                let command = Command::Decide {
                    rule: Rule::HoldDelivery {
                        operation: request.clone(),
                    },
                    open: false,
                    unread: false,
                    context: Context::Open,
                    text: None,
                    request: None,
                    again: false,
                };
                let op = format!("after_restore/{request}");
                let op = (op.as_str(), now_ms());
                let held = give(&self.host, &self.scope, &session, op, &command).await;
                if let Err(error) = held {
                    let error = format!("{error:#}");
                    tracing::error!(session, error, "an actor could not hold restored work");
                    let reason = format!("its actor could not hold restored work: {error}");
                    failed.push((session, reason));
                    continue;
                }
            }
            // The pause told the Hub of the rows without their texts, and what is read
            // later does not replace what an actor has shown.
            let op = format!("show/{}", uuid::Uuid::new_v4().simple());
            let op = (op.as_str(), now_ms());
            let shown = give(&self.host, &self.scope, &session, op, &Command::Show).await;
            if let Err(error) = shown {
                tracing::error!(session, %error, "clients do not see the queue");
            }
            if crate::store::session_marks::delivery_hold::is_restore_hold(&request) {
                // The release ends it.
                continue;
            }
            if let Err(error) = store.actor_has_paused(&session, &request).await {
                // It has. The next start asks once more.
                tracing::warn!(session, %error, "a pause of an actor is still noted");
            }
        }
        Ok(failed)
    }

    /// The sessions whose creation an earlier process did not finish. For each that
    /// still cannot be finished, the reason comes back.
    async fn finish_births(
        &self,
        state: &AppState,
        transcripts: &TranscriptGate,
    ) -> Result<Vec<(String, String)>> {
        let mut failed = Vec::new();
        let (Some(store), None) = (&state.store, state.hub.every_session_held()) else {
            return Ok(failed);
        };
        if store.restored_work_waits() {
            return Ok(failed);
        }
        let moves = self.moves(&state.hub, store, &state.runtime_router);
        for (session, plan) in store.births().await? {
            // It is left out already, with its reason.
            if !state.hub.is_actor_session(&session) {
                continue;
            }
            let begun = async {
                let plan = plan.map_err(anyhow::Error::msg)?.interrupted();
                moves.give_birth(&session, &plan, transcripts).await
            };
            match begun.await {
                Ok(()) => crate::server::session_births::interrupted(&state.hub, &session),
                Err(error) => {
                    let error = format!("{error:#}");
                    tracing::error!(session, error, "a new session has no actor yet");
                    failed.push((session, format!("its creation is not finished: {error}")));
                }
            }
        }
        Ok(failed)
    }

    fn moves<'a>(
        &'a self,
        hub: &'a Hub,
        store: &'a Store,
        router: &'a RuntimeRouter,
    ) -> Moves<'a, B, E> {
        let (host, scope) = (&*self.host, self.scope.as_str());
        Moves {
            host,
            scope,
            hub,
            store,
            router,
        }
    }

    async fn run(&self, state: &Arc<AppState>, transcripts: &TranscriptGate) -> Result<Prompts> {
        let (hub, host) = (&state.hub, &self.host);
        host.ledger().install_core::<SessionTables>()?;
        let mut unavailable = self.pause(state).await?;
        unavailable.extend(self.finish_births(state, transcripts).await?);
        // It listens from here on, so nothing of what follows is lost.
        let reports = Reports::new(Arc::clone(host), self.scope.clone(), hub.clone());
        reports
            .show_all()
            .context("read the sessions of the actors")?;
        let commands = Commands::new(Arc::clone(host), self.scope.clone(), hub.clone());
        let commands = Arc::new(commands);
        for (session, there) in hub.awaited_actors() {
            if !there {
                let reason = "the actor of this session cannot be read".to_owned();
                hub.leave_out(&session, None, SessionMark::Unavailable(reason));
            }
        }
        for (session, reason) in &unavailable {
            let reason = SessionMark::Unavailable(reason.clone());
            hub.leave_out(session, None, reason);
        }
        // Drafts that were on their way between two actors.
        if let Err(error) = commands.settle_moves().await {
            tracing::error!(error = %format!("{error:#}"), "moves of drafts stay open");
        }
        // So were the messages of a session that somebody continued with a new agent.
        let changes = Arc::clone(&commands).changes();
        crate::server::session_context::changing::settle(state, &*changes).await;
        // The restore has finished what the main Store had committed.
        hub.settle_actor_clears();
        let queues = Queues::new(Arc::clone(host), self.scope.clone(), hub.clone());
        let maintenance = &state.session_maintenance;
        anyhow::ensure!(
            maintenance.commands.install(commands) && maintenance.actors.install(Arc::new(queues)),
            "the actors of sessions run already"
        );
        let awaited = hub.awaited_actors();
        let ready = |session: &String| !unavailable.iter().any(|(id, _)| id == session);
        let there = (awaited.iter()).filter(|(session, there)| *there && ready(session));
        hub.admit_left_out(there.map(|(session, _)| session.as_str()));
        tokio::spawn(reports.run(state.shutdown.clone()));
        tokio::spawn(look_for_evidence(Arc::clone(state)));
        let (ledger, cas) = (host.ledger().clone(), host.cas().clone());
        Ok(Prompts::new(Arc::clone(state), ledger, cas))
    }
}

/// A reason of the session is no failure.
fn shifted(moved: Result<()>) -> Result<Shifted> {
    match moved {
        Ok(()) => Ok(Shifted::Moved),
        Err(error) => {
            let Stays(reasons) = error.downcast::<Stays>()?;
            Ok(Shifted::Stays(
                reasons.iter().map(ToString::to_string).collect(),
            ))
        }
    }
}

/// What became of the prompts that an earlier process sent.
async fn look_for_evidence(state: Arc<AppState>) {
    let started = Instant::now();
    let from = Sources {
        hub: &state.hub,
        store: state.store.as_ref(),
        router: &state.runtime_router,
    };
    let settled = |machine: &str| controller_machine_settled(&state, machine, started.elapsed());
    let shutdown = state.shutdown.clone();
    Evidence::default().run(from, settled, shutdown).await;
}

impl<B: PoolBackend + 'static, E: ActorPackExecutor + 'static> SessionActors for Service<B, E> {
    fn begin<'a>(
        &'a self,
        state: &'a Arc<AppState>,
        effects: EffectHandlers,
        transcripts: TranscriptGate,
    ) -> BoxFuture<'a, EffectHandlers> {
        Box::pin(async move {
            match self.run(state, &transcripts).await {
                Ok(prompts) => effects.with("session", KIND, prompts),
                Err(error) => {
                    let error = format!("{error:#}");
                    tracing::error!(error, "the sessions of actors are unavailable");
                    effects
                }
            }
        })
    }

    fn shift<'a>(
        &'a self,
        state: &'a AppState,
        gate: &'a Gate,
        session: &'a str,
        to: Target,
    ) -> BoxFuture<'a, Result<Shifted>> {
        Box::pin(async move {
            let (hub, ledger) = (&state.hub, self.host.ledger());
            if let Some(reason) = hub.left_out_reason(session) {
                return Ok(Shifted::Stays(vec![reason]));
            }
            let owned = ledger.read(|db| rows::generation(db, session))?.is_some();
            if owned == (to == Target::Home) {
                return Ok(Shifted::Already);
            }
            let store = state.store.as_ref().context("there is no Store")?;
            let moves = self.moves(hub, store, &state.runtime_router);
            if to == Target::Main {
                return shifted(moves.to_hub(session).await);
            }
            self.open_format(gate).await?;
            // Its transcript has to be there for the look at both sides.
            hub.ensure_resident(session, "session_move").await?;
            shifted(moves.to_actor(session).await)
        })
    }

    fn open_format<'a>(&'a self, gate: &'a Gate) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            gate.check()?;
            let gate = gate.clone();
            let mark = move |tx: &rows::Tx<'_>| gate.open(tx);
            let ledger = self.host.ledger();
            ledger
                .core::<SessionTables, _>(WriteClass::Control, mark)
                .await?;
            Ok(())
        })
    }

    fn birth_writer(&self, gate: &Gate) -> crate::store::session_marks::births::keyed::Writer {
        crate::store::session_marks::births::keyed::Writer::new(self.host.ledger().clone(), gate)
    }

    fn give_birth<'a>(
        &'a self,
        state: &'a AppState,
        session: &'a str,
        plan: &'a Plan,
        transcripts: &'a TranscriptGate,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let store = state.store.as_ref().context("there is no Store")?;
            let moves = self.moves(&state.hub, store, &state.runtime_router);
            moves.give_birth(session, plan, transcripts).await
        })
    }

    fn ever_moved(&self) -> Result<BTreeSet<String>> {
        self.host.ledger().read(rows::ever_owned)
    }
}
