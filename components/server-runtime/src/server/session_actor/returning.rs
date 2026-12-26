//! A command that only the Hub can do ([`super::moving::RUNS_IN_THE_HUB`])
//! brings the session back first, and then runs there. The return sends nothing.
//!
//! A draft that goes from an actor's session to one of the Hub's, or the other
//! way, may have to wait for the end of a turn. So it is written down before
//! anybody hears that it waits, and a restart goes on with it. A message to a
//! new agent does not wait, because the Hub refuses it too while a turn runs.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, OnceLock},
    time::Duration,
};

use anyhow::{Context as _, Result};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::{
    sync::{Notify, watch},
    time::Instant,
};

use super::{
    entry::Entry,
    service::{SessionActors, Shifted},
};
use crate::{
    core::ACTOR_REFUSAL,
    model::settings_keys::SESSION_WAITING_MOVES_PREFIX as KEY,
    prompt_origin::RequestCaller,
    server::{
        AppState, actor_commands::NOT_STORED, delivery_trial::Route, home_domains::Target,
        startup_tasks::controller_machine_settled,
    },
    session_rows::Gate,
};

/// Between two looks at a session that is still at work.
const AGAIN: Duration = Duration::from_secs(2);
const PATIENCE: Duration = Duration::from_secs(10);

/// What the client hears of a draft that waits. It is still where it was.
pub const DRAFT_WAITS: &str = "This draft moves by itself as soon as the session is idle. Until then it stays here. You do not have to move it again.";
const BUSY: &str = "Wait for this session to finish what it does, and then start the new agent. Nothing was changed.";

/// A draft on its way between two sessions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    pub from: String,
    pub draft: String,
    pub to: String,
    pub caller: RequestCaller,
}

pub struct Returns {
    actors: Arc<dyn SessionActors>,
    gate: Gate,
    /// By the session that was with its actor when the draft was to move.
    waiting: Mutex<BTreeMap<String, Vec<Draft>>>,
    /// Those where something failed. They wait for the next start, or for the
    /// next command.
    failed: Mutex<BTreeSet<String>>,
    /// Asked before a session comes back by itself, for a command that runs in the Hub.
    entry: OnceLock<Entry>,
    /// One at a time.
    turn: tokio::sync::Mutex<()>,
    wake: Notify,
}

/// None in a Controller that does not run the actors of sessions.
#[derive(Default)]
pub struct Source(OnceLock<Arc<Returns>>);

impl Source {
    #[must_use]
    pub fn get(&self) -> Option<&Arc<Returns>> {
        self.0.get()
    }

    /// The drafts that wait, for the operator.
    #[must_use]
    pub fn waiting(&self) -> Vec<Draft> {
        let waiting = self.0.get().map(|returns| returns.waiting.lock().clone());
        waiting
            .into_iter()
            .flatten()
            .flat_map(|(_, of)| of)
            .collect()
    }
}

impl Returns {
    /// Go on with what waited before the start.
    ///
    /// # Errors
    /// When the main Store cannot be read.
    pub async fn begin(
        state: &Arc<AppState>,
        actors: Arc<dyn SessionActors>,
        gate: Gate,
    ) -> Result<()> {
        Self::begin_after(state, actors, gate, Duration::ZERO).await
    }

    /// The same, `absent` after the time from when the Machines could come back.
    pub(in crate::server) async fn begin_after(
        state: &Arc<AppState>,
        actors: Arc<dyn SessionActors>,
        gate: Gate,
        absent: Duration,
    ) -> Result<()> {
        let mut waiting = BTreeMap::new();
        let store = state.store.as_ref().context("there is no Store")?;
        for (key, value) in store.load_settings().await? {
            let Some(session) = key.strip_prefix(KEY).filter(|_| !value.is_null()) else {
                continue;
            };
            match serde_json::from_value::<Vec<Draft>>(value) {
                Ok(drafts) => _ = waiting.insert(session.to_owned(), drafts),
                Err(error) => tracing::error!(session, %error, "a waiting draft cannot be read"),
            }
        }
        let returns = Arc::new(Self {
            actors,
            gate,
            waiting: Mutex::new(waiting),
            failed: Mutex::default(),
            entry: OnceLock::new(),
            turn: tokio::sync::Mutex::default(),
            wake: Notify::new(),
        });
        let installed = &state.session_maintenance.returns.0;
        anyhow::ensure!(installed.set(Arc::clone(&returns)).is_ok(), "begun twice");
        tokio::spawn(returns.run(Arc::clone(state), absent, state.shutdown.clone()));
        Ok(())
    }

