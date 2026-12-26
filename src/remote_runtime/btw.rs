//! Bound to one broker connection. No declaration, recovery or replay.
use super::native_admission::SendOutcome;
use super::{CoreCommand, Ordering, RemoteRuntime, Shared, WorkerSnapshot, WorkerState, mpsc};
use crate::acp::AgentCommand;
use crate::runtime_wire::{BTW_PROTOCOL_VERSION, BtwCapabilities, BtwEventPayload};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::Arc;

const UNSUPPORTED: &str = "Side questions do not work in this session.";
const NOT_RUNNING: &str = "This session is not running now.";
const STOP_UNCONFIRMED: &str = "The provider did not confirm the stop.";
const CONNECTION_LOST: &str =
    "This side question was not sent, because the connection to the Machine was lost.";
const UNCERTAIN: &str = "It is uncertain whether this side question was sent, because the \
     connection to the Machine was lost. It is not sent again.";
const NOT_ADMITTED: &str = "Side questions cannot be checked now.";
const NO_ACCOUNT: &str =
    "This side question was not sent, because the account of this session cannot be used now.";

/// How a side question ended, as far as its worker says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// An answer, a stop, or a question that was never sent.
    Settled,
    /// An error whose reason has nothing to do with a refusal of the account.
    Failed,
    /// The worker accepted that a person cleared the conversation. It says no
    /// more about it, unless the stop fails. `request_id` is the command.
    Cleared,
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

/// Whether the question (session, request, conversation) may still go out.
/// Asked right before the write: it may have waited for the connection.
pub type Gate = Arc<dyn Fn(&str, &str, &str) -> Result<(), String> + Send + Sync>;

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
            "This provider cannot stop a side question." | STOP_UNCONFIRMED => None,
            "This provider needs you to sign in again." => Some(Ending::SignInRejected),
            NOT_RUNNING
            | UNSUPPORTED
            | "Too many side questions are running."
            | "The usage limit is reached. Try again later." => Some(Ending::Failed),
            _ => Some(Ending::Unclear),
        },
    }
}

#[derive(Default)]
pub(super) struct Channel {
    live: Mutex<Live>,
    listener: Mutex<Option<Listener>>,
    gate: Mutex<Option<Gate>>,
}
#[derive(Default)]
struct Live {
    tx: Option<mpsc::Sender<CoreCommand>>,
    /// Commands the Machine has not answered, by their ID.
    pending: HashMap<String, Pending>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Ask,
    /// This one waits to be written no longer.
    Written,
    Cancel,
    Discard,
}

struct Pending {
    kind: Kind,
    session: String,
    request: String,
    conversation: String,
}

impl Channel {
    fn ended(&self, ended: Ended) {
        let listener = self.listener.lock().clone();
        if let Some(listener) = listener {
            listener(ended);
        }
    }

    /// The question of `asked` never reached the Machine.
    fn unsent(&self, hub: &crate::core::Hub, asked: Pending, message: String) {
        self.ended(Ended {
            session_id: asked.session.clone(),
            request_id: asked.request.clone(),
            conversation_id: asked.conversation.clone(),
            ending: Ending::Settled,
            auth_generation: None,
        });
        hub.btw_event(
            &asked.session,
            asked.request,
            asked.conversation,
            BtwEventPayload::Error { message },
        );
    }

    fn attach(&self) -> mpsc::Receiver<CoreCommand> {
        let (tx, rx) = mpsc::channel(64);
        *self.live.lock() = Live {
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
        let Some(command) = self.live.lock().pending.remove(id) else {
            return false;
        };
        if command.session != session {
            return true;
        }
        match (command.kind, accepted) {
            (Kind::Ask | Kind::Written, false) => self.unsent(hub, command, NOT_RUNNING.into()),
            (Kind::Discard, true) => self.ended(Ended {
                session_id: command.session,
                request_id: id.to_owned(),
                conversation_id: command.conversation,
                ending: Ending::Cleared,
                auth_generation: None,
            }),
            // The question may still run.
            (Kind::Cancel | Kind::Discard, false) => hub.btw_event(
                session,
                command.request,
                command.conversation,
                BtwEventPayload::Error {
                    message: STOP_UNCONFIRMED.into(),
                },
            ),
            (Kind::Ask | Kind::Written | Kind::Cancel, true) => {}
        }
        true
    }
}

/// The side questions of one connection. What it did not write when it ends is
/// dropped, and the person hears so: another connection never sends it. What it
/// wrote, or failed to write, without an answer may still run and keeps its
/// turn; the person hears that this is uncertain.
pub(super) struct Attached {
    shared: Arc<Shared>,
    commands: mpsc::Receiver<CoreCommand>,
}

impl Attached {
    pub(super) fn new(shared: &Arc<Shared>) -> Self {
        Self {
            shared: Arc::clone(shared),
            commands: shared.btw.attach(),
        }
    }

