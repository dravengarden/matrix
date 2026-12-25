//! A person moves sessions through the local operator endpoint of the running
//! Controller. Nothing else moves one to its actor.
//!
//! One run at a time moves one session after the other and rests in between. It
//! ends after the sessions that were named, or after so many that moved, when it
//! is stopped, and at once when a move fails in a way that nobody expects. It is
//! only in memory, so a restart ends it as well. Only a person begins the next.

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use anyhow::{Context as _, Result, bail, ensure};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{sync::watch, task::JoinHandle};

use super::{SessionActors, Shifted};
use crate::{
    ledger_format,
    server::{AppState, home_domains::Target, now_ms, session_actor::deleting},
    session_import::PROVIDERS,
    session_rows::Gate,
};

/// Between two sessions, so that a stop comes in time.
const REST: Duration = Duration::from_secs(2);

/// What to move. Either these sessions, or so many that can move.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub to: Target,
    #[serde(default)]
    pub sessions: Vec<String>,
    #[serde(default)]
    pub count: usize,
}

/// Whether new sessions of this Provider begin at their actors.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Begin {
    pub provider: String,
    pub on: bool,
}

/// What a run did so far.
#[derive(Debug, Clone, Serialize)]
struct Run {
    to: Target,
    began_at_ms: i64,
    ended_at_ms: Option<i64>,
    /// Why it ended.
    ended: Option<String>,
    session_id: Option<String>,
    moved: Vec<String>,
    already: usize,
    /// How many sessions stay for now, for each reason.
    stays: BTreeMap<String, usize>,
}

struct Shared {
    state: Arc<AppState>,
    actors: Arc<dyn SessionActors>,
    gate: Gate,
    /// The latest one.
    run: Mutex<Option<Run>>,
    stop: watch::Sender<bool>,
}

pub struct SessionMoves {
    shared: Arc<Shared>,
    /// Closed for good before the ledger is.
    task: tokio::sync::Mutex<Option<JoinHandle<()>>>,
}

impl SessionMoves {
    #[must_use]
    pub fn new(state: Arc<AppState>, actors: Arc<dyn SessionActors>, gate: Gate) -> Arc<Self> {
        let shared = Arc::new(Shared {
            state,
            actors,
            gate,
            run: Mutex::new(None),
            stop: watch::channel(false).0,
        });
        Arc::new(Self {
            shared,
            task: tokio::sync::Mutex::new(Some(tokio::spawn(async {}))),
        })
    }

    #[must_use]
    pub fn status(&self) -> Value {
        let shared = &self.shared;
        let refused = shared.gate.check().err();
        let run = shared.run.lock().clone();
        json!({
            "format": ledger_format::SESSIONS,
            "reader": ledger_format::READER,
            "writes": ledger_format::WRITES,
            "may_move": refused.is_none(),
            "refused": refused.map(|error| format!("{error:#}")),
            "providers": PROVIDERS,
            "with_actors": shared.state.hub.actor_sessions().len(),
            "waiting_drafts": shared.state.session_maintenance.returns.waiting(),
            "waiting_deletions": deleting::waiting(&shared.state),
            "running": run.as_ref().is_some_and(|run| run.ended.is_none()),
            "run": run,
        })
    }

    /// Where new sessions begin, and which of them are not finished.
    ///
    /// # Errors
    /// When the main Store cannot be read.
    pub async fn births(&self) -> Result<Value> {
        let state = &self.shared.state;
        let store = state.store.as_ref().context("there is no Store")?;
        let refused = state.session_maintenance.births.check().err();
        Ok(json!({
            "at_actors": store.beginning_at_actors().await?,
            "refused": refused.map(|error| format!("{error:#}")),
            "open": store.births().await?.into_keys().collect::<Vec<_>>(),
        }))
    }

    /// A person says where new sessions of a Provider begin. Those that exist stay
    /// where they are.
    ///
    /// # Errors
    /// To switch it on needs what a move to an actor needs. Off is always possible.
    pub async fn begin_at_actors(&self, request: &Begin) -> Result<()> {
        let state = &self.shared.state;
        let store = state.store.as_ref().context("there is no Store")?;
        if request.on {
            state.session_maintenance.births.check()?;
        }
        store.begin_at_actors(&request.provider, request.on).await
    }

