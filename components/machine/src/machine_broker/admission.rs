use super::*;

/// Memory a cold worker launch may still claim while it starts. Measured on
/// OVH (2026-10-15): worker cgroup peaks p50 391 MiB, max 554 MiB.
const LAUNCH_RESERVE_BYTES: u64 = 512 << 20;
/// Cold launches that may be starting at once.
const LAUNCH_CONCURRENCY: usize = 2;
/// How long a launch waits for headroom before it is refused: the
/// Controller's own startup deadlines are 150-180 s, and its memory reclaim
/// acts within a heartbeat or two of headroom falling below 1 GiB.
pub(super) const LAUNCH_ADMISSION_WAIT: Duration = Duration::from_secs(60);
const LAUNCH_ADMISSION_POLL: Duration = Duration::from_secs(1);
/// Launch refusal detail. The Controller classifies "out of memory" as
/// resource exhaustion, and a memory refusal never quarantines a generation.
pub(super) const LAUNCH_REFUSED_FOR_MEMORY: &str =
    "worker launch refused: out of memory headroom on this Device";

pub(super) static LAUNCH_SLOTS: tokio::sync::Semaphore =
    tokio::sync::Semaphore::const_new(LAUNCH_CONCURRENCY);

/// An admitted cold launch: holds a launch slot and its memory reservation
/// until the worker is ready or the launch ends. The reservation lives in the
/// Device-wide byte ledger shared with Machine browser starts.
pub(super) struct LaunchAdmission {
    pub(super) _slot: tokio::sync::SemaphorePermit<'static>,
    pub(super) _reservation: crate::launch_ledger::Reservation,
}

/// The Device's headroom for launch admission. Tests do not gate on the
/// memory of the host that runs them.
fn launch_headroom() -> Option<u64> {
    if cfg!(test) {
        None
    } else {
        crate::machine_cli::host_resources::memory_headroom_bytes()
    }
}

impl Broker {
    pub(super) async fn reserve_launch_memory(
        &self,
        session_id: &str,
    ) -> crate::launch_ledger::Admission {
        let sessions = Arc::clone(&self.cancelled_sessions);
        let session_id = session_id.to_owned();
        let cancelled = move || sessions.lock().contains(&session_id);
        if let Some(browsers) = &self.browsers {
            browsers
                .reserve_memory(
                    None,
                    (LAUNCH_RESERVE_BYTES, LAUNCH_RESERVE_BYTES),
                    crate::launch_ledger::FLOOR_BYTES,
                    tokio::time::Instant::now() + LAUNCH_ADMISSION_WAIT,
                    cancelled,
                )
                .await
        } else {
            crate::launch_ledger::LEDGER
                .reserve(
                    LAUNCH_RESERVE_BYTES,
                    launch_headroom,
                    cancelled,
                    LAUNCH_ADMISSION_WAIT,
                    LAUNCH_ADMISSION_POLL,
                )
                .await
        }
    }
}
