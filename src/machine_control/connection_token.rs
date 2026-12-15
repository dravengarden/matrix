use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Created only by installing an authenticated channel. Not deserializable;
/// even accidentally reusing an epoch string creates a distinct incarnation.
#[derive(Clone, Debug)]
pub struct ConnectionToken(pub(super) Arc<ConnectionIdentity>);

static NEXT_CONNECTION_EPOCH: AtomicU64 = AtomicU64::new(1);

#[derive(Debug)]
pub(super) struct ConnectionIdentity {
    pub(super) machine_id: String,
    pub(super) epoch: String,
    conn_epoch: u64,
    registered: std::time::Instant,
    witness_answered: std::sync::OnceLock<()>,
    device: std::sync::OnceLock<serde_json::Value>,
    retired: Arc<crate::machine_transport::RetirementFence>,
}

impl ConnectionToken {
    pub(super) fn new(machine_id: String, epoch: String) -> Self {
        Self(Arc::new(ConnectionIdentity {
            machine_id,
            epoch,
            registered: std::time::Instant::now(),
            witness_answered: std::sync::OnceLock::new(),
            device: std::sync::OnceLock::new(),
            conn_epoch: NEXT_CONNECTION_EPOCH.fetch_add(1, Ordering::Relaxed),
            retired: crate::machine_transport::RetirementFence::new(),
        }))
    }

    /// Registration precedes the initial challenge. A missing reply only
    /// defers resume for one challenge interval, never on later refreshes.
    pub fn initial_witness_pending(&self) -> bool {
        self.0.witness_answered.get().is_none()
            && self.0.registered.elapsed() < std::time::Duration::from_secs(30)
            && !self.is_retired()
    }

    /// Includes malformed replies and explicit negative observations.
    pub fn finish_initial_witness(&self) {
        self.0.witness_answered.get_or_init(|| ());
    }

    pub fn observe_device(&self, values: serde_json::Value) {
        self.0.device.get_or_init(|| values);
    }
    pub fn device_observation(&self) -> Option<&serde_json::Value> {
        if self.is_retired() {
            return None;
        }
        self.0.device.get()
    }

    pub(super) fn retire(&self) {
        self.0.retired.retire();
    }

    #[must_use]
    pub fn is_retired(&self) -> bool {
        self.0.retired.is_retired()
    }

    #[must_use]
    pub fn retirement_fence(&self) -> Arc<crate::machine_transport::RetirementFence> {
        Arc::clone(&self.0.retired)
    }

    pub fn machine_id(&self) -> &str {
        &self.0.machine_id
    }

    /// The authenticated handshake's epoch, also recorded as the Machine's
    /// current `connection_epoch` before this token is installed.
    pub fn epoch(&self) -> &str {
        &self.0.epoch
    }

    /// Controller-local monotonic connection epoch (`>= 1`; `0` is reserved for
    /// local reads) used to invalidate diagnostic baselines across Machine
    /// reconnects (R2-M10).
    #[must_use]
    pub fn conn_epoch(&self) -> u64 {
        self.0.conn_epoch
    }

    pub fn same(&self, other: &Self) -> bool {
        self.0.epoch == other.0.epoch && Arc::ptr_eq(&self.0, &other.0)
    }

    /// A connection identity of its own, for Controller tests.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn for_test(machine_id: &str, epoch: &str) -> Self {
        Self::new(machine_id.to_owned(), epoch.to_owned())
    }
}