    /// Begin a run. It goes on when the caller is gone.
    ///
    /// # Errors
    /// While another one runs, and when this release or host moves nothing. The
    /// way back is always open.
    pub async fn start(&self, request: Request) -> Result<()> {
        ensure!(
            request.sessions.is_empty() != (request.count == 0),
            "name the sessions, or say how many"
        );
        if request.to == Target::Home {
            self.shared.gate.check()?;
        }
        let mut task = self.task.lock().await;
        // Its end is told a moment before its task is over.
        let runs = (self.shared.run.lock().as_ref()).is_some_and(|run| run.ended.is_none());
        match &mut *task {
            Some(task) if runs => ensure!(task.is_finished(), "another run goes on"),
            Some(task) => {
                if let Err(error) = task.await {
                    tracing::error!(%error, "a run that moves sessions failed");
                }
            }
            None => bail!("the Controller stops"),
        }
        self.shared.stop.send_replace(false);
        *self.shared.run.lock() = Some(Run {
            to: request.to,
            began_at_ms: now_ms(),
            ended_at_ms: None,
            ended: None,
            session_id: None,
            moved: Vec::new(),
            already: 0,
            stays: BTreeMap::new(),
        });
        let own = Arc::clone(&self.shared);
        *task = Some(tokio::spawn(async move { own.run(request).await }));
        Ok(())
    }

    /// End the run after the session that moves now.
    pub fn stop(&self) {
        self.shared.stop.send_replace(true);
    }

    /// The same, for good. Returns when nothing uses the ledger any more.
    pub async fn shutdown(&self) {
        self.stop();
        let task = self.task.lock().await.take();
        if let Some(task) = task
            && let Err(error) = task.await
        {
            tracing::error!(%error, "a run that moves sessions failed");
        }
    }
}

impl Shared {
    fn note(&self, note: impl FnOnce(&mut Run)) {
        if let Some(run) = self.run.lock().as_mut() {
            note(run);
        }
    }

    async fn run(&self, request: Request) {
        let to = request.to;
        let ended = match self.sessions(request).await {
            Ok(ended) => ended.to_owned(),
            Err(error) => format!("{error:#}"),
        };
        tracing::info!(?to, ended, "a run that moves sessions ended");
        self.note(|run| {
            run.ended = Some(ended);
            run.ended_at_ms = Some(now_ms());
        });
    }

    async fn sessions(&self, request: Request) -> Result<&'static str> {
        let mut stopped = self.stop.subscribe();
        let left = match request.count {
            0 => usize::MAX,
            count => count,
        };
        let mut moved = 0;
        for id in self.choose(&request)? {
            if *stopped.borrow_and_update() {
                return Ok("stopped");
            }
            self.note(|run| run.session_id = Some(id.clone()));
            // Whatever else goes wrong says nothing good about the next one.
            let shifted = self.actors.shift(&self.state, &self.gate, &id, request.to);
            match shifted.await? {
                Shifted::Moved => {
                    tracing::info!(session = id, to = ?request.to, "a session moved");
                    moved += 1;
                    self.note(|run| run.moved.push(id));
                }
                Shifted::Already => self.note(|run| run.already += 1),
                Shifted::Stays(reasons) => self.note(|run| {
                    for reason in reasons {
                        *run.stays.entry(reason).or_default() += 1;
                    }
                }),
            }
            self.note(|run| run.session_id = None);
            if moved == left {
                break;
            }
            // A stop is looked at before the next session.
            let _ = tokio::time::timeout(REST, stopped.wait_for(|stop| *stop)).await;
        }
        Ok("done")
    }

    /// The named sessions as they come, or those that may move, the newest first.
    /// One that came back from its actor moves again only by its name.
    fn choose(&self, request: &Request) -> Result<Vec<String>> {
        if !request.sessions.is_empty() {
            return Ok(request.sessions.clone());
        }
        let hub = &self.state.hub;
        let mut all = hub.session_list();
        match request.to {
            Target::Main => all.retain(|meta| hub.is_actor_session(&meta.id)),
            Target::Home => {
                let before = self.actors.ever_moved()?;
                all.retain(|meta| {
                    PROVIDERS.contains(&meta.provider.as_str()) && !before.contains(&meta.id)
                });
            }
        }
        all.sort_by_key(|meta| std::cmp::Reverse(meta.created_at_ms));
        Ok(all.into_iter().map(|meta| meta.id).collect())
    }
}
