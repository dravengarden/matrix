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
    let mut answers = shared.stop_answers.lock();
    answers.insert(session.to_owned(), accepted);
}

/// What the Machine said to the last [`RemoteRuntime::stop`] of a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopAnswer {
    /// Nobody asked on this connection. An answer to an earlier one counts no more, and a
    /// runtime that replaces another one knows nothing of its stops.
    NotAsked,
    Waiting,
    Refused,
    Accepted,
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

    #[must_use]
    pub fn stop_answer(&self, session: &str) -> StopAnswer {
        let shared = &self.shared;
        // First the open stops: an answer is noted before it closes its stop.
        let waits = shared.pending.lock().values().any(|command| {
            matches!(command, CoreCommand::StopSession { session_id, .. } if session_id == session)
        });
        if waits {
            return StopAnswer::Waiting;
        }
        match shared.stop_answers.lock().get(session) {
            Some(true) => StopAnswer::Accepted,
            Some(false) => StopAnswer::Refused,
            None => StopAnswer::NotAsked,
        }
    }

    /// Whether the Machine took the stop on this connection and reports no worker. It starts
    /// nothing for the session after that, also not what was sent before. Its process can
    /// still be ending: only [`crate::provider_account::WorkerExitObservation`] proves that.
    /// A placeholder of the broker says only that it knows the session, unless it is terminal.
    #[must_use]
    pub fn reports_worker_ended(&self, session: &str) -> bool {
        self.stop_answer(session) == StopAnswer::Accepted
            && self.reports_no_worker(session)
            && self
                .shared
                .workers
                .lock()
                .get(session)
                .is_none_or(|worker| {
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

        // The Machine connects again: what it said before is no answer of this connection.
        runtime.connect_for_test();
        assert!(!runtime.reports_worker_ended("s"), "nobody asked");
        assert_eq!(runtime.stop_answer("s"), StopAnswer::NotAsked);
        runtime.stop("s");
        assert_eq!(runtime.stop_answer("s"), StopAnswer::Waiting);
        runtime.answer_stops_for_test(true).await;
        assert!(runtime.reports_worker_ended("s"));
    }
}
