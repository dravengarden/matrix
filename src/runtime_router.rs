//! Machine-aware registry for detached ACP runtimes.

#![warn(clippy::pedantic)]
#![allow(clippy::assert_is_empty)]
#![allow(
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate
)]

use std::collections::HashMap;
use std::sync::Arc;

use parking_lot::RwLock;

use crate::remote_runtime::{RemoteRuntime, RuntimeHighwaters};

/// Routes immutable session placement to the latest authenticated connection
/// for that machine.
pub struct RuntimeRouter {
    runtimes: RwLock<HashMap<String, Arc<RemoteRuntime>>>,
    highwaters: RwLock<HashMap<String, (String, Arc<RuntimeHighwaters>)>>,
}

impl RuntimeRouter {
    #[must_use]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            runtimes: RwLock::new(HashMap::new()),
            highwaters: RwLock::new(HashMap::new()),
        })
    }

    /// Return the per-machine worker-event highwater table shared across
    /// reconnects for the same verified Machine signing identity. Replacing
    /// the Machine's enrollment key (e.g., after CLI `machine-revoke` and
    /// re-enrollment) starts a fresh table.
    #[must_use]
    pub fn highwaters_for(
        &self,
        machine_id: &str,
        signing_identity: &str,
    ) -> Arc<RuntimeHighwaters> {
        if let Some((identity, existing)) = self.highwaters.read().get(machine_id)
            && identity == signing_identity
        {
            return Arc::clone(existing);
        }
        let mut table = self.highwaters.write();
        if let Some((identity, existing)) = table.get(machine_id)
            && identity == signing_identity
        {
            return Arc::clone(existing);
        }
        let fresh = Arc::new(RuntimeHighwaters::new());
        table.insert(
            machine_id.to_owned(),
            (signing_identity.to_owned(), Arc::clone(&fresh)),
        );
        fresh
    }

    #[must_use]
    pub fn runtime(&self, machine_id: &str) -> Option<Arc<RemoteRuntime>> {
        self.runtimes.read().get(machine_id).cloned()
    }

    #[must_use]
    pub fn connected(&self, machine_id: &str) -> bool {
        self.runtime(machine_id).is_some()
    }

    /// Every Machine that has a connection, with the runtime of that connection.
    #[must_use]
    pub fn connections(&self) -> Vec<(String, Arc<RemoteRuntime>)> {
        let runtimes = self.runtimes.read();
        let entries = runtimes.iter();
        entries
            .map(|(machine, runtime)| (machine.clone(), Arc::clone(runtime)))
            .collect()
    }

    #[must_use]
    pub fn has_connected_runtime(&self) -> bool {
        !self.runtimes.read().is_empty()
    }

    #[must_use]
    pub fn stats(&self) -> crate::remote_runtime::RemoteRuntimeStats {
        self.runtimes
            .read()
            .values()
            .map(|runtime| runtime.stats())
            .fold(
                crate::remote_runtime::RemoteRuntimeStats::default(),
                |mut total, stats| {
                    total.workers += stats.workers;
                    total.busy_workers += stats.busy_workers;
                    total.draining_workers += stats.draining_workers;
                    total.handoff_workers += stats.handoff_workers;
                    total.pending_commands += stats.pending_commands;
                    total
                },
            )
    }

    pub fn install(&self, machine_id: String, runtime: Arc<RemoteRuntime>) {
        if let Some(previous) = self.runtimes.write().insert(machine_id, runtime) {
            previous.disconnect();
        }
    }

    /// Atomically install `runtime` for `machine_id` only while `predicate`
    /// still holds (for example, while the owning control connection is still
    /// current). Prevents a superseded Machine socket from overwriting a newer
    /// connection's runtime.
    pub fn install_if<F>(
        &self,
        machine_id: String,
        runtime: Arc<RemoteRuntime>,
        predicate: F,
    ) -> bool
    where
        F: FnOnce() -> bool,
    {
        let mut runtimes = self.runtimes.write();
        if !predicate() {
            return false;
        }
        if let Some(previous) = runtimes.insert(machine_id, runtime) {
            previous.disconnect();
        }
        true
    }

    /// Stop consuming every runtime's events before persistence closes. An
    /// event this Controller does not consume is not acknowledged, so its
    /// worker replays it to the next Controller instead of losing it.
    pub fn disconnect_all(&self) {
        for runtime in self.runtimes.read().values() {
            runtime.disconnect();
        }
    }

    /// Fence and remove whichever runtime currently owns this Machine id.
    /// Administrative identity revocation uses this form because it is not
    /// tied to one connection epoch.
    pub fn remove(&self, machine_id: &str) {
        if let Some(runtime) = self.runtimes.write().remove(machine_id) {
            runtime.disconnect();
        }
        self.highwaters.write().remove(machine_id);
    }

    pub fn remove_if_current(&self, machine_id: &str, runtime: &Arc<RemoteRuntime>) {
        let mut runtimes = self.runtimes.write();
        if runtimes
            .get(machine_id)
            .is_some_and(|current| Arc::ptr_eq(current, runtime))
        {
            runtimes.remove(machine_id);
            runtime.disconnect();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::Hub;

    #[test]
    fn empty_router_does_not_synthesize_a_local_runtime() {
        let router = RuntimeRouter::new();
        assert!(router.runtime("local").is_none());
        assert!(router.runtime("hawk").is_none());
    }

    #[tokio::test]
    async fn colocated_machine_uses_the_same_registry_as_remote_machines() {
        let router = RuntimeRouter::new();
        let hawk = RemoteRuntime::for_test(Hub::new(), Vec::new());
        let falcon = RemoteRuntime::for_test(Hub::new(), Vec::new());
        router.install("hawk".to_owned(), Arc::clone(&hawk));
        router.install("falcon".to_owned(), Arc::clone(&falcon));
        assert!(router.connected("hawk"));
        assert!(Arc::ptr_eq(&router.runtime("hawk").expect("hawk"), &hawk));
        assert!(Arc::ptr_eq(
            &router.runtime("falcon").expect("falcon"),
            &falcon
        ));
    }

    #[tokio::test]
    async fn stale_disconnect_cannot_remove_replacement_runtime() {
        let router = RuntimeRouter::new();
        let first = RemoteRuntime::for_test(Hub::new(), Vec::new());
        let second = RemoteRuntime::for_test(Hub::new(), Vec::new());
        router.install("falcon".to_owned(), Arc::clone(&first));
        router.install("falcon".to_owned(), Arc::clone(&second));
        router.remove_if_current("falcon", &first);
        assert!(Arc::ptr_eq(
            &router.runtime("falcon").expect("replacement runtime"),
            &second
        ));
        router.remove_if_current("falcon", &second);
        assert!(router.runtime("falcon").is_none());
    }

    #[tokio::test]
    async fn explicit_remove_fences_the_current_runtime() {
        let router = RuntimeRouter::new();
        let runtime = RemoteRuntime::for_test(Hub::new(), Vec::new());
        router.install("macbook-air".to_owned(), Arc::clone(&runtime));

        router.remove("macbook-air");

        assert!(router.runtime("macbook-air").is_none());
        assert!(!runtime.connected());
    }

    #[tokio::test]
    async fn install_if_rejects_superseded_connection_without_disturbing_current() {
        let router = RuntimeRouter::new();
        let current = RemoteRuntime::for_test(Hub::new(), Vec::new());
        let stale = RemoteRuntime::for_test(Hub::new(), Vec::new());
        assert!(router.install_if("hawk".to_owned(), Arc::clone(&current), || true));
        assert!(!router.install_if("hawk".to_owned(), Arc::clone(&stale), || false));
        assert!(Arc::ptr_eq(
            &router.runtime("hawk").expect("current runtime preserved"),
            &current
        ));
    }

    #[tokio::test]
    async fn highwaters_survive_transient_disconnect_and_reset_on_revoke_or_reenroll() {
        let router = RuntimeRouter::new();
        let first = RemoteRuntime::for_test(Hub::new(), Vec::new());
        let hw1 = router.highwaters_for("ovh", "pk-v1");
        hw1.advance(("sess-1".to_owned(), "epoch-1".to_owned()), 42);
        router.install("ovh".to_owned(), Arc::clone(&first));

        router.remove_if_current("ovh", &first);
        let hw2 = router.highwaters_for("ovh", "pk-v1");
        assert!(Arc::ptr_eq(&hw1, &hw2));
        assert_eq!(
            hw2.get(&("sess-1".to_owned(), "epoch-1".to_owned())),
            Some(42)
        );

        // CLI revoke + re-enrollment rotates the verified signing key; the new
        // enrollment must not inherit the old enrollment's watermarks.
        let hw_reenrolled = router.highwaters_for("ovh", "pk-v2");
        assert!(!Arc::ptr_eq(&hw1, &hw_reenrolled));
        assert_eq!(
            hw_reenrolled.get(&("sess-1".to_owned(), "epoch-1".to_owned())),
            None
        );
        hw_reenrolled.advance(("sess-2".to_owned(), "epoch-2".to_owned()), 7);

        router.remove("ovh");
        let hw3 = router.highwaters_for("ovh", "pk-v2");
        assert!(!Arc::ptr_eq(&hw_reenrolled, &hw3));
        assert_eq!(hw3.get(&("sess-2".to_owned(), "epoch-2".to_owned())), None);
    }
}
