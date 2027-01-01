//! Which silent workers the broker isolates, and which it waits for.
use super::*;

/// How long a silent worker with a known reason for its silence is kept.
///
/// Bytes still queued on the broker side prove the worker kept writing and the
/// broker fell behind. A worker whose own cgroup is stalled on memory is alive
/// but held in the kernel's `MemoryHigh` reclaim, usually because another
/// session filled the shared slice. Stopping either loses a healthy turn and
/// repairs nothing, so wait this much longer before giving up.
pub(super) const DEFERRED_ISOLATION_LIMIT: Duration = Duration::from_secs(300);

/// Outcome of one heartbeat sweep.
#[derive(Default)]
pub(super) struct StaleWorkers {
    pub(super) isolated: Vec<(String, WorkerPeer, String)>,
    pub(super) lagging: Vec<(String, u64, Duration)>,
    pub(super) throttled: Vec<(String, Duration)>,
}

impl StaleWorkers {
    pub(super) fn log_deferred(&self) {
        for (session_id, unread_bytes, silent) in &self.lagging {
            tracing::warn!(
                session = %session_id,
                unread_bytes,
                silent_seconds = silent.as_secs(),
                "Machine broker has not consumed queued worker output; deferring heartbeat isolation"
            );
        }
        for (session_id, silent) in &self.throttled {
            tracing::warn!(
                session = %session_id,
                silent_seconds = silent.as_secs(),
                "worker is stalled on memory reclaim; deferring heartbeat isolation"
            );
        }
    }
}

impl Broker {
    pub(super) fn take_stale_workers(
        &self,
        timeout: Duration,
        deferred_limit: Duration,
    ) -> StaleWorkers {
        let now = Instant::now();
        let mut workers = self.workers.lock();
        let mut sweep = StaleWorkers::default();
        let mut stale = Vec::new();
        for (session_id, worker) in workers.iter() {
            let silent = self.pauses.limit(now.duration_since(worker.last_seen));
            if silent < timeout {
                continue;
            }
            let measured = worker
                .receive_probe
                .as_deref()
                .and_then(|probe| rustix::io::ioctl_fionread(probe).ok());
            let unread = measured.unwrap_or(0);
            let throttled = unread == 0
                && silent < deferred_limit
                && worker
                    .liveness
                    .as_ref()
                    .is_some_and(|observed| observed.memory_stalled());
            if throttled {
                if let Some(observed) = &worker.liveness {
                    observed.deferred(0, silent);
                }
                sweep.throttled.push((session_id.clone(), silent));
                continue;
            }
            let detail = if unread == 0 {
                format!(
                    "worker heartbeat timed out after {}s; Machine broker stopped the worker",
                    silent.as_secs()
                )
            } else if silent < deferred_limit {
                if let Some(observed) = &worker.liveness {
                    observed.deferred(unread, silent);
                }
                sweep.lagging.push((session_id.clone(), unread, silent));
                continue;
            } else {
                format!(
                    "Machine broker read timed out after {}s with {unread} bytes of worker output queued; stopped the worker",
                    silent.as_secs()
                )
            };
            if let Some(observed) = &worker.liveness {
                observed.isolated(&detail, measured);
            }
            stale.push((session_id.clone(), detail));
        }
        for (session_id, detail) in stale {
            if let Some(worker) = workers.remove(&session_id) {
                self.read_stops.cancel(&session_id);
                sweep.isolated.push((session_id, worker, detail));
            }
        }
        sweep
    }
}
