//! Running turns whose Machine is connected and has no worker for them.
use std::collections::HashMap;
use std::time::Duration;

use tokio::time::Instant;

use crate::core::Hub;
use crate::runtime_router::RuntimeRouter;

/// How long a Machine is connected, and the worker absent, before the turn is
/// said to be over. A worker can come back later than its Machine.
pub(in crate::server) const ABSENCE_LIMIT: Duration = Duration::from_secs(60);

pub(in crate::server) struct AbsentWorkers {
    limit: Duration,
    /// By session: the revision of its status, and since when its worker is absent.
    since: HashMap<String, (u64, Instant)>,
}

impl AbsentWorkers {
    pub(in crate::server) fn after(limit: Duration) -> Self {
        let since = HashMap::new();
        Self { limit, since }
    }

    /// `connected`: how long the Machine has been, if it is. Returns the sessions
    /// whose turn is over now.
    pub(in crate::server) fn look(
        &mut self,
        hub: &Hub,
        router: &RuntimeRouter,
        connected: impl Fn(&str) -> Option<Duration>,
    ) -> Vec<String> {
        let mut absent = HashMap::new();
        let mut over = Vec::new();
        for session in hub.busy_sessions() {
            // One of this process has no Machine that could tell.
            if session.machine_id == "local" {
                continue;
            }
            let gone = || {
                let runtime = router.runtime(&session.machine_id);
                connected(&session.machine_id)
                    .filter(|_| runtime.is_some_and(|runtime| runtime.worker_absent(&session.id)))
            };
            let Some(age) = gone() else {
                continue;
            };
            let since = (self.since.get(&session.id))
                .filter(|(revision, _)| *revision == session.revision)
                .map_or_else(Instant::now, |(_, since)| *since);
            let still = || gone().is_some();
            if age.min(since.elapsed()) >= self.limit
                && hub.end_absent_turn(&session.id, Some(session.revision), still)
            {
                over.push(session.id);
            } else {
                absent.insert(session.id, (session.revision, since));
            }
        }
        self.since = absent;
        over
    }
}
