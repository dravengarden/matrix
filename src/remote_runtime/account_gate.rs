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

#[derive(Default)]
pub(super) struct AccountGate {
    gate: parking_lot::Mutex<Option<Gate>>,
    recorder: parking_lot::Mutex<Option<Recorder>>,
    brake: parking_lot::Mutex<Option<Brake>>,
    waking: Arc<AtomicBool>,
}

impl RemoteRuntime {
    pub fn set_account_gate(&self, gate: Gate, recorder: Recorder) {
        *self.shared.account_gate.gate.lock() = Some(gate);
        *self.shared.account_gate.recorder.lock() = Some(recorder);
    }

    pub fn set_start_brake(&self, brake: Brake) {
        *self.shared.account_gate.brake.lock() = Some(brake);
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
    let brake = shared.account_gate.brake.lock().clone();
    brake.is_some_and(|brake| brake(meta, step))
}

/// `command` of `meta` is written next. [`brakes`] let it pass; a start that it
/// was allowed is used up. Callers may hold transport locks.
pub(super) fn goes(shared: &Shared, meta: &SessionMeta, command: &CoreCommand) {
    let brake = shared.account_gate.brake.lock().clone();
    if let Some(brake) = brake
        && !matches!(
            command,
            CoreCommand::Steer { .. } | CoreCommand::Prompt { .. }
        )
    {
        brake(meta, Step::Goes);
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
    guarded(shared, command.session_id()?)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider_account::ProviderAccountId;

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