    pub(super) async fn next(&mut self) -> Option<CoreCommand> {
        self.commands.recv().await
    }
}

impl Drop for Attached {
    fn drop(&mut self) {
        let channel = &self.shared.btw;
        let live = std::mem::take(&mut *channel.live.lock());
        for command in live.pending.into_values() {
            let hub = &self.shared.hub;
            match command.kind {
                Kind::Ask => channel.unsent(hub, command, CONNECTION_LOST.into()),
                Kind::Written => hub.btw_event(
                    &command.session,
                    command.request,
                    command.conversation,
                    BtwEventPayload::Error {
                        message: UNCERTAIN.into(),
                    },
                ),
                Kind::Cancel | Kind::Discard => {}
            }
        }
    }
}

/// Write `command`. A question goes as every other command does, only while its
/// account may be used; one that does not go is dropped, and the person hears so.
pub(super) async fn write<W: tokio::io::AsyncWrite + Unpin + Send>(
    shared: &Shared,
    writer: &mut W,
    command: CoreCommand,
) -> anyhow::Result<()> {
    let CoreCommand::BtwAsk { command_id, .. } = &command else {
        return super::write_broker_frame(writer, &super::Frame::CoreCommand { command }).await;
    };
    let id = command_id.clone();
    if !admit(shared, &command) {
        return Ok(());
    }
    if super::native_admission::send(shared, writer, None, command).await? != SendOutcome::Sent {
        refuse(shared, &id, NO_ACCOUNT.into());
    }
    Ok(())
}

/// The question `id` is not written.
fn refuse(shared: &Shared, id: &str, message: String) {
    let asked = shared.btw.live.lock().pending.remove(id);
    if let Some(asked) = asked {
        shared.btw.unsent(&shared.hub, asked, message);
    }
}

/// The last look at a question before it is written. One whose worker or
/// account changed while it waited is dropped, and the person hears so.
fn admit(shared: &Shared, command: &CoreCommand) -> bool {
    let CoreCommand::BtwAsk {
        session_id,
        worker_epoch,
        command_id,
        request_id,
        conversation_id,
        ..
    } = command
    else {
        return true;
    };
    let gate = shared.btw.gate.lock().clone();
    let admitted = live_worker(shared, session_id)
        .filter(|worker| worker.worker_epoch == *worker_epoch)
        .ok_or_else(|| NOT_RUNNING.to_owned())
        .and_then(|worker| {
            offered(shared, &worker).ok_or(UNSUPPORTED)?;
            let gate = gate.ok_or(NOT_ADMITTED)?;
            gate(session_id, request_id, conversation_id)
        });
    if let Err(message) = admitted {
        refuse(shared, command_id, message);
        return false;
    }
    shared.btw.live.lock().pending.contains_key(command_id)
}

/// [`admit`] with nothing between it and the write.
pub(super) fn goes(shared: &Shared, command: &CoreCommand) -> bool {
    if !admit(shared, command) {
        return false;
    }
    if let CoreCommand::BtwAsk { command_id, .. } = command
        && let Some(asked) = shared.btw.live.lock().pending.get_mut(command_id)
    {
        asked.kind = Kind::Written;
    }
    true
}

fn live_worker(shared: &Shared, session: &str) -> Option<WorkerSnapshot> {
    let worker = shared.workers.lock().get(session).cloned();
    worker.filter(|worker| {
        shared.connected.load(Ordering::Acquire)
            && !shared.resetting.lock().contains(session)
            && super::snapshot::admits_worker(shared, worker)
            && shared.hub.matches_runtime_snapshot_binding(worker)
    })
}

/// Sending always requires a usable capability, including at write time.
fn offered(shared: &Shared, worker: &WorkerSnapshot) -> Option<BtwCapabilities> {
    projected(shared, worker).filter(|caps| caps.supported)
}

/// Only a live, negotiated feature gets an entry. The Claude launcher refuses
/// side questions with remote execution, so show that entry disabled.
pub(super) fn projected(shared: &Shared, worker: &WorkerSnapshot) -> Option<BtwCapabilities> {
    let refused = worker.launch.as_ref().is_some_and(|launch| {
        launch.provider == "claude-code"
            && launch
                .execution_binding
                .as_ref()
                .is_some_and(|binding| !binding.is_colocated())
    });
    worker
        .btw
        .filter(|c| {
            c.supported
                && shared.protocol.load(Ordering::Acquire) >= BTW_PROTOCOL_VERSION
                && worker.has_connected_owner()
                && !worker.drain_requested
                && matches!(worker.state, WorkerState::Running | WorkerState::Busy)
        })
        .map(|caps| BtwCapabilities {
            supported: !refused,
            ..caps
        })
}

impl RemoteRuntime {
    pub fn set_btw_controls(&self, gate: Gate, listener: Listener) {
        *self.shared.btw.gate.lock() = Some(gate);
        *self.shared.btw.listener.lock() = Some(listener);
    }

