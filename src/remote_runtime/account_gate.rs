//! Where a named native account (Claude) meets the transport.
//!
//! Its refusals are recorded before the frame that carries them is
//! acknowledged, so a Controller that dies in between receives them again.
//! And its account's hold is read once more in front of every frame that
//! makes a worker send something: a command may have passed the account gate
//! long before a disconnected Machine, a configuration startup or an
//! unfinished sign-in lets it go.
use std::marker::PhantomData;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::Result;
use futures::future::BoxFuture;

use super::{CoreCommand, RemoteRuntime, RuntimeEvent, Shared, WorkerSnapshot, WorkerState};
use super::{btw, native_admission, native_donor};
use crate::core::{SessionMeta, Status};
use crate::store::provider_accounts::portable::PortableCall;

/// What the account of a session allows now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admission {
    Open,
    /// Refused until the account changes.
    Held,
    /// Another session of the account just started; ask again after this.
    After(Duration),
}

/// Reads the account of a session. `true` takes the start it admits.
pub type Gate = Arc<dyn Fn(&SessionMeta, bool) -> Admission + Send + Sync>;

/// What a frame has to do with the start of a worker.
#[derive(Clone, Copy, Debug)]
pub enum Step<'a> {
    /// It would start one.
    Asks,
    /// It starts one now.
    Goes,
    /// The prompt with this client message id, for a worker that is not there yet.
    Prompt(Option<&'a str>),
}

/// Whether the session may not do that now, because the Controller crashes in a
/// loop. Reads no Hub and no runtime.
pub type Brake = Arc<dyn Fn(&SessionMeta, Step<'_>) -> bool + Send + Sync>;

/// How a turn or a worker of a session failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub session_id: String,
    /// The turn's stop reason (`error: ...`) or the worker's crash detail.
    pub ending: String,
    /// The credential generation its worker was launched with.
    pub auth_generation: Option<u64>,
}

/// Stores a refusal of the account. `None`: the failure is no refusal.
pub type Recorder =
    Arc<dyn Fn(Failure) -> Option<BoxFuture<'static, Result<(), String>>> + Send + Sync>;

/// Whether the turn that runs in this session may still be told to finish.
/// Reads the account only.
pub type Hint = Arc<dyn Fn(&SessionMeta) -> bool + Send + Sync>;

/// What a runtime asks about accounts. None is optional: without them there is
/// no runtime.
#[derive(Clone)]
pub struct Gates {
    pub account: Gate,
    pub recorder: Recorder,
    pub brake: Brake,
    pub hint: Hint,
    pub side_question: btw::Gate,
    pub side_question_ends: btw::Listener,
}

#[cfg(any(test, feature = "test-support"))]
impl Gates {
    /// Every account is open. Side questions still need a gate of their own.
    #[must_use]
    pub fn open_for_test() -> Self {
        Self {
            account: Arc::new(|_, _| Admission::Open),
            recorder: Arc::new(|_| None),
            brake: Arc::new(|_, _| false),
            hint: Arc::new(|_| true),
            side_question: Arc::new(|_, _, _| Err("Side questions cannot be checked now.".into())),
            side_question_ends: Arc::new(|_| {}),
        }
    }
}

pub(super) struct AccountGate {
    gates: parking_lot::Mutex<Gates>,
    waking: Arc<AtomicBool>,
}

impl AccountGate {
    pub(super) fn new(gates: Gates) -> Self {
        Self {
            gates: parking_lot::Mutex::new(gates),
            waking: Arc::default(),
        }
    }

    pub(super) fn get(&self) -> Gates {
        self.gates.lock().clone()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn change(&self, change: impl FnOnce(&mut Gates)) {
        change(&mut self.gates.lock());
    }
}

/// A command that passed its last look. The write takes it, and with it the
/// command that was looked at: another one, or the same one twice, cannot be
/// written with it. It cannot leave its thread, so nothing can wait between the
/// look and the write either.
pub(super) struct Admitted {
    command: CoreCommand,
    here: PhantomData<*const ()>,
}

impl Admitted {
    fn new(command: CoreCommand) -> Self {
        let here = PhantomData;
        Self { command, here }
    }

    pub(super) fn command(&self) -> &CoreCommand {
        &self.command
    }

    pub(super) fn into_command(self) -> CoreCommand {
        self.command
    }
}

/// What a command does with an account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Use {
    /// It makes a worker start or send. A hold stops it.
    Starts,
    /// It joins a turn that runs. A hold stops it, spacing does not.
    Joins,
    /// It has a last look of its own ([`btw::admit`], [`hint_passes`]).
    Aside,
    /// It ends something, so it always passes.
    Stops,
    Neither,
}

