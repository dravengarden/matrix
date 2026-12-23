//! Worker events that a moved session leaves with the Machine for now, and the
//! request to send them again. See [`crate::core`]'s `output_pause`.

use std::sync::atomic::Ordering;
use std::time::Duration;

use anyhow::Result;
use tokio::io::AsyncWrite;

use super::{Frame, RuntimeEvent, Shared, WorkerState, foreign_session, write_broker_frame};
use crate::core::{Offer, OutputWorker};
use crate::model::estimated_json_bytes;

/// How long a burst may hold up the connection before the session is paused. A
/// ledger that works has stored everything by then.
const MOMENT: Duration = Duration::from_secs(2);

pub(super) fn event_bytes(event: &RuntimeEvent) -> usize {
    let content = match event {
        RuntimeEvent::Update { update, .. } => estimated_json_bytes(update),
        RuntimeEvent::ConfigOptions { options } => estimated_json_bytes(options),
        RuntimeEvent::UndeliveredPrompt { content, .. } => {
            content.iter().map(estimated_json_bytes).sum()
        }
        _ => 0,
    };
    content.saturating_add(256)
}

/// Whether a moved session takes a new event now. One that it leaves is not
/// acknowledged, so the Machine keeps it.
pub(super) async fn takes(
    shared: &Shared,
    key: &(String, String),
    runtime_seq: u64,
    seen: Option<u64>,
    bytes: usize,
) -> bool {
    let (session_id, worker_epoch) = key;
    let started = tokio::time::Instant::now();
    loop {
        let offer = shared
            .hub
            .offer_output(session_id, worker_epoch, runtime_seq, seen, bytes);
        match offer {
            Offer::Take => return true,
            Offer::Later => return false,
            Offer::Gap => {
                // A new connection would bring the same events. Nothing is
                // skipped.
                let reason = "worker events before this one are missing";
                shared.hub.hold_output(session_id, reason);
                return false;
            }
            Offer::Full if started.elapsed() < MOMENT => {
                // It makes the lane store open text at once, too.
                let stored = shared.hub.session_store_barrier(session_id);
                if let Some(stored) = stored {
                    let _ = tokio::time::timeout(MOMENT, stored).await;
                }
                // The report of the lane takes its own way.
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            Offer::Full => {
                shared
                    .hub
                    .pause_output(session_id, worker_epoch, runtime_seq);
                return false;
            }
        }
    }
}

/// Ask for the events that the paused sessions of this Machine left out, once
/// the ledger works again. Only the session's own worker repeats them. An older
/// Machine ignores the request.
pub(super) async fn ask_again<W: AsyncWrite + Unpin + Send>(
    shared: &Shared,
    writer: &mut W,
) -> Result<()> {
    if !shared.inventory_seen.load(Ordering::Acquire) {
        return Ok(());
    }
    for session_id in shared.hub.sessions_behind() {
        if foreign_session(shared, &session_id) {
            continue;
        }
        let worker = shared.workers.lock().get(&session_id).cloned();
        let state = |epoch: &str| match &worker {
            None => OutputWorker::Unknown,
            Some(worker)
                if worker.worker_epoch == epoch
                    && (worker.has_connected_owner()
                        || !matches!(worker.state, WorkerState::Exited | WorkerState::Crashed)) =>
            {
                OutputWorker::Here
            }
            Some(_) => OutputWorker::Ended,
        };
        for worker_epoch in shared.hub.missed_output(&session_id, state) {
            tracing::info!(session = %session_id, "asking the Machine for output again");
            let key = (session_id.clone(), worker_epoch);
            let after_runtime_seq = shared.highwaters.lock().get(&key).unwrap_or(0);
            let (session_id, worker_epoch) = key;
            let request = Frame::Replay {
                session_id,
                worker_epoch,
                after_runtime_seq,
            };
            write_broker_frame(writer, &request).await?;
        }
    }
    Ok(())
}
