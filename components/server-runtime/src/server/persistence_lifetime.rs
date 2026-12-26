//! Lifetime owner spanning Controller startup, serving and persistence teardown.
use super::background_jobs::moved_lane::MovedLane;
use super::native_conversation_gc::{NativeGc, STARTUP_DELAY};
use super::*;
use crate::core_security::ControllerLock;
use crate::transcript::sqlite::TranscriptTables;
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use tokio::task::JoinHandle;

mod claim;
mod domain;
pub(in crate::server) mod moved_output;
mod writer;

pub(super) use claim::{ClaimExecutionLoss, PurgeClaims};

use domain::Domain;
use moved_output::MovedOutput;
use writer::{WriterControl, WriterWork};

const WRITER_DRAIN: Duration = Duration::from_secs(10);
const REAP: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FatalPersistenceTeardown {
    NativeGc,
    Writer,
    Owner,
}

impl std::fmt::Display for FatalPersistenceTeardown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let task = match self {
            Self::NativeGc => "native GC or its SQLite claim",
            Self::Writer => "store writer",
            Self::Owner => "persistence runtime owner",
        };
        write!(f, "fatal Controller teardown failure while reaping {task}")
    }
}

impl std::error::Error for FatalPersistenceTeardown {}

pub struct PersistenceLifetime {
    lock: Option<Arc<ControllerLock>>,
    store_shutdown: watch::Sender<bool>,
    domain: Option<Domain>,
    local_writer: Option<(JoinHandle<()>, WriterControl)>,
    local_gc: Option<JoinHandle<()>>,
    gc_stop: Arc<AtomicBool>,
    // The serving continuation can drop its Hub on a startup error or
    // during normal quiescence. Keep its original producer alive until
    // explicit shutdown has signaled the writer.
    _writer_hub: Option<Hub>,
    /// Only while sessions keep their transcripts in the ledger, or may.
    moved_output: Option<MovedOutput>,
    /// This release moves transcripts, so it can need the ledger at any time.
    may_move: bool,
    /// This release runs the actors of sessions.
    runs_session_actors: bool,
}

impl Default for PersistenceLifetime {
    fn default() -> Self {
        Self {
            lock: None,
            store_shutdown: watch::channel(false).0,
            domain: None,
            local_writer: None,
            local_gc: None,
            gc_stop: Arc::new(AtomicBool::new(false)),
            _writer_hub: None,
            moved_output: None,
            may_move: crate::ledger_format::WRITES.contains(&crate::ledger_format::TRANSCRIPTS),
            runs_session_actors: crate::ledger_format::READER >= crate::ledger_format::SESSIONS,
        }
    }
}

impl PersistenceLifetime {
    pub fn install_lock(&mut self, lock: ControllerLock) {
        self.lock = Some(Arc::new(lock));
    }

    /// As in a release that reads moved transcripts and moves none.
    #[cfg(test)]
    pub(super) fn move_nothing(&mut self) {
        self.may_move = false;
    }

