//! The actors of sessions as a part of the running Controller. A Home gets them
//! when it is opened with a Hub ([`super::super::home_admission_http`]), which
//! no release does yet.
use std::{collections::BTreeSet, sync::Arc};

use anyhow::{Context as _, Result};
use futures::future::BoxFuture;
use matrix_codeact_runtime::bluegreen_pool::PoolBackend;
use tokio::time::Instant;

use super::{
    commands::Commands,
    dispatch::{KIND, Prompts},
    evidence::{Evidence, Sources},
    import::{Stays, moves::Moves},
    queue::Queues,
    reports::Reports,
};
use crate::{
    actor_ledger::WriteClass,
    actor_runtime::{ActorPackExecutor, ActorRuntimeHost, EffectHandlers},
    core::SessionMark,
    server::{
        AppState, actor_commands::ActorCommands as _, home_domains::Target,
        startup_tasks::controller_machine_settled,
    },
    session_rows::{self as rows, Gate, SessionTables},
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

    async fn run(&self, state: &Arc<AppState>) -> Result<Prompts> {
        let (hub, host) = (&state.hub, &self.host);
        host.ledger().install_core::<SessionTables>()?;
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
        // Drafts that were on their way between two actors.
        if let Err(error) = commands.settle_moves().await {
            tracing::error!(error = %format!("{error:#}"), "moves of drafts stay open");
        }
        // The restore has finished what the main Store had committed.
        hub.settle_actor_clears();
        let queues = Queues::new(Arc::clone(host), self.scope.clone(), hub.clone());
        let maintenance = &state.session_maintenance;
        anyhow::ensure!(
            maintenance.commands.install(commands) && maintenance.actors.install(Arc::new(queues)),
            "the actors of sessions run already"
        );
        let awaited = hub.awaited_actors();
        let there = awaited.iter().filter(|(_, there)| *there);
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
    ) -> BoxFuture<'a, EffectHandlers> {
        Box::pin(async move {
            match self.run(state).await {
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
            let moves = Moves {
                host: &*self.host,
                scope: &self.scope,
                hub,
                store: state.store.as_ref().context("there is no Store")?,
                router: &state.runtime_router,
            };
            if to == Target::Main {
                return shifted(moves.to_hub(session).await);
            }
            gate.check()?;
            let gate = gate.clone();
            let mark = move |tx: &rows::Tx<'_>| gate.open(tx);
            ledger
                .core::<SessionTables, _>(WriteClass::Control, mark)
                .await?;
            // Its transcript has to be there for the look at both sides.
            hub.ensure_resident(session, "session_move").await?;
            shifted(moves.to_actor(session).await)
        })
    }

    fn ever_moved(&self) -> Result<BTreeSet<String>> {
        self.host.ledger().read(rows::ever_owned)
    }
}
