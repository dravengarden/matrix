//! Worker events that a moved session leaves with the Machine for now, and the
//! request to send them again. See [`crate::core`]'s `output_pause`.

use std::sync::atomic::Ordering;
use std::time::Duration;

use anyhow::Result;
use tokio::io::AsyncWrite;

use super::{
    Frame, RuntimeEvent, Shared, WorkerSnapshot, WorkerState, foreign_session, write_broker_frame,
};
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

/// What the Machine's last word about the session means for one of its workers.
///
/// A worker whose agent has ended reports that, and stays until its events were
/// acknowledged. When its process ends too, the Machine reports the same once
/// more, so only the next connection tells the two apart: there, a session
/// without a worker has a placeholder. One that says "starting" can still wait
/// for the worker to come back, after the Machine's own restart.
fn classify(worker: Option<&WorkerSnapshot>, worker_epoch: &str) -> OutputWorker {
    let Some(worker) = worker else {
        return OutputWorker::Unlisted;
    };
    let ended = matches!(worker.state, WorkerState::Exited | WorkerState::Crashed);
    let gone = if worker.worker_epoch == worker_epoch {
        // The Machine says so only after the process was stopped.
        ended && worker.exit_detail.as_deref() == Some("hibernated")
    } else {
        ended || worker.has_connected_owner()
    };
    if gone {
        OutputWorker::Gone
    } else {
        let known = worker.worker_epoch == worker_epoch;
        OutputWorker::Keeps {
            last: known.then_some(worker.last_runtime_seq),
        }
    }
}

/// A new connection: the waits between requests belong to the old one.
pub(super) fn connected_anew(shared: &Shared) {
    for session_id in shared.hub.sessions_behind() {
        if !foreign_session(shared, &session_id) {
            shared.hub.request_output_anew(&session_id);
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
        // Without its history it is not known what the ledger has.
        if foreign_session(shared, &session_id) || shared.hub.session_is_cold(&session_id) {
            continue;
        }
        let worker = shared.workers.lock().get(&session_id).cloned();
        let state = |epoch: &str| classify(worker.as_ref(), epoch);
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
