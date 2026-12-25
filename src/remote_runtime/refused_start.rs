//! What it means when the Machine refuses a start for the session's earlier
//! worker. Its words name the subscription, whatever differs.
use std::collections::HashMap;

use parking_lot::Mutex;

use super::{Shared, WorkerSnapshot, WorkerState};
use crate::core::wait_reason;

/// The Machine's own words, for a release as well as for an account.
const MACHINE_REFUSAL: &str = "session subscription cannot change through worker adoption";

/// The release and its digest of each such worker, by session.
pub(super) type OtherReleases = Mutex<HashMap<String, (String, String)>>;

/// Remember a live worker that differs from its session in the release only.
/// Such a snapshot is declined, so nothing else here knows of the worker.
pub(super) fn observe(shared: &Shared, worker: &WorkerSnapshot) {
    let session = shared.hub.session_info(&worker.session_id);
    let release = (worker.launch.as_ref().zip(session))
        .filter(|(launch, session)| {
            let meta = &session.meta;
            !matches!(worker.state, WorkerState::Exited | WorkerState::Crashed)
                && meta.provider == launch.provider
                && meta.provider_account_id == launch.provider_account_id
                && meta.provider_auth_generation == launch.provider_auth_generation
        })
        .map(|(launch, _)| {
            let digest = launch.provider_generation_digest.clone();
            (launch.provider_version.clone(), digest)
        });
    let mut others = shared.other_releases.lock();
    match release {
        Some(release) => others.insert(worker.session_id.clone(), release),
        None => others.remove(&worker.session_id),
    };
}

/// The same `reason`, but that refusal in words that are true.
pub(super) fn explain(shared: &Shared, session: &str, reason: Option<String>) -> Option<String> {
    if reason.as_deref() != Some(MACHINE_REFUSAL) {
        return reason;
    }
    let release = shared.other_releases.lock().get(session).cloned();
    let differs = release.zip(shared.hub.session_info(session)).is_some_and(
        |((version, digest), session)| {
            let meta = session.meta;
            (meta.provider_version, meta.provider_generation_digest) != (version, digest)
        },
    );
    let why = if differs {
        wait_reason::OTHER_RELEASE
    } else {
        wait_reason::OTHER_WORKER
    };
    Some(why.to_owned())
}
