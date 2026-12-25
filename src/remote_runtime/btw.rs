//! Bound to one broker connection. No declaration, recovery or replay.
use super::{CoreCommand, Ordering, RemoteRuntime, Shared, WorkerSnapshot, WorkerState, mpsc};
use crate::acp::AgentCommand;
use crate::runtime_wire::{BTW_PROTOCOL_VERSION, BtwCapabilities, BtwEventPayload};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::Arc;

const NOT_RUNNING: &str = "This session is not running now.";

/// How a side question ended, as far as its worker says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// An answer, a stop, or a failure whose reason has nothing to do with a
    /// refusal of the account.
    Settled,
    SignInRejected,
    /// Anything else. A refusal of the account may hide behind it.
    Unclear,
}

pub struct Ended {
    pub session_id: String,
    pub request_id: String,
    pub conversation_id: String,
    pub ending: Ending,
    /// The credential generation its worker was launched with.
    pub auth_generation: Option<u64>,
}

/// Hears each ending before the clients do.
pub type Listener = Arc<dyn Fn(Ended) + Send + Sync>;

/// Reads the sentences of `src/acp_btw.rs`, all the worker tells. A sentence
/// that is not known here, as of another release, is unclear. `None`: the
/// question still runs.
fn ending(event: &BtwEventPayload) -> Option<Ending> {
    match event {
        BtwEventPayload::Started
        | BtwEventPayload::Status { .. }
        | BtwEventPayload::Delta { .. } => None,
        BtwEventPayload::Cancelled => Some(Ending::Settled),
        // The CLI wrote a synthetic answer itself, also for an API error.
        BtwEventPayload::Completed { synthetic, .. } => Some(if *synthetic {
            Ending::Unclear
        } else {
            Ending::Settled
        }),
        BtwEventPayload::Error { message } => match message.as_str() {
            "This provider cannot stop a side question."
            | "The provider did not confirm the stop." => None,
            "This provider needs you to sign in again." => Some(Ending::SignInRejected),
            NOT_RUNNING
            | "Side questions do not work in this session."
            | "Too many side questions are running."
            | "The usage limit is reached. Try again later." => Some(Ending::Settled),
            _ => Some(Ending::Unclear),
        },
    }
}

#[derive(Default)]
pub(super) struct Channel(Mutex<Live>, Mutex<Option<Listener>>);
#[derive(Default)]
struct Live {
    tx: Option<mpsc::Sender<CoreCommand>>,
    pending: HashMap<String, (String, String, String)>,
}
impl Channel {
    fn ended(&self, ended: Ended) {
        let listener = self.1.lock().clone();
        if let Some(listener) = listener {
            listener(ended);
        }
    }

    pub(super) fn attach(&self) -> mpsc::Receiver<CoreCommand> {
        let (tx, rx) = mpsc::channel(64);
        *self.0.lock() = Live {
            tx: Some(tx),
            pending: HashMap::new(),
        };
        rx
    }
    pub(super) fn ack(
        &self,
        hub: &crate::core::Hub,
        session: &str,
        id: &str,
        accepted: bool,
    ) -> bool {
        let Some((owner, request, conversation)) = self.0.lock().pending.remove(id) else {
            return false;
        };
        if !accepted && owner == session {
            self.ended(Ended {
                session_id: owner,
                request_id: request.clone(),
                conversation_id: conversation.clone(),
                ending: Ending::Settled,
                auth_generation: None,
            });
            hub.btw_event(
                session,
                request,
                conversation,
                BtwEventPayload::Error {
                    message: NOT_RUNNING.into(),
                },
            );
        }
        true
    }
}
pub(super) fn available(shared: &Shared, worker: &WorkerSnapshot) -> Option<BtwCapabilities> {
    worker.btw.filter(|c| {
        c.supported
            && shared.protocol.load(Ordering::Acquire) >= BTW_PROTOCOL_VERSION
            && worker.has_connected_owner()
            && !worker.drain_requested
            && matches!(worker.state, WorkerState::Running | WorkerState::Busy)
    })
}

/// What a client may offer. The Claude Code launcher refuses the provider's
/// side-question control in an execution-bound session, although the adapter
/// still advertises it, so every question there would fail.
pub(super) fn offered(shared: &Shared, worker: &WorkerSnapshot) -> Option<BtwCapabilities> {
    let refused = worker.launch.as_ref().is_some_and(|launch| {
        launch.provider == "claude-code"
            && launch
                .execution_binding
                .as_ref()
                .is_some_and(|binding| !binding.is_colocated())
    });
    available(shared, worker).filter(|_| !refused)
}

impl RemoteRuntime {
    pub fn set_btw_listener(&self, listener: Listener) {
        *self.shared.btw.1.lock() = Some(listener);
    }

