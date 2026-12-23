use super::super::*;
use crate::core::{StoreAckSink, StoreAdmission};
use crate::server::background_jobs::moved_lane::LaneConfig;
use crate::store::SqliteExecutionScope;
use std::sync::atomic::AtomicBool;
use tokio::task::{JoinError, JoinHandle};

#[derive(Clone)]
pub(super) struct WriterControl(Arc<WriterState>);

struct WriterState {
    queue: StoreAdmission,
    shutdown: watch::Sender<bool>,
    runtime_health: Arc<RuntimeHealth>,
    persistence_health: Arc<PersistenceHealth>,
    acks: StoreAckSink,
    failed: AtomicBool,
}

impl WriterControl {
    pub(super) fn close_admission(&self) {
        self.0.queue.close();
    }

    pub(super) fn begin_shutdown(&self) {
        self.0.shutdown.send_replace(true);
        self.close_admission();
    }

    pub(super) fn fail(&self, reason: &'static str) {
        self.close_admission();
        self.0.runtime_health.set_store_writer(false);
        if !self.0.failed.swap(true, Ordering::AcqRel) {
            self.0.persistence_health.writer_terminated(reason);
            self.0.acks.fail_all(reason);
            tracing::error!(reason, "store writer lifecycle failed");
        }
    }

    pub(super) fn failed(&self) -> bool {
        self.0.failed.load(Ordering::Acquire)
    }

    pub(super) fn joined(&self, result: Result<(), JoinError>) -> anyhow::Result<()> {
        if let Err(error) = result {
            self.fail("store writer task exited before draining");
            return Err(error).context("reaping store writer");
        }
        anyhow::ensure!(!self.failed(), "store writer exited before draining");
        Ok(())
    }
}

struct WriterExit {
    control: WriterControl,
    drained: bool,
}

impl Drop for WriterExit {
    fn drop(&mut self) {
        if self.drained {
            self.control.0.runtime_health.set_store_writer(false);
        } else {
            self.control.fail("store writer exited before draining");
        }
    }
}

pub(super) struct WriterWork {
    store: Store,
    rx: StoreReceiver,
    floors: Vec<(String, u64)>,
    lane: Option<LaneConfig>,
    observation: SqliteExecutionScope,
    pub(super) control: WriterControl,
}

impl WriterWork {
    pub(super) fn new(
        store: Store,
        rx: StoreReceiver,
        hub: &Hub,
        runtime_health: Arc<RuntimeHealth>,
        persistence_health: Arc<PersistenceHealth>,
        shutdown: watch::Sender<bool>,
    ) -> Self {
        Self {
            control: WriterControl(Arc::new(WriterState {
                queue: rx.admission(),
                shutdown,
                runtime_health,
                persistence_health,
                acks: hub.store_ack_sink(),
                failed: false.into(),
            })),
            store,
            rx,
            floors: hub.snapshot_freeze_floors(),
            lane: None,
            observation: SqliteExecutionScope::capture(),
        }
    }

    /// Where the rows of moved sessions go.
    pub(super) fn with_lane(self, lane: Option<LaneConfig>) -> Self {
        Self { lane, ..self }
    }

    pub(super) fn isolated(&self) -> bool {
        self.store.has_writable_sqlite_file()
    }

    pub(super) fn spawn(self, runtime: &tokio::runtime::Handle) -> JoinHandle<()> {
        let Self {
            store,
            rx,
            floors,
            lane,
            observation,
            control,
        } = self;
        let state = &control.0;
        let shutdown = state.shutdown.subscribe();
        let acks = state.acks.clone();
        let persistence_health = state.persistence_health.clone();
        state.runtime_health.set_store_writer(true);
        // Capture the guard before spawning so abort-before-first-poll
        // closes admission and settles the original ACK registry as well.
        let mut exit = WriterExit {
            control,
            drained: false,
        };
        runtime.spawn(async move {
            observation
                .run(run_store_writer_with_floors(
                    store,
                    rx,
                    persistence_health,
                    shutdown.clone(),
                    Some(acks),
                    floors,
                    lane,
                ))
                .await;
            exit.drained = *shutdown.borrow();
            drop(exit);
        })
    }
}
