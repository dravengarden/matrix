//! A Machine proves its egress shortly after it connects, but its Welcome
//! inventory arrives first. Placement refuses to project those snapshots, and
//! an idle worker sends no other: without a replay its session keeps the
//! status it had before the reconnect (`Exited` after a Controller restart)
//! while its live worker can be neither woken nor hibernated.
//!
//! Nothing is admitted here. A held snapshot passes the complete admission
//! again once the evidence exists.
use super::{HashSet, Ordering, Shared, WorkerSnapshot};

pub(in crate::remote_runtime) struct Held {
    worker: WorkerSnapshot,
    /// The worker entered the cache although it was not projected. A replay
    /// must not bring it back after it left.
    cached: bool,
}

fn cached(shared: &Shared, worker: &WorkerSnapshot) -> bool {
    shared
        .workers
        .lock()
        .get(&worker.session_id)
        .is_some_and(|current| current.worker_epoch == worker.worker_epoch)
}

fn awaits_evidence(shared: &Shared, session_id: &str) -> bool {
    shared
        .hub
        .session_info(session_id)
        .is_some_and(|info| shared.hub.runtime_placement_awaits_evidence(&info.meta))
}

/// A newer observation replaces the held one. Returns whether this one must
/// be replayed, decided before its admission so that evidence arriving
/// meanwhile cannot lose it; replaying a projected snapshot is idempotent.
pub(super) fn begin(shared: &Shared, worker: &WorkerSnapshot) -> bool {
    shared
        .snapshot_admission
        .awaiting_evidence
        .lock()
        .remove(&worker.session_id);
    worker.has_connected_owner() && awaits_evidence(shared, &worker.session_id)
}

pub(super) fn hold(shared: &Shared, worker: &WorkerSnapshot) {
    let held = Held {
        worker: worker.clone(),
        cached: cached(shared, worker),
    };
    shared
        .snapshot_admission
        .awaiting_evidence
        .lock()
        .insert(worker.session_id.clone(), held);
}

pub(in crate::remote_runtime) fn retain(shared: &Shared, ids: &HashSet<String>) {
    shared
        .snapshot_admission
        .awaiting_evidence
        .lock()
        .retain(|id, _| ids.contains(id));
}

/// Queue the held snapshots whose Machine has proven its egress. Called by
/// the pump, which serializes every projection, before it drains the queue.
pub(in crate::remote_runtime) fn retry(shared: &Shared) {
    let ids: Vec<String> = shared
        .snapshot_admission
        .awaiting_evidence
        .lock()
        .keys()
        .cloned()
        .collect();
    for id in ids {
        if awaits_evidence(shared, &id) {
            continue;
        }
        let Some(held) = shared
            .snapshot_admission
            .awaiting_evidence
            .lock()
            .remove(&id)
        else {
            continue;
        };
        if held.cached && !cached(shared, &held.worker) {
            continue;
        }
        let protocol = shared.protocol.load(Ordering::Acquire);
        // A queued observation is newer than the held one.
        shared
            .pending_inventory
            .lock()
            .entry(id)
            .or_insert((held.worker, protocol, true));
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Arc, RemoteRuntime, inventory};
    use super::*;
    use crate::core::{Hub, Status};
    use crate::project_placement::{EgressConnection, RuntimeRestrictions, test_host};

    fn idle_worker() -> WorkerSnapshot {
        serde_json::from_value(serde_json::json!({
            "session_id":"s","worker_epoch":"live","generation":"gen","state":"running",
            "launch":{"session_id":"s","provider":"claude-code","cwd":"/work","generation":"gen"}
        }))
        .unwrap()
    }

    /// A dormant-looking session whose idle worker survived, reported by a
    /// Machine that has just connected.
    async fn reconnected(
        machine: &str,
    ) -> (
        Hub,
        Arc<RemoteRuntime>,
        impl FnOnce() -> EgressConnection + use<>,
    ) {
        let (floor, prove) = test_host(machine);
        let hub = Hub::new();
        hub.configure_runtime_restrictions(Arc::new(
            RuntimeRestrictions::with_test_inventory(&[format!("claude-code={machine}")], &floor)
                .unwrap(),
        ));
        let meta = serde_json::from_value(serde_json::json!({
            "id":"s","provider":"claude-code","machine_id":machine,"cwd":"/work",
            "title":"Idle","status":"exited"
        }))
        .unwrap();
        assert!(hub.project_persisted_session(meta));
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![]);
        inventory::update_worker_snapshots(
            &runtime.shared,
            vec![idle_worker()],
            crate::runtime_wire::PROTOCOL_VERSION,
        )
        .await;
        (hub, runtime, prove)
    }

    async fn pump(runtime: &RemoteRuntime) {
        inventory::drain_ready_ingress(&runtime.shared, &mut Vec::new())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn idle_worker_reported_before_the_egress_evidence_is_projected_once_it_exists() {
        let (hub, runtime, prove) = reconnected("test-evidence-replay").await;
        assert!(runtime.has_worker("s"));
        pump(&runtime).await;
        assert_eq!(hub.status("s"), Some(Status::Exited), "placement unproven");

        let _evidence = prove();
        pump(&runtime).await;
        assert_eq!(hub.status("s"), Some(Status::Running));
        assert!(
            runtime
                .shared
                .snapshot_admission
                .awaiting_evidence
                .lock()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn a_worker_that_left_meanwhile_is_not_brought_back() {
        let (hub, runtime, prove) = reconnected("test-evidence-left").await;
        runtime.shared.workers.lock().remove("s");
        let _evidence = prove();
        pump(&runtime).await;
        assert!(!runtime.has_worker("s"));
        assert_eq!(hub.status("s"), Some(Status::Exited));
    }
}