    async fn run(
        self: Arc<Self>,
        state: Arc<AppState>,
        absent: Duration,
        mut stopped: watch::Receiver<bool>,
    ) {
        let started = Instant::now();
        loop {
            for session in &self.open() {
                if *stopped.borrow() {
                    return;
                }
                // Until then nobody knows what became of its last prompt.
                let machine = state.hub.session_info(session).map(|it| it.meta.machine_id);
                if machine.is_none_or(|id| {
                    controller_machine_settled(&state, &id, absent + started.elapsed())
                }) {
                    self.try_settle(&state, session).await;
                }
            }
            let nothing = self.open().is_empty();
            let again = async {
                if nothing {
                    self.wake.notified().await;
                } else {
                    tokio::time::sleep(AGAIN).await;
                }
            };
            tokio::select! {
                () = again => {}
                _ = stopped.wait_for(|stop| *stop) => return,
            }
        }
    }

    fn open(&self) -> Vec<String> {
        let failed = self.failed.lock();
        let waiting = self.waiting.lock();
        let open = waiting.keys().filter(|session| !failed.contains(*session));
        open.cloned().collect()
    }

    async fn try_settle(&self, state: &AppState, session: &str) -> bool {
        self.settle(state, session).await.unwrap_or_else(|error| {
            let error = format!("{error:#}");
            tracing::error!(session, error, "a draft cannot move to the other session");
            self.failed.lock().insert(session.to_owned());
            false
        })
    }

    /// Whether the Hub has the session now.
    async fn back(&self, state: &AppState, session: &str) -> Result<bool> {
        if !state.hub.is_actor_session(session) && !state.hub.is_left_out(session) {
            return Ok(true);
        }
        Ok(self.shift(state, session).await?.is_empty())
    }

    /// Such a return needs this from now on. Bringing a session back by name does not.
    pub fn guarded_by(&self, entry: Entry) {
        let _ = self.entry.set(entry);
    }

    /// # Errors
    /// For a person. The session stays with its actor, and nothing was changed.
    fn may_come_back(&self, state: &AppState, session: &str) -> Result<(), String> {
        let asked = self
            .entry
            .get()
            .filter(|_| state.hub.is_actor_session(session));
        let Some(entry) = asked else {
            return Ok(());
        };
        let route = Route::Other("a command that runs in the Hub");
        entry(session, route).map_err(|refused| {
            tracing::warn!(session, %refused, "a session does not come back by itself");
            ACTOR_REFUSAL.to_owned()
        })
    }

    async fn shift(&self, state: &AppState, session: &str) -> Result<Vec<String>> {
        let shifted = self.actors.shift(state, &self.gate, session, Target::Main);
        match shifted.await? {
            Shifted::Stays(reasons) => Ok(reasons),
            Shifted::Moved | Shifted::Already => Ok(Vec::new()),
        }
    }

    /// Bring the session back. The answer has the reasons why it stays.
    ///
    /// # Errors
    /// When something fails that is no reason of the session.
    pub async fn give_back(&self, state: &AppState, session: &str) -> Result<Vec<String>> {
        let _turn = self.turn.lock().await;
        self.shift(state, session).await
    }

