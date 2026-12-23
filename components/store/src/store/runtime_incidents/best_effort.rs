//! Incidents that accompany other work, such as storing a transcript.
//!
//! In the Home ledger they are in another database than that work. So trouble
//! there costs the incident, after a bounded retry, and never the work.
use std::{
    future::Future,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use anyhow::{Result, anyhow};
use tokio::time::Instant;

use super::ledger::SignalTables;
use crate::store::{RuntimeIncidentWrite, Store, ledger_place::Place};

/// The time that one write may take, with its retries.
const LIMIT: Duration = Duration::from_secs(2);
const RETRIES: u32 = 3;
/// After a loss, writes get one short try for a while. Many sessions can fail
/// together, and their incidents are written one after the other.
const CAUTIOUS: Duration = Duration::from_secs(10);
const CAUTIOUS_LIMIT: Duration = Duration::from_millis(100);

#[derive(Default)]
pub(in crate::store) struct Incidents {
    pub(super) place: Place<SignalTables>,
    lost: AtomicU64,
    last_loss: Mutex<Option<Instant>>,
}

impl Incidents {
    fn cautious(&self) -> bool {
        let last = self.last_loss.lock();
        let last = *last.unwrap_or_else(PoisonError::into_inner);
        last.is_some_and(|at| at.elapsed() < CAUTIOUS)
    }

    /// `None` if the write was given up. It is counted then, and may still
    /// happen if the ledger was only slow.
    async fn bounded<T, W: Future<Output = Result<T>>>(
        &self,
        what: &str,
        write: impl Fn() -> W,
    ) -> Option<T> {
        // Without an open Home a retry is of no use.
        let closed = match self.place.stay().await {
            Err(error) => Some(error),
            Ok(place) => {
                let home = place.home().filter(|home| !home.is_open());
                home.map(|_| anyhow!("the Home is not open"))
            }
        };
        let error = if let Some(error) = closed {
            error
        } else {
            let (limit, retries) = if self.cautious() {
                (CAUTIOUS_LIMIT, 0)
            } else {
                (LIMIT, RETRIES)
            };
            let tries = async {
                let mut attempt = 0;
                loop {
                    match write().await {
                        Err(_) if attempt < retries => {
                            tokio::time::sleep(Duration::from_millis(50 << attempt)).await;
                            attempt += 1;
                        }
                        result => return result,
                    }
                }
            };
            match tokio::time::timeout(limit, tries).await {
                Ok(Ok(written)) => return Some(written),
                Ok(Err(error)) => error,
                Err(_) => anyhow!("the ledger did not answer in time"),
            }
        };
        *self
            .last_loss
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
        let lost = self.lost.fetch_add(1, Ordering::Relaxed) + 1;
        tracing::error!(
            error = format!("{error:#}"),
            what,
            lost,
            "an incident write was given up"
        );
        None
    }
}

impl Store {
    /// Store an incident beside other work. In the Home ledger it may be lost,
    /// which `incident_writes_lost` counts. Use `upsert_runtime_incident`
    /// where the incident is the only copy of something.
    ///
    /// # Errors
    /// When the main Store has the incidents and cannot write.
    pub async fn note_runtime_incident(&self, incident: &RuntimeIncidentWrite) -> Result<()> {
        if let Ok(place) = self.incidents.place.stay().await
            && place.home().is_none()
        {
            return self.upsert_incident_at(&place, incident).await;
        }
        let write = || self.upsert_runtime_incident(incident);
        self.incidents.bounded(&incident.id, write).await;
        Ok(())
    }

    /// `recover_runtime_incident` beside other work. If it is lost, the next
    /// recovery of the session closes the incident too.
    ///
    /// # Errors
    /// When the main Store has the incidents and cannot write.
    pub async fn note_incident_recovery(
        &self,
        session_id: &str,
        recovered_at_ms: i64,
        outcome: &str,
    ) -> Result<u64> {
        if let Ok(place) = self.incidents.place.stay().await
            && place.home().is_none()
        {
            return self
                .recover_incident_at(&place, session_id, recovered_at_ms, outcome)
                .await;
        }
        let write = || self.recover_runtime_incident(session_id, recovered_at_ms, outcome);
        let recovered = self.incidents.bounded(session_id, write).await;
        Ok(recovered.unwrap_or_default())
    }

    /// Incident writes given up since the start of this process.
    #[must_use]
    pub fn incident_writes_lost(&self) -> u64 {
        self.incidents.lost.load(Ordering::Relaxed)
    }
}