/// Every command, without a default: a new one has to be put here.
pub(super) fn account_use(command: &CoreCommand) -> Use {
    match command {
        CoreCommand::Prompt { .. } | CoreCommand::RecoverExecutionSession { .. } => Use::Starts,
        // Without a live worker, `adopt_only` starts none.
        CoreCommand::EnsureSession { session } if session.adopt_only => Use::Neither,
        CoreCommand::ReadmitAccountSession { session, .. } if session.adopt_only => Use::Neither,
        CoreCommand::EnsureSession { .. } | CoreCommand::ReadmitAccountSession { .. } => {
            Use::Starts
        }
        // Another worker follows.
        CoreCommand::StopSession { command_id, .. } if command_id.starts_with("reset-") => {
            Use::Starts
        }
        CoreCommand::Steer { .. } => Use::Joins,
        CoreCommand::BtwAsk { .. } | CoreCommand::WrapUpHint { .. } => Use::Aside,
        CoreCommand::StopSession { .. }
        | CoreCommand::BtwCancel { .. }
        | CoreCommand::BtwDiscard { .. }
        | CoreCommand::CancelTurn { .. }
        | CoreCommand::Cancel { .. }
        | CoreCommand::CancelSubagent { .. }
        | CoreCommand::CancelAcpTerminal { .. }
        | CoreCommand::DrainSession { .. }
        | CoreCommand::HibernateSession { .. }
        | CoreCommand::DrainCrashedWorker { .. }
        | CoreCommand::QuiesceAccountSession { .. } => Use::Stops,
        // An option waits with the launch of its session. The others belong to a
        // turn that runs, or change releases.
        CoreCommand::Permission { .. }
        | CoreCommand::SetConfigOption { .. }
        | CoreCommand::SetDesiredGeneration { .. }
        | CoreCommand::RollProvider { .. } => Use::Neither,
    }
}

impl RemoteRuntime {
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_account_gate(&self, gate: Gate, recorder: Recorder) {
        self.shared.account_gate.change(|gates| {
            gates.account = gate;
            gates.recorder = recorder;
        });
    }

    /// Whether a live process here owns the session.
    #[must_use]
    pub fn has_worker(&self, session_id: &str) -> bool {
        has_worker(&self.shared, session_id)
    }
}

fn has_worker(shared: &Shared, session: &str) -> bool {
    shared.workers.lock().get(session).is_some_and(|worker| {
        worker.has_connected_owner()
            && !matches!(worker.state, WorkerState::Exited | WorkerState::Crashed)
    })
}

/// Whether `command` would start a worker while that is not allowed. It stays
/// pending, and the heartbeat asks again. Do not hold transport locks.
pub(super) fn brakes(shared: &Shared, meta: &SessionMeta, command: &CoreCommand) -> bool {
    let step = match command {
        CoreCommand::Steer { .. } => return false,
        // They replace the worker that is there.
        CoreCommand::StopSession { .. } | CoreCommand::RecoverExecutionSession { .. } => Step::Asks,
        _ if has_worker(shared, &meta.id) => return false,
        CoreCommand::Prompt { cmid, .. } => Step::Prompt(cmid.as_deref()),
        _ => Step::Asks,
    };
    (shared.account_gate.get().brake)(meta, step)
}

/// `command` of `meta` is written next. [`brakes`] let it pass; a start that it
/// was allowed is used up. Callers may hold transport locks.
fn goes(shared: &Shared, meta: &SessionMeta, command: &CoreCommand) {
    if !matches!(
        command,
        CoreCommand::Steer { .. } | CoreCommand::Prompt { .. }
    ) {
        (shared.account_gate.get().brake)(meta, Step::Goes);
    }
}

/// The session `command` would make its account send for.
pub(super) fn subject(shared: &Shared, command: &CoreCommand) -> Option<SessionMeta> {
    match account_use(command) {
        Use::Starts | Use::Joins => guarded(shared, command.session_id()?),
        Use::Aside | Use::Stops | Use::Neither => None,
    }
}

/// The session, if its account has rules for the last step.
fn guarded(shared: &Shared, session: &str) -> Option<SessionMeta> {
    let meta = shared.hub.session_info(session)?.meta;
    let default = meta.provider_account_id.is_default();
    let older = crate::provider_account::native_only(&meta.provider) && !default;
    let table = crate::account_protection::of(&meta.provider, default);
    let table = table.held_by_refusals() || table.spaces_sessions();
    crate::account_protection::covers("last_look", &meta.provider, older, table).then_some(meta)
}

