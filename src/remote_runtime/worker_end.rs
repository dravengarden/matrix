//! Whether the Machine confirms that a session has no worker any more.
use super::{CoreCommand, Ordering, RemoteRuntime, Shared, WorkerState};

/// The Machine answers `command_id`. A refused stop also drops the cached worker, so its
/// refusal has to be known before the command is no longer pending.
pub(super) fn note_stop_answer(shared: &Shared, session: &str, command_id: &str, accepted: bool) {
    let stops = shared.pending.lock().get(command_id).is_some_and(|sent| {
        matches!(sent, CoreCommand::StopSession { session_id, command_id }
            if session_id == session && !command_id.starts_with("reset-"))
    });
    if !stops {
        return;
    }
    let mut refused = shared.refused_stops.lock();
    if accepted {
        refused.remove(session);
    } else {
        refused.insert(session.to_owned());
    }
}

impl RemoteRuntime {
    /// Whether the Machine has said that it has no worker for this session.
    /// Before its first inventory is read, after it connects, a missing worker
    /// only means that nobody asked yet.
    #[must_use]
    pub fn reports_no_worker(&self, session_id: &str) -> bool {
        self.connected()
            && self.shared.inventory_seen.load(Ordering::Acquire)
            && !self
                .shared
                .pending_inventory
                .lock()
                .contains_key(session_id)
            && !self
                .shared
                .pending_worker_events
                .lock()
                .contains_key(session_id)
            && !self.has_worker(session_id)
    }

    /// Whether the worker has ended after [`Self::stop`]. The stop has to be accepted: the
    /// Machine starts nothing for the session after that, also not what was sent before. A
    /// placeholder of the broker says only that it knows the session, unless it is terminal.
    #[must_use]
    pub fn reports_worker_ended(&self, session: &str) -> bool {
        let shared = &self.shared;
        // First the open stops: an answer notes its refusal before it closes its stop.
        let waits = shared.pending.lock().values().any(|command| {
            matches!(command, CoreCommand::StopSession { session_id, .. } if session_id == session)
        });
        !waits
            && !shared.refused_stops.lock().contains(session)
            && self.reports_no_worker(session)
            && shared.workers.lock().get(session).is_none_or(|worker| {
                matches!(worker.state, WorkerState::Exited | WorkerState::Crashed)
            })
    }

    /// The Machine answers every stop that waits for it.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn answer_stops_for_test(&self, accepted: bool) {
        for command in self.pending_for_test() {
            let CoreCommand::StopSession {
                session_id,
                command_id,
            } = command
            else {
                continue;
            };
            let answer = super::Frame::CommandAck {
                busy: None,
                session_id,
                command_id,
                accepted,
                reason: (!accepted).then(|| "refused".to_owned()),
            };
            super::handle_frame(&self.shared, answer, &mut tokio::io::sink())
                .await
                .unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Hub, SessionOrigin};
    use crate::runtime_wire::{Frame, WorkerSnapshot};

    fn seen(epoch: &str, state: &str) -> WorkerSnapshot {
        serde_json::from_value(serde_json::json!({
            "session_id": "s", "worker_epoch": epoch, "generation": "one", "state": state,
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn a_worker_has_ended_only_when_the_machine_took_the_stop() {
        let hub = Hub::new();
        let (id, provider) = ("s".to_owned(), "codex".to_owned());
        hub.create_local_session(
            id,
            provider,
            "/".into(),
            String::new(),
            SessionOrigin::Api,
            false,
        );
        let runtime = RemoteRuntime::for_test(hub, Vec::new());
        runtime.connect_for_test();
        let welcome = async |worker: WorkerSnapshot| {
            let frame = Frame::Welcome {
                protocol: super::super::PROTOCOL_VERSION,
                controller_epoch: 1,
                workers: vec![worker],
            };
            super::super::handle_frame(&runtime.shared, frame, &mut tokio::io::sink())
                .await
                .unwrap();
            runtime.await_inventory_for_test(false);
        };
        // The broker knows the session: its worker can still connect.
        welcome(seen("broker-s", "starting")).await;
        assert!(runtime.reports_no_worker("s"));
        assert!(!runtime.reports_worker_ended("s"));

        runtime.stop("s");
        welcome(seen("broker-s", "exited")).await;
        assert!(!runtime.reports_worker_ended("s"), "nobody took the stop");
        runtime.answer_stops_for_test(false).await;
        assert!(!runtime.reports_worker_ended("s"), "the stop was refused");

        runtime.stop("s");
        assert!(!runtime.reports_worker_ended("s"));
        runtime.answer_stops_for_test(true).await;
        assert!(runtime.reports_worker_ended("s"));
    }
}
