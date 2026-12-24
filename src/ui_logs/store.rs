//! Sends batches to Vela and reads them back.
use super::*;
use crate::vela::{Sender, sql};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::Semaphore;

/// Vela answers after a write to disk, within some milliseconds. A batch that
/// waits longer goes back to the spool of its browser.
const SEND_TIMEOUT: Duration = Duration::from_secs(5);
/// Batches on their way to Vela. A request has at most `MAX_BODY_BYTES`, so
/// this also limits the memory that a slow Vela can cost.
const MAX_SENDING: usize = 32;

#[derive(Debug, Default)]
pub struct UiLogHealth {
    accepted_batches: AtomicU64,
    accepted_events: AtomicU64,
    refused_batches: AtomicU64,
    dropped_batches: AtomicU64,
    write_failures: AtomicU64,
}

impl UiLogHealth {
    pub fn accepted_batches(&self) -> u64 {
        self.accepted_batches.load(Ordering::Relaxed)
    }
    pub fn accepted_events(&self) -> u64 {
        self.accepted_events.load(Ordering::Relaxed)
    }
    pub fn refused_batches(&self) -> u64 {
        self.refused_batches.load(Ordering::Relaxed)
    }
    /// Batches that were not stored, those with a failed write included.
    pub fn dropped_batches(&self) -> u64 {
        self.dropped_batches.load(Ordering::Relaxed)
    }
    pub fn write_failures(&self) -> u64 {
        self.write_failures.load(Ordering::Relaxed)
    }
}

#[derive(Debug)]
struct Vela {
    sender: Sender,
    reader: sql::Reader,
    sending: Arc<Semaphore>,
}

/// UI logs in the Vela store of this host, or nowhere if it has none.
#[derive(Clone, Debug, Default)]
pub struct UiLogs {
    vela: Option<Arc<Vela>>,
    health: Arc<UiLogHealth>,
}

impl UiLogs {
    #[must_use]
    pub fn disabled() -> Self {
        Self::default()
    }

    pub fn new(collector: &str, reader: sql::Reader) -> Result<Self> {
        Ok(Self {
            vela: Some(Arc::new(Vela {
                sender: Sender::new(collector, SEND_TIMEOUT)?,
                reader,
                sending: Arc::new(Semaphore::new(MAX_SENDING)),
            })),
            health: Arc::default(),
        })
    }

    /// The store of Vela that has them.
    #[must_use]
    pub fn dir(&self) -> Option<&Path> {
        self.reader().map(sql::Reader::data_dir)
    }

    #[must_use]
    pub fn health(&self) -> &UiLogHealth {
        &self.health
    }

    #[cfg(test)]
    pub(super) fn free(&self) -> usize {
        self.vela.as_ref().unwrap().sending.available_permits()
    }

    pub(super) fn reader(&self) -> Option<&sql::Reader> {
        self.vela.as_deref().map(|vela| &vela.reader)
    }

    /// The size and limits of the stream. `None` before its first record.
    pub async fn stats(&self) -> Option<sql::StreamStats> {
        self.reader()?
            .stats(SERVICE_NAME, Duration::from_secs(2))
            .await
            .ok()
            .filter(|stats| stats.health.segment_count > 0 || stats.health.hot_bytes > 0)
    }

    /// Returns only once Vela has the batch on disk or it is clear that this
    /// attempt did not succeed. There is no queue here that could lose it.
    pub async fn submit(
        &self,
        principal: &str,
        batch: UiLogBatch,
    ) -> std::result::Result<UiLogAdmission, &'static str> {
        let records = records(principal, &batch, chrono::Utc::now().timestamp_millis())
            .inspect_err(|_| add(&self.health.refused_batches, 1))?;
        let count = records.len();
        let Some(vela) = self.vela.clone() else {
            add(&self.health.dropped_batches, 1);
            return Ok(UiLogAdmission::Discarded);
        };
        let Ok(permit) = Arc::clone(&vela.sending).try_acquire_owned() else {
            add(&self.health.dropped_batches, 1);
            return Ok(UiLogAdmission::Dropped);
        };
        // A page that goes away while it sends does not stop the write.
        let sent = tokio::spawn(async move {
            let _permit = permit;
            vela.sender.send(SERVICE_NAME, records).await
        })
        .await;
        let failure = match sent {
            Ok(Ok(())) => {
                add(&self.health.accepted_batches, 1);
                add(&self.health.accepted_events, count as u64);
                return Ok(UiLogAdmission::Accepted(count));
            }
            Ok(Err(error)) => crate::vela::failure(&error),
            Err(_) => "task_failed",
        };
        signal_codes::record_failure(SignalCode::CowboyLogsWriteFailed, "ui_send", failure);
        add(&self.health.write_failures, 1);
        add(&self.health.dropped_batches, 1);
        Ok(UiLogAdmission::Dropped)
    }
}

fn add(counter: &AtomicU64, count: u64) {
    counter.fetch_add(count, Ordering::Relaxed);
}

fn invalid(error: impl std::fmt::Display) -> &'static str {
    tracing::debug!(%error, "cannot encode a UI batch");
    "invalid UI batch data"
}

pub(super) fn records(
    principal: &str,
    batch: &UiLogBatch,
    now_ms: i64,
) -> std::result::Result<Vec<Value>, &'static str> {
    if batch.events.is_empty() || batch.events.len() > MAX_EVENTS_PER_BATCH {
        return Err("invalid UI log batch size");
    }
    if batch
        .principal
        .as_deref()
        .is_some_and(|owner| owner != principal)
    {
        return Err("UI batch principal changed");
    }
    let id = match &batch.batch_id {
        Some(id) if valid_token(id, 128) => id.clone(),
        Some(_) => return Err("invalid UI batch identity"),
        // An old client does not retry with the same batch.
        None => uuid::Uuid::new_v4().to_string(),
    };
    // A retry repeats the batch byte by byte and so gets the same keys: Vela
    // shows one of the copies. A batch that differs hides none of another.
    let content = serde_json::to_vec(batch).map_err(invalid)?;
    let content = Sha256::digest(&content);
    let origin = Origin {
        owner: signal_owner_key(principal),
        platform: normalize_platform(batch.platform.as_deref()),
        surface: normalize_surface(batch.surface.as_deref()),
        build: batch
            .build
            .as_deref()
            .map(redact_message)
            .filter(|build| valid_token(build, 64))
            .map_or_else(|| "unknown".into(), Into::into),
    };
    batch
        .events
        .iter()
        .enumerate()
        .map(|(index, event)| {
            let key = Sha256::digest(format!("{principal}\0{id}\0{content:x}\0{index}"));
            record(event, &origin, now_ms, format!("{key:x}")[..32].into()).map_err(invalid)
        })
        .collect()
}