/// Whether the never attempted `command` of `meta` may go out. `take` when it
/// goes out next. Reads the account only: callers may hold transport locks.
pub(super) fn admits(
    shared: &Shared,
    meta: &SessionMeta,
    command: &CoreCommand,
    take: bool,
) -> bool {
    let gate = shared.account_gate.get().account;
    let joins = account_use(command) == Use::Joins;
    match gate(meta, take && !joins) {
        Admission::Open => true,
        Admission::Held => false,
        Admission::After(_) if joins => true,
        Admission::After(wait) => {
            wake_after(shared, wait);
            false
        }
    }
}

/// The last look at a queued `command`, under the transport locks. `subject` was
/// read before them. An `attempted` one may already be with the worker and is
/// only settled, never withheld. `None`: it stays.
pub(super) fn look(
    shared: &Shared,
    subject: Option<&SessionMeta>,
    command: CoreCommand,
    attempted: bool,
) -> Option<Admitted> {
    if account_use(&command) == Use::Aside {
        return None;
    }
    if let Some(meta) = subject.filter(|_| !attempted) {
        if !admits(shared, meta, &command, true) {
            return None;
        }
        goes(shared, meta, &command);
    }
    Some(Admitted::new(command))
}

/// The same for a side question, which [`btw::admit`] looks at.
pub(super) fn look_aside(
    shared: &Shared,
    command: CoreCommand,
    ids: (&str, &str, &str),
) -> Result<Admitted, String> {
    let (session, request, conversation) = ids;
    (shared.account_gate.get().side_question)(session, request, conversation)?;
    Ok(Admitted::new(command))
}

/// Whether the turn of `session` may be told to finish now. A hint that is
/// refused is dropped, never sent later.
pub(super) fn hint_passes(shared: &Shared, session: &str) -> bool {
    let info = shared.hub.session_info(session);
    info.is_some_and(|info| (shared.account_gate.get().hint)(&info.meta))
}

/// The heartbeat retries held commands; a start that waits its turn should
/// not wait for that as well.
fn wake_after(shared: &Shared, wait: Duration) {
    let waking = Arc::clone(&shared.account_gate.waking);
    if waking.swap(true, Ordering::AcqRel) {
        return;
    }
    let notify = shared.notify.clone();
    tokio::spawn(async move {
        tokio::time::sleep(wait).await;
        waking.store(false, Ordering::Release);
        let _ = notify.send(());
    });
}

/// Store the refusal in an event of an admitted worker before the event is
/// projected or acknowledged. A failure leaves both to a replay.
pub(super) async fn record_event(
    shared: &Shared,
    session: &str,
    worker_epoch: &str,
    event: &RuntimeEvent,
) -> Result<()> {
    let ending = match event {
        RuntimeEvent::TurnEnded { stop_reason, .. } if stop_reason.starts_with("error: ") => {
            stop_reason.clone()
        }
        RuntimeEvent::Status {
            state: WorkerState::Crashed | WorkerState::Exited,
            detail: Some(detail),
        } => detail.clone(),
        _ => return Ok(()),
    };
    if guarded(shared, session).is_none()
        || native_admission::event(
            shared,
            session,
            worker_epoch,
            PortableCall::EventObservation,
            || {},
        )
        .await
            != native_admission::EventAdmission::Admitted
    {
        return Ok(());
    }
    let generation = native_donor::launch_generation(shared, session, None);
    record(shared, session, ending, generation).await
}

/// The same for a worker that is first seen after it crashed. Snapshots are
/// not acknowledged, so an unrecorded one must not be projected: the session
/// then does not count as crashed, and the next snapshot is examined again.
pub(super) async fn record_snapshot(shared: &Shared, worker: &WorkerSnapshot) -> Result<()> {
    let (WorkerState::Crashed, Some(detail)) = (worker.state, &worker.exit_detail) else {
        return Ok(());
    };
    let known = shared.hub.status(&worker.session_id) == Some(Status::Crashed);
    if known
        || guarded(shared, &worker.session_id).is_none()
        || !shared.hub.matches_runtime_snapshot_binding(worker)
    {
        return Ok(());
    }
    let generation =
        native_donor::launch_generation(shared, &worker.session_id, worker.launch.as_ref());
    record(shared, &worker.session_id, detail.clone(), generation).await
}