    /// Bring the session back for a message to a new agent.
    ///
    /// # Errors
    /// For a person. The session stays with its actor.
    pub async fn bring_back(&self, state: &AppState, session: &str) -> Result<(), String> {
        self.may_come_back(state, session)?;
        let _turn = self.turn.lock().await;
        match self.back(state, session).await {
            Ok(true) => Ok(()),
            Ok(false) => Err(BUSY.to_owned()),
            Err(error) => {
                let error = format!("{error:#}");
                tracing::error!(session, error, "a session does not come back to the Hub");
                Err(NOT_STORED.to_owned())
            }
        }
    }

    /// Move a draft when one of the two sessions has an actor. Whether it has
    /// moved already.
    ///
    /// # Errors
    /// For a person. Nothing was changed.
    pub async fn move_draft(&self, state: &AppState, draft: Draft) -> Result<bool, String> {
        let hub = &state.hub;
        let there = |(_, drafts): (Vec<_>, Vec<crate::core::QueuedMessage>)| {
            let mut ids = drafts
                .iter()
                .map(|row| hub.actor_item(&draft.from, &row.id));
            ids.any(|id| id == draft.draft)
        };
        let gone = !hub
            .queue_and_drafts(&draft.from, |_| true)
            .is_none_or(there);
        if gone || hub.is_managed_child(&draft.to) {
            return Ok(true); // As in the Hub.
        }
        for side in [&draft.from, &draft.to] {
            self.may_come_back(state, side)?;
        }
        let session = [&draft.from, &draft.to]
            .into_iter()
            .find(|session| hub.is_actor_session(session));
        let session = session.unwrap_or(&draft.from).clone();
        {
            let _turn = self.turn.lock().await;
            let mut drafts = (self.waiting.lock().get(&session).cloned()).unwrap_or_default();
            // The last word counts for a draft that waits already.
            drafts.retain(|known| (&known.from, &known.draft) != (&draft.from, &draft.draft));
            drafts.push(draft);
            self.write(state, &session, drafts).await.map_err(|error| {
                tracing::error!(session, error = %format!("{error:#}"), "a move was not stored");
                NOT_STORED.to_owned()
            })?;
        }
        self.failed.lock().remove(&session);
        let moved = self.try_settle(state, &session).await;
        self.wake.notify_one();
        Ok(moved)
    }

    async fn write(&self, state: &AppState, session: &str, drafts: Vec<Draft>) -> Result<()> {
        let store = state.store.as_ref().context("there is no Store")?;
        let value = match drafts.is_empty() {
            true => serde_json::Value::Null,
            false => serde_json::to_value(&drafts)?,
        };
        store
            .put_setting(&format!("{KEY}{session}"), &value)
            .await?;
        let mut waiting = self.waiting.lock();
        if drafts.is_empty() {
            waiting.remove(session);
        } else {
            waiting.insert(session.to_owned(), drafts);
        }
        Ok(())
    }

    /// Whether nothing waits for this session any more. A repetition after a
    /// kill finds the draft gone, and moves nothing.
    async fn settle(&self, state: &AppState, session: &str) -> Result<bool> {
        let _turn = self.turn.lock().await;
        let Some(drafts) = self.waiting.lock().get(session).cloned() else {
            return Ok(true);
        };
        let hub = &state.hub;
        for side in drafts.iter().flat_map(|draft| [&draft.from, &draft.to]) {
            // It waits until that is allowed.
            if self.may_come_back(state, side).is_err() {
                return Ok(false);
            }
            if !self.back(state, side).await? {
                return Ok(false);
            }
            if hub.session_info(side).is_some() {
                hub.ensure_resident(side, "draft_move").await?;
            }
        }
        for Draft {
            from,
            draft,
            to,
            caller,
        } in &drafts
        {
            hub.move_draft(from, draft, to, caller);
            let stored = hub.store_barrier_for(&[from, to]);
            let stored = stored.context("the Store takes nothing")?;
            let stored = tokio::time::timeout(PATIENCE, stored).await??;
            anyhow::ensure!(
                stored.map_err(anyhow::Error::msg)?,
                "nobody knows whether the draft moved"
            );
        }
        self.write(state, session, Vec::new()).await?;
        Ok(true)
    }
}
