//! Where a named native account (Claude) meets the transport.
//!
//! Its refusals are recorded before the frame that carries them is
//! acknowledged, so a Controller that dies in between receives them again.
//! And its account's hold is read once more in front of every frame that
//! makes a worker send something: a command may have passed the account gate
//! long before a disconnected Machine, a configuration startup or an
//! unfinished sign-in lets it go.
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::Result;
use futures::future::BoxFuture;

use super::{CoreCommand, RemoteRuntime, RuntimeEvent, Shared, WorkerSnapshot, WorkerState};
use super::{native_admission, native_donor};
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

#[derive(Default)]
pub(super) struct AccountGate {
    gate: parking_lot::Mutex<Option<Gate>>,
    recorder: parking_lot::Mutex<Option<Recorder>>,
    waking: Arc<AtomicBool>,
}

impl RemoteRuntime {
    pub fn set_account_gate(&self, gate: Gate, recorder: Recorder) {
        *self.shared.account_gate.gate.lock() = Some(gate);
        *self.shared.account_gate.recorder.lock() = Some(recorder);
    }
}

/// The session `command` would make its account send for.
pub(super) fn subject(shared: &Shared, command: &CoreCommand) -> Option<SessionMeta> {
    match command {
        CoreCommand::Prompt { .. }
        | CoreCommand::Steer { .. }
        | CoreCommand::RecoverExecutionSession { .. } => {}
        CoreCommand::EnsureSession { session } if !session.adopt_only => {}
        CoreCommand::StopSession { command_id, .. } if command_id.starts_with("reset-") => {}
        _ => return None,
    }
    named_native(shared, command.session_id()?)
}

fn named_native(shared: &Shared, session: &str) -> Option<SessionMeta> {
    let meta = shared.hub.session_info(session)?.meta;
    (crate::provider_account::native_only(&meta.provider) && !meta.provider_account_id.is_default())
        .then_some(meta)
}

/// Whether the never attempted `command` of `meta` may go out. `take` when it
/// goes out next. Reads the account only: callers may hold transport locks.
pub(super) fn admits(
    shared: &Shared,
    meta: &SessionMeta,
    command: &CoreCommand,
    take: bool,
) -> bool {
    let Some(gate) = shared.account_gate.gate.lock().clone() else {
        return true;
    };
    // Steering joins a turn that already runs; it starts nothing.
    let joins = matches!(command, CoreCommand::Steer { .. });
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
    if named_native(shared, session).is_none()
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
        || named_native(shared, &worker.session_id).is_none()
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
    let recorder = shared.account_gate.recorder.lock().clone();
    let Some(stored) = recorder.and_then(|recorder| {
        recorder(Failure {
            session_id: session.to_owned(),
            ending,
            auth_generation,
        })
    }) else {
        return Ok(());
    };
    stored.await.map_err(|error| {
        anyhow::anyhow!("the account refusal of {session} is not stored yet: {error}")
    })
}