    pub(crate) fn btw(&self, session: &str, cmd: AgentCommand) -> Result<(), String> {
        let shared = &self.shared;
        let worker = self
            .worker_snapshot(session)
            .filter(|w| {
                self.connected()
                    && !shared.resetting.lock().contains(session)
                    && super::snapshot::admits_worker(shared, w)
                    && shared.hub.matches_runtime_snapshot_binding(w)
            })
            .ok_or(NOT_RUNNING)?;
        let caps =
            available(shared, &worker).ok_or("Side questions do not work in this session.")?;
        let (id, request, conversation) = match &cmd {
            AgentCommand::BtwAsk {
                command_id,
                request_id,
                conversation_id,
                history,
                ..
            } if caps.multi_turn || history.is_empty() => (
                command_id.clone(),
                request_id.clone(),
                conversation_id.clone(),
            ),
            AgentCommand::BtwCancel {
                command_id,
                request_id,
                conversation_id,
            } if caps.cancel => (
                command_id.clone(),
                request_id.clone(),
                conversation_id.clone(),
            ),
            AgentCommand::BtwDiscard {
                command_id,
                conversation_id,
            } => (command_id.clone(), String::new(), conversation_id.clone()),
            _ => return Err("Unsupported side question operation".into()),
        };
        let session_id = session.to_owned();
        let worker_epoch = worker.worker_epoch;
        let command = match cmd {
            AgentCommand::BtwAsk {
                command_id,
                request_id,
                conversation_id,
                question,
                history,
            } => CoreCommand::BtwAsk {
                session_id,
                worker_epoch,
                command_id,
                request_id,
                conversation_id,
                question,
                history,
            },
            AgentCommand::BtwCancel {
                command_id,
                request_id,
                conversation_id,
            } => CoreCommand::BtwCancel {
                session_id,
                worker_epoch,
                command_id,
                request_id,
                conversation_id,
            },
            AgentCommand::BtwDiscard {
                command_id,
                conversation_id,
            } => CoreCommand::BtwDiscard {
                session_id,
                worker_epoch,
                command_id,
                conversation_id,
            },
            _ => unreachable!("side question"),
        };
        let mut live = shared.btw.0.lock();
        if live.pending.len() >= 128 {
            return Err("Too many pending side questions".into());
        }
        live.tx
            .as_ref()
            .ok_or(NOT_RUNNING)?
            .try_send(command)
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => "This session is busy. Try again.",
                mpsc::error::TrySendError::Closed(_) => NOT_RUNNING,
            })?;
        live.pending
            .insert(id, (session.to_owned(), request, conversation));
        Ok(())
    }
}

pub(super) fn deliver(
    shared: &Shared,
    session: &str,
    epoch: &str,
    request: String,
    conversation: String,
    event: BtwEventPayload,
) {
    if super::foreign_session(shared, session) || shared.shutdown.load(Ordering::Acquire) {
        return;
    }
    let worker = shared.workers.lock().get(session).cloned();
    if worker.is_some_and(|w| {
        w.worker_epoch == epoch
            && super::snapshot::admits_worker(shared, &w)
            && shared.hub.matches_runtime_snapshot_binding(&w)
    }) {
        if let Some(ending) = ending(&event) {
            shared.btw.ended(Ended {
                session_id: session.into(),
                request_id: request.clone(),
                conversation_id: conversation.clone(),
                ending,
                auth_generation: super::native_donor::launch_generation(shared, session, None),
            });
        }
        shared.hub.btw_event(session, request, conversation, event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Hub, Outbound, SessionOrigin};

    #[tokio::test]
    async fn btw_is_not_offered_where_the_claude_launcher_refuses_it() {
        let hub = Hub::new();
        let mut worker = super::super::tests::snapshot("s");
        worker.btw = Some(BtwCapabilities {
            supported: true,
            streaming: true,
            multi_turn: true,
            cancel: true,
            promote_native: false,
        });
        let runtime = RemoteRuntime::for_test(hub, vec![worker.clone()]);
        runtime.connect_for_test();
        runtime
            .shared
            .protocol
            .store(BTW_PROTOCOL_VERSION, Ordering::Release);
        let mut offer = |provider: &str, phase: Option<&str>| {
            let launch = worker.launch.as_mut().unwrap();
            launch.provider = provider.into();
            launch.execution_binding = phase.map(|phase| {
                crate::execution_environment::ExecutionBinding::from_record(
                    serde_json::json!({"schema": 1, "phase": phase}),
                )
            });
            offered(&runtime.shared, &worker).is_some()
        };
        assert!(offer("claude-code", None));
        assert!(offer("claude-code", Some("colocated_v1")));
        assert!(!offer("claude-code", Some("bound")));
        assert!(offer("codex", Some("bound")));
    }

    #[tokio::test]
    async fn btw_requires_live_negotiated_epoch_and_never_replays() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".into(),
            "codex".into(),
            "/tmp".into(),
            "title".into(),
            SessionOrigin::Web,
            false,
        );
        let mut worker = super::super::tests::snapshot("s");
        worker.btw = Some(BtwCapabilities {
            supported: true,
            streaming: true,
            multi_turn: true,
            cancel: true,
            promote_native: false,
        });
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![worker]);
        let cmd = || AgentCommand::BtwAsk {
            command_id: "cmd".into(),
            request_id: "r".into(),
            conversation_id: "c".into(),
            question: "q".into(),
            history: vec![],
        };
        assert!(runtime.btw("s", cmd()).is_err());
        runtime.connect_for_test();
        let shared = &runtime.shared;
        let mut live = shared.btw.attach();
        shared
            .protocol
            .store(BTW_PROTOCOL_VERSION - 1, Ordering::Release);
        assert!(runtime.btw("s", cmd()).is_err());
        shared
            .protocol
            .store(BTW_PROTOCOL_VERSION, Ordering::Release);
        runtime.btw("s", cmd()).unwrap();
        assert!(
            matches!(live.try_recv(),Ok(CoreCommand::BtwAsk{worker_epoch,..}) if worker_epoch=="epoch-1")
        );
        assert!(runtime.pending_for_test().is_empty());
        let mut events = hub.subscribe();
        let send = |epoch| {
            deliver(
                shared,
                "s",
                epoch,
                "r".into(),
                "c".into(),
                BtwEventPayload::Started,
            );
        };
        send("old");
        assert!(events.try_recv().is_err());
        send("epoch-1");
        assert!(matches!(
            events.try_recv().unwrap().outbound(),
            Outbound::BtwEvent { .. }
        ));
        assert!(shared.btw.attach().try_recv().is_err());
    }
}