    pub(crate) fn btw(&self, session: &str, cmd: AgentCommand) -> Result<(), String> {
        let shared = &self.shared;
        let worker = live_worker(shared, session).ok_or(NOT_RUNNING)?;
        let caps = offered(shared, &worker).ok_or(UNSUPPORTED)?;
        let (kind, id, request, conversation) = match &cmd {
            AgentCommand::BtwAsk {
                command_id,
                request_id,
                conversation_id,
                history,
                ..
            } if caps.multi_turn || history.is_empty() => (
                Kind::Ask,
                command_id.clone(),
                request_id.clone(),
                conversation_id.clone(),
            ),
            AgentCommand::BtwCancel {
                command_id,
                request_id,
                conversation_id,
            } if caps.cancel => (
                Kind::Cancel,
                command_id.clone(),
                request_id.clone(),
                conversation_id.clone(),
            ),
            AgentCommand::BtwDiscard {
                command_id,
                conversation_id,
            } => (
                Kind::Discard,
                command_id.clone(),
                String::new(),
                conversation_id.clone(),
            ),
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
        let mut live = shared.btw.live.lock();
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
        let pending = Pending {
            kind,
            session: session.to_owned(),
            request,
            conversation,
        };
        live.pending.insert(id, pending);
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

    fn bound_claude() -> Arc<RemoteRuntime> {
        let hub = Hub::new();
        let mut worker = super::super::tests::snapshot("s");
        let binding = crate::execution_environment::fixture();
        let target = binding.decode().unwrap();
        hub.pin_test_runtime(&format!("claude-code={}", target.runtime.machine_id));
        let mut behavior = crate::provider_behavior::legacy_behavior("claude-code");
        let execution = serde_json::json!({
            "interface": "jsonrpc_v1",
            "executor_digests": [target.environment.executor_digest],
        });
        behavior.execution = Some(serde_json::from_value(execution).unwrap());
        let launch = worker.launch.as_mut().unwrap();
        launch.provider = "claude-code".into();
        launch.cwd = target.runtime.cwd;
        launch.provider_version = "1.0.0".into();
        launch.provider_generation_digest = format!("sha256:{}", "a".repeat(64));
        launch.provider_behavior = Some(behavior);
        launch.execution_binding = Some(binding.clone());
        hub.create_session(crate::core::SessionRegistration {
            id: "s".into(),
            provider: launch.provider.clone(),
            provider_version: launch.provider_version.clone(),
            provider_generation_digest: launch.provider_generation_digest.clone(),
            provider_account_id: crate::provider_account::ProviderAccountId::default(),
            provider_auth_generation: None,
            provider_behavior: launch.provider_behavior.clone(),
            machine_id: target.runtime.machine_id,
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: Some(binding),
            cwd: launch.cwd.clone(),
            title: "session".into(),
            origin: SessionOrigin::Web,
            system: false,
            owner_user_id: None,
            owner_username: None,
        });
        worker.btw = Some(BtwCapabilities {
            supported: true,
            streaming: true,
            multi_turn: true,
            cancel: true,
            promote_native: false,
        });
        hub.set_current_turn_support("s", false, worker.btw);
        let runtime = RemoteRuntime::for_test(hub, vec![worker]);
        runtime.connect_for_test();
        runtime
            .shared
            .protocol
            .store(BTW_PROTOCOL_VERSION, Ordering::Release);
        assert!(live_worker(&runtime.shared, "s").is_some());
        runtime
    }

    #[tokio::test]
    async fn btw_bound_claude_refuses_a_waiting_write() {
        let runtime = bound_claude();
        let shared = &runtime.shared;
        runtime.set_btw_controls(Arc::new(|_, _, _| Ok(())), Arc::new(|_| {}));
        let mut events = shared.hub.subscribe();
        shared.btw.live.lock().pending.insert(
            "cmd".into(),
            Pending {
                kind: Kind::Ask,
                session: "s".into(),
                request: "r".into(),
                conversation: "c".into(),
            },
        );
        let queued = CoreCommand::BtwAsk {
            session_id: "s".into(),
            worker_epoch: "epoch-1".into(),
            command_id: "cmd".into(),
            request_id: "r".into(),
            conversation_id: "c".into(),
            question: "why?".into(),
            history: vec![],
        };
        assert!(!goes(shared, &queued));
        assert!(matches!(
            events.try_recv().unwrap().outbound(),
            Outbound::BtwEvent { event: BtwEventPayload::Error { message }, .. }
                if message == "Side questions do not work in this session."
        ));
    }

    #[tokio::test]
    async fn btw_no_entry_without_a_live_negotiated_feature() {
        let runtime = bound_claude();
        let shared = &runtime.shared;
        let mut worker = live_worker(shared, "s").unwrap();
        assert!(projected(shared, &worker).is_some_and(|caps| !caps.supported));
        worker.drain_requested = true;
        assert!(projected(shared, &worker).is_none());
        worker.drain_requested = false;
        worker.btw.as_mut().unwrap().supported = false;
        assert!(projected(shared, &worker).is_none());
        worker.btw = None;
        assert!(projected(shared, &worker).is_none());
    }

    #[tokio::test]
    async fn btw_bound_claude_global_refresh() {
        let runtime = bound_claude();
        runtime.refresh_wrap_up_steering();
        let info = runtime.shared.hub.session_info("s").unwrap();
        assert!(info.meta.btw.is_some_and(|caps| !caps.supported));
    }

    #[tokio::test]
    async fn btw_bound_claude_session_refresh() {
        let runtime = bound_claude();
        runtime
            .shared
            .workers
            .lock()
            .get_mut("s")
            .unwrap()
            .wrap_up_steering = true;
        runtime.refresh_session_wrap_up_steering("s");
        let info = runtime.shared.hub.session_info("s").unwrap();
        assert!(info.meta.btw.is_some_and(|caps| !caps.supported));
    }

    #[tokio::test]
    async fn btw_bound_claude_capability_event() {
        let runtime = bound_claude();
        let mut worker = live_worker(&runtime.shared, "s").unwrap();
        runtime
            .shared
            .apply_wrap_up_capability_update("s", &serde_json::json!({}), &mut worker);
        let info = runtime.shared.hub.session_info("s").unwrap();
        assert!(info.meta.btw.is_some_and(|caps| !caps.supported));
    }

    #[tokio::test]
    async fn btw_bound_claude_refuses_before_dispatch() {
        let runtime = bound_claude();
        let mut wire = runtime.shared.btw.attach();
        let result = runtime.btw(
            "s",
            AgentCommand::BtwAsk {
                command_id: "cmd".into(),
                request_id: "r".into(),
                conversation_id: "c".into(),
                question: "why?".into(),
                history: vec![],
            },
        );
        assert!(wire.try_recv().is_err());
        assert_eq!(
            result.unwrap_err(),
            "Side questions do not work in this session."
        );
    }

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

    #[tokio::test]
    async fn a_waiting_question_goes_to_the_worker_it_was_asked_of_or_nowhere() {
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
        runtime.connect_for_test();
        let shared = &runtime.shared;
        (shared.protocol).store(BTW_PROTOCOL_VERSION, Ordering::Release);
        let endings = Arc::new(Mutex::new(Vec::new()));
        let heard = Arc::clone(&endings);
        let listener: Listener = Arc::new(move |ended| heard.lock().push(ended.ending));
        let mut events = hub.subscribe();
        let mut told = move || match events.try_recv().ok()?.outbound() {
            Outbound::BtwEvent {
                event: BtwEventPayload::Error { message },
                ..
            } => Some(message.clone()),
            _ => None,
        };
        let ask = |id: &str| {
            let ask = AgentCommand::BtwAsk {
                command_id: id.into(),
                request_id: id.into(),
                conversation_id: "c".into(),
                question: "q".into(),
                history: vec![],
            };
            runtime.btw("s", ask).unwrap();
        };
        let mut btw = Attached::new(&runtime.shared);
        // Nothing goes out unchecked.
        ask("0");
        assert!(!goes(shared, &btw.next().await.unwrap()));
        assert_eq!(told().as_deref(), Some(NOT_ADMITTED));
        runtime.set_btw_controls(Arc::new(|_, _, _| Ok(())), listener);
        ask("1");
        assert!(goes(shared, &btw.next().await.unwrap()));
        assert!(told().is_none() && endings.lock().is_empty());
        ask("2");
        (shared.workers.lock().get_mut("s").unwrap()).worker_epoch = "epoch-2".into();
        assert!(!goes(shared, &btw.next().await.unwrap()));
        assert_eq!(told().as_deref(), Some(NOT_RUNNING));
        // The connection ends: only what was not written is over.
        ask("3");
        drop(btw);
        let mut last = [told().unwrap(), told().unwrap()];
        last.sort_unstable();
        assert_eq!(last, [UNCERTAIN, CONNECTION_LOST]);
        assert!(told().is_none());
        assert_eq!(*endings.lock(), [Ending::Settled; 2]);
        assert!(shared.btw.attach().try_recv().is_err());
    }
}
