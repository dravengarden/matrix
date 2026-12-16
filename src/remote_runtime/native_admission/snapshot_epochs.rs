//! Worker epochs whose snapshots this connection refused or must replay.
use super::{HashMap, HashSet, Mutex, Shared};

/// What this connection decided about the worker snapshots it received.
#[derive(Default)]
pub(in crate::remote_runtime) struct SnapshotAdmission {
    pub(in crate::remote_runtime) rejected_epochs: Mutex<HashSet<(String, String)>>,
    transient_failures: Mutex<HashSet<(String, String)>>,
    pub(super) awaiting_evidence: Mutex<HashMap<String, super::awaiting_evidence::Held>>,
}

const MAX_REJECTED_WORKER_EPOCHS: usize = 4096;

pub(super) fn is_rejected_worker_epoch(
    shared: &Shared,
    session_id: &str,
    worker_epoch: &str,
) -> bool {
    shared
        .snapshot_admission
        .rejected_epochs
        .lock()
        .contains(&(session_id.to_owned(), worker_epoch.to_owned()))
}

pub(super) fn mark_rejected_worker_epoch(shared: &Shared, session_id: &str, worker_epoch: &str) {
    let mut rejected = shared.snapshot_admission.rejected_epochs.lock();
    if rejected.len() >= MAX_REJECTED_WORKER_EPOCHS {
        rejected.clear();
    }
    rejected.insert((session_id.to_owned(), worker_epoch.to_owned()));
}

pub(super) fn clear_rejected_worker_epoch(shared: &Shared, session_id: &str, worker_epoch: &str) {
    shared
        .snapshot_admission
        .rejected_epochs
        .lock()
        .remove(&(session_id.to_owned(), worker_epoch.to_owned()));
}

pub(super) fn is_transient_snapshot_failure(
    shared: &Shared,
    session_id: &str,
    worker_epoch: &str,
) -> bool {
    shared
        .snapshot_admission
        .transient_failures
        .lock()
        .contains(&(session_id.to_owned(), worker_epoch.to_owned()))
}

pub(super) fn mark_transient_snapshot_failure(
    shared: &Shared,
    session_id: &str,
    worker_epoch: &str,
) {
    let mut failed = shared.snapshot_admission.transient_failures.lock();
    if failed.len() >= MAX_REJECTED_WORKER_EPOCHS {
        failed.clear();
    }
    failed.insert((session_id.to_owned(), worker_epoch.to_owned()));
}

pub(super) fn clear_transient_snapshot_failure(
    shared: &Shared,
    session_id: &str,
    worker_epoch: &str,
) {
    shared
        .snapshot_admission
        .transient_failures
        .lock()
        .remove(&(session_id.to_owned(), worker_epoch.to_owned()));
}