    /// As in a release that runs the actors of sessions, or in one before that.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_session_actors(&mut self, runs: bool) {
        self.runs_session_actors = runs;
    }

    /// Whether the sessions that moved come back at the start of this one.
    #[must_use]
    pub const fn runs_session_actors(&self) -> bool {
        self.runs_session_actors
    }

    /// The newest ledger format that this release reads. Outside of tests that
    /// is `READER`: only a release that reads `SESSIONS` runs the actors.
    pub(super) const fn ledger_reader(&self) -> u32 {
        use crate::ledger_format::{READER, SESSIONS};
        match (self.runs_session_actors, READER >= SESSIONS) {
            (true, false) => SESSIONS,
            (false, true) => SESSIONS - 1,
            _ => READER,
        }
    }

    pub fn store_shutdown(&self) -> watch::Receiver<bool> {
        self.store_shutdown.subscribe()
    }

    pub(super) async fn start_writer(
        &mut self,
        store: Store,
        rx: StoreReceiver,
        hub: &Hub,
        runtime_health: Arc<RuntimeHealth>,
        persistence_health: Arc<PersistenceHealth>,
    ) -> anyhow::Result<()> {
        // Also for the rows of a purged session.
        let needed = store.marks_moved_sessions().await?;
        let lane = if needed || self.may_move {
            let (moved, lane) = MovedOutput::new(needed);
            // The writer cannot work without the list of these sessions. A start that
            // does not get it ends here, and not after the first client has come.
            let lane = MovedLane::start(&store, lane, Some(hub.store_ack_sink())).await?;
            self.moved_output = Some(moved);
            Some(lane)
        } else {
            None
        };
        // Before the first client, and before the sessions are restored.
        tokio::spawn(hub.show_stored_rows_only());
        let writer = WriterWork::new(
            store,
            rx,
            hub,
            runtime_health,
            persistence_health,
            self.store_shutdown.clone(),
        )
        .with_lane(lane);
        self._writer_hub = Some(hub.clone());
        if writer.isolated() {
            let lock = self
                .lock
                .clone()
                .context("exclusive Controller lock is missing")?;
            let domain = Domain::launch(lock, writer, self.gc_stop.clone())?;
            // Install the emergency stop guard before the first await.
            self.domain.insert(domain).start().await?;
        } else {
            let control = writer.control.clone();
            self.local_writer = Some((writer.spawn(&tokio::runtime::Handle::current()), control));
        }
        Ok(())
    }

    /// Give the store writer the ledger once the Home is open, and tell the Hub
    /// what it has. Before any Machine connects.
    pub async fn connect_ledger(
        &mut self,
        home: Option<&super::home_admission_http::startup::OpenedHomeAdmission>,
        state: &AppState,
    ) {
        if let Some(moved) = &mut self.moved_output {
            let mut ledger = match home {
                Some(home) => home.service.ledger().await,
                None => None,
            };
            // The release that moved them may have had fewer tables.
            if let Some(opened) = ledger.clone().filter(|_| moved.needed()) {
                let install = move || opened.install_core::<TranscriptTables>();
                let installed = tokio::task::spawn_blocking(install).await;
                if let Err(error) = installed.map_err(Into::into).flatten() {
                    tracing::error!(
                        error = format!("{error:#}"),
                        "the transcript tables cannot be used"
                    );
                    ledger = None;
                }
            }
            if let (Some(store), Some(ledger)) = (&state.store, &ledger) {
                store.open_session_ledger(ledger);
                store.hold_fork_rows_in(ledger.clone());
                // What a crash left between the two databases.
                if let Err(error) = store.settle_fork_holds(None).await {
                    tracing::error!(error = %format!("{error:#}"), "the rows held for forks are not settled");
                }
            }
            moved.connect(ledger, &state.hub, &state.runtime_router);
        }
    }

    pub fn check_writer_ready(&self) -> anyhow::Result<()> {
        let failed = self.domain.as_ref().is_some_and(Domain::failed)
            || self
                .local_writer
                .as_ref()
                .is_some_and(|(task, control)| task.is_finished() || control.failed());
        anyhow::ensure!(!failed, "store writer exited before serving");
        Ok(())
    }

    pub fn spawn_native_gc(&mut self, state: &AppState) -> anyhow::Result<()> {
        let Some(gc) = NativeGc::for_state(state) else {
            return Ok(());
        };
        if let Some(domain) = &self.domain {
            return domain.spawn_gc(gc, STARTUP_DELAY);
        }
        anyhow::ensure!(self.local_gc.is_none(), "native GC already started");
        self.local_gc = Some(tokio::spawn(native_conversation_gc::run(
            gc,
            self.gc_stop.clone(),
            None,
            STARTUP_DELAY,
        )));
        Ok(())
    }

    pub async fn stop_native_gc(&mut self) -> anyhow::Result<()> {
        self.gc_stop.store(true, Ordering::Release);
        if let Some(domain) = &mut self.domain {
            return domain.stop_gc().await;
        }
        if let Some(task) = self.local_gc.as_mut() {
            task.abort();
            let result = tokio::time::timeout(REAP, task)
                .await
                .context(FatalPersistenceTeardown::NativeGc)?;
            self.local_gc.take();
            if let Err(error) = result
                && error.is_panic()
            {
                tracing::error!("native conversation GC task panicked");
            }
        }
        Ok(())
    }

    pub async fn finish(&mut self, result: anyhow::Result<()>) -> anyhow::Result<()> {
        if result
            .as_ref()
            .is_err_and(|e| e.is::<FatalPersistenceTeardown>())
        {
            // Drop signals emergency cancellation without waiting a second
            // time for the component that already missed its reap deadline.
            return result;
        }
        let cleanup = self.finish_persistence().await;
        match (result, cleanup) {
            (_, Err(error)) if error.is::<FatalPersistenceTeardown>() => Err(error),
            (Err(error), _) => Err(error),
            (Ok(()), cleanup) => cleanup,
        }
    }

    async fn finish_persistence(&mut self) -> anyhow::Result<()> {
        if let Some(domain) = &mut self.domain {
            return domain.finish().await;
        }
        self.stop_native_gc().await?;
        self.store_shutdown.send_replace(true);
        if let Some((writer, control)) = self.local_writer.as_mut() {
            control.begin_shutdown();
            let joined = match tokio::time::timeout(WRITER_DRAIN, &mut *writer).await {
                Ok(result) => control.joined(result),
                Err(_) => {
                    control.fail("store writer drain deadline expired");
                    writer.abort();
                    if tokio::time::timeout(REAP, &mut *writer).await.is_err() {
                        return Err(FatalPersistenceTeardown::Writer.into());
                    }
                    Err(anyhow::anyhow!("store writer drain deadline expired"))
                }
            };
            self.local_writer.take();
            return joined;
        }
        Ok(())
    }
}

impl Drop for PersistenceLifetime {
    fn drop(&mut self) {
        self.gc_stop.store(true, Ordering::Release);
        if let Some(task) = &self.local_gc {
            task.abort();
        }
        if let Some((writer, control)) = &self.local_writer {
            control.begin_shutdown();
            writer.abort();
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod wal_tests;