async fn record(
    shared: &Shared,
    session: &str,
    ending: String,
    auth_generation: Option<u64>,
) -> Result<()> {
    let failure = Failure {
        session_id: session.to_owned(),
        ending,
        auth_generation,
    };
    let Some(stored) = (shared.account_gate.get().recorder)(failure) else {
        return Ok(());
    };
    stored.await.map_err(|error| {
        anyhow::anyhow!("the account refusal of {session} is not stored yet: {error}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider_account::ProviderAccountId;

    /// Neither `Send` nor `Clone`: a write takes the look of its own command, once,
    /// and nothing waits between them. If one were implemented, both functions of
    /// that name would apply and this would not compile.
    #[test]
    fn a_look_is_used_once_and_at_once() {
        trait NotSend<A> {
            fn once() {}
        }
        impl<T> NotSend<()> for T {}
        impl<T: Send> NotSend<u8> for T {}
        trait NotClone<A> {
            fn at_once() {}
        }
        impl<T> NotClone<()> for T {}
        impl<T: Clone> NotClone<u8> for T {}
        <Admitted as NotSend<_>>::once();
        <Admitted as NotClone<_>>::at_once();
    }

    #[tokio::test]
    async fn no_command_is_written_without_a_look() {
        let stop = |command_id: &str| CoreCommand::StopSession {
            session_id: "s".into(),
            command_id: command_id.into(),
        };
        let mut wire = Vec::new();
        let command = stop("stop");
        let frame = super::super::Frame::CoreCommand { command };
        let refused = super::super::write_broker_frame(&mut wire, &frame).await;
        assert!(refused.is_err() && wire.is_empty());
        // The first frame of each connection is a command that uses no account.
        let command = CoreCommand::SetDesiredGeneration {
            generation: "1".into(),
            worker_command: None,
        };
        let frame = super::super::Frame::CoreCommand { command };
        let first = super::super::write_broker_frame(&mut wire, &frame).await;
        assert!(first.is_ok() && !wire.is_empty());
        wire.clear();

        let runtime = RemoteRuntime::for_test(crate::core::Hub::new(), Vec::new());
        let ask = CoreCommand::BtwAsk {
            session_id: "s".into(),
            command_id: "ask".into(),
            worker_epoch: "epoch".into(),
            request_id: "request".into(),
            conversation_id: "conversation".into(),
            question: "why".into(),
            history: Vec::new(),
        };
        let look = |command| look(&runtime.shared, None, command, false);
        assert!(look(ask).is_none(), "the queue sends no side question");
        let admitted = look(stop("stop")).unwrap();
        let written = super::super::write_command(&mut wire, admitted);
        written.await.unwrap();
        assert!(!wire.is_empty());
        assert_eq!(account_use(&stop("stop")), Use::Stops);
        assert_eq!(account_use(&stop("reset-1")), Use::Starts);
    }

    /// The options of a worker that is not there wait with its launch, rather
    /// than reaching the Machine alone.
    #[tokio::test]
    async fn options_wait_with_the_launch_of_a_held_account() {
        let hub = crate::core::Hub::new();
        let account = ProviderAccountId::try_from(uuid::Uuid::new_v4().to_string()).unwrap();
        hub.create_session(crate::core::SessionRegistration {
            id: "waiting".into(),
            provider: "claude-code".into(),
            provider_version: "1".into(),
            provider_generation_digest: "sha256:provider".into(),
            provider_account_id: account,
            provider_auth_generation: Some(1),
            provider_behavior: None,
            machine_id: "hawk".into(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: None,
            cwd: "/tmp".into(),
            title: "test".into(),
            origin: crate::model::SessionOrigin::Web,
            system: false,
            owner_user_id: Some("owner".into()),
            owner_username: None,
        });
        let session: crate::runtime_wire::StartSession =
            serde_json::from_value(serde_json::json!({
                "session_id": "waiting", "provider": "claude-code", "cwd": "/tmp",
                "agent_session_id": null, "system": false, "generation": "gen-1",
            }))
            .unwrap();
        let launch = CoreCommand::EnsureSession { session };
        let option = CoreCommand::SetConfigOption {
            session_id: "waiting".into(),
            command_id: "option".into(),
            config_id: "effort".into(),
            value: "high".into(),
        };
        for (admission, goes) in [(Admission::Held, false), (Admission::Open, true)] {
            let runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());
            let gate: Gate = Arc::new(move |_, _| admission);
            runtime.set_account_gate(gate, Arc::new(|_| None));
            let mut unlaunched = std::collections::HashSet::new();
            // One pass over the pending commands, the launch first.
            for (key, command) in [("ensure:waiting", &launch), ("option", &option)] {
                let shared = &runtime.shared;
                let admitted =
                    super::super::account_admits(shared, key, 1, command, &mut unlaunched);
                assert_eq!(admitted.await.unwrap(), goes, "{key} {admission:?}");
            }
        }
    }
}
