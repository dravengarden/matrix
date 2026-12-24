//! The store writer's way to the ledger, and back to the Hub.
//!
//! The writer starts before the Home opens its ledger. Rows of moved sessions
//! wait in memory until then, under the limits of the lane.

use std::sync::Arc;

use anyhow::Context as _;
use tokio::sync::{mpsc, watch};

use crate::actor_ledger::Ledger;
use crate::core::Hub;
use crate::runtime_router::RuntimeRouter;
use crate::server::background_jobs::moved_lane::{Answer, LaneConfig, Limits, Record, Report};
use crate::transcript::record::{Commit, StoredSession};

/// The ledger once it is open.
struct Later(watch::Receiver<Option<Ledger>>);

impl Later {
    fn get(&self) -> impl Future<Output = anyhow::Result<Ledger>> + Send + 'static {
        let mut opened = self.0.clone();
        async move {
            let ledger = opened.wait_for(Option::is_some).await;
            let ledger = ledger.context("the ledger was never opened")?;
            ledger.clone().context("the ledger is not open")
        }
    }
}

impl Record for Later {
    fn load(&self, session_id: String) -> Answer<Option<StoredSession>> {
        let ledger = self.get();
        Box::pin(async move { ledger.await?.load(session_id).await })
    }

    fn commit(&self, commit: Arc<Commit>) -> Answer<usize> {
        let ledger = self.get();
        Box::pin(async move { Record::commit(&ledger.await?, commit).await })
    }
}

pub(super) struct MovedOutput {
    ledger: watch::Sender<Option<Ledger>>,
    reports: Option<mpsc::UnboundedReceiver<Report>>,
    /// Sessions have moved.
    needed: bool,
}

impl MovedOutput {
    pub(super) fn new(needed: bool) -> (Self, LaneConfig) {
        let (ledger, opened) = watch::channel(None);
        let (tell, reports) = mpsc::unbounded_channel();
        let lane = LaneConfig {
            record: Arc::new(Later(opened)),
            reports: tell,
            limits: Limits::default(),
        };
        let reports = Some(reports);
        let own = Self {
            ledger,
            reports,
            needed,
        };
        (own, lane)
    }

    pub(super) fn needed(&self) -> bool {
        self.needed
    }

    pub(super) fn connect(
        &mut self,
        ledger: Option<Ledger>,
        hub: &Hub,
        machines: &Arc<RuntimeRouter>,
    ) {
        if ledger.is_none() && self.needed {
            tracing::error!("sessions moved to a ledger that this Controller does not open");
        }
        self.ledger.send_replace(ledger);
        if let Some(reports) = self.reports.take() {
            tokio::spawn(tell_hub(reports, hub.clone(), machines.clone()));
        }
    }
}

/// Ends with the store writer.
pub(in crate::server) async fn tell_hub(
    mut reports: mpsc::UnboundedReceiver<Report>,
    hub: Hub,
    machines: Arc<RuntimeRouter>,
) {
    while let Some(report) = reports.recv().await {
        match report {
            Report::Stored {
                session_id,
                worker_epoch,
                runtime_seq,
            } => {
                hub.output_stored(&session_id, &worker_epoch, runtime_seq);
                let machine = hub.session_machine_id(&session_id);
                if let Some(machine) = machine.and_then(|id| machines.runtime(&id)) {
                    machine.output_stored();
                }
            }
            Report::Held { session_id, reason } => hub.hold_output(&session_id, &reason),
            Report::Cleared { session_id } => {
                hub.end_clear_conversation(&session_id);
                // What was written since then goes out by the usual rules, as
                // after a Clear that no restart interrupted.
                hub.retry_resource_wait(&session_id);
            }
        }
    }
}

#[cfg(test)]
#[path = "moved_output_tests.rs"]
mod tests;
