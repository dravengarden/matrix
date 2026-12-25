//! Explicit maintenance and safe on-demand recovery of execution lifetimes. Native history
//! is retained. The durable intent is not a runnable binding on any reader.

use super::super::*;
use crate::execution_environment::{BindingV1, ExecutionBinding, RecoveryV1};
use crate::local_operator::Grant;
use crate::machine_protocol::execution::{Action, Request, Response};
use axum::extract::{Extension, Path, State};
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;

/// A bounded optimization, never durable authority. A host reboot changes
/// the enrolled target connection; a changed binding cannot reuse a cache hit.
#[derive(Default)]
pub struct Readiness {
    entries:
        parking_lot::Mutex<HashMap<String, (BindingV1, crate::machine_control::ConnectionToken)>>,
}

impl Readiness {
    pub fn ready(&self, control: &MachineControl, session: &str, binding: &BindingV1) -> bool {
        self.entries
            .lock()
            .get(session)
            .is_some_and(|(cached, connection)| cached == binding && control.is_current(connection))
    }

    fn remember(
        &self,
        control: &MachineControl,
        session: &str,
        binding: &BindingV1,
        connection: crate::machine_control::ConnectionToken,
    ) {
        if !control.is_current(&connection) {
            return;
        }
        let mut entries = self.entries.lock();
        // Eviction only costs another Describe, never permits a replacement.
        if entries.len() >= 512
            && !entries.contains_key(session)
            && let Some(old) = entries.keys().next().cloned()
        {
            entries.remove(&old);
        }
        entries.insert(session.into(), (binding.clone(), connection));
    }

    pub fn forget(&self, session: &str, binding: &BindingV1) {
        let mut entries = self.entries.lock();
        if entries
            .get(session)
            .is_some_and(|(cached, _)| cached == binding)
        {
            entries.remove(session);
        }
    }
}

/// Lifetimes (`session/incarnation`) whose active turn was already ended.
#[derive(Default)]
pub struct LostTurns {
    ended: parking_lot::Mutex<std::collections::HashSet<String>>,
}

impl LostTurns {
    fn key(session: &str, binding: &BindingV1) -> String {
        format!("{session}/{}", binding.environment.incarnation)
    }

    /// True only for the first report of this lifetime.
    fn claim(&self, session: &str, binding: &BindingV1) -> bool {
        let mut ended = self.ended.lock();
        // Forgetting only allows one more cancel of the same lost lifetime's
        // turn, which is idempotent; a newer turn needs a new binding first.
        if ended.len() >= 4096 {
            ended.clear();
        }
        ended.insert(Self::key(session, binding))
    }

    fn release(&self, session: &str, binding: &BindingV1) {
        self.ended.lock().remove(&Self::key(session, binding));
    }
}

/// The session still runs a turn on exactly this binding.
fn busy_on(state: &AppState, session: &str, runtime_machine: &str, binding: &BindingV1) -> bool {
    state.hub.session_info(session).is_some_and(|info| {
        info.meta.status == Status::Busy
            && info.meta.machine_id == runtime_machine
            && info
                .meta
                .execution_binding
                .as_ref()
                .and_then(|record| record.for_runtime(runtime_machine, &info.meta.cwd).ok())
                .is_some_and(|current| &current == binding)
    })
}

/// A lost lifetime fails every later call of the active turn the same way,
/// so a native agent would retry against the dead keeper until the turn gave
/// up. End that turn once. Recovery itself still waits for an idle session:
/// the next dispatch's preflight recreates the lifetime and never replays an
/// unknown command.
pub fn end_turn_for_lost_environment(
    state: &Arc<AppState>,
    runtime_machine: &str,
    session: &str,
    binding: &BindingV1,
) {
    if !busy_on(state, session, runtime_machine, binding)
        || !state.lost_turns.claim(session, binding)
    {
        return;
    }
    let state = Arc::clone(state);
    let runtime_machine = runtime_machine.to_owned();
    let session = session.to_owned();
    let binding = binding.clone();
    tokio::spawn(async move {
        if !confirm_lost(&state, &session, &binding).await {
            state.lost_turns.release(&session, &binding);
            return;
        }
        // The reply was awaited: a recovered binding or a finished turn means
        // this report is stale and must not touch the session's current turn.
        if !busy_on(&state, &session, &runtime_machine, &binding) {
            state.lost_turns.release(&session, &binding);
            return;
        }
        tracing::warn!(
            event_name = signal_codes::SignalCode::CowboyExecutionLostEnvironmentTurnEnded.as_str(),
            session = %session,
            environment_id = %binding.environment.id,
            "target proved the execution lifetime lost; ending the active turn"
        );
        if let Err(error) = state.supervisor.send(&session, AgentCommand::Cancel) {
            tracing::warn!(session = %session, %error, "could not end the turn of a lost execution lifetime");
            state.lost_turns.release(&session, &binding);
        }
    });
}

/// A failed call alone is not enough: the target must prove the loss again
/// through the read-only Describe used by dispatch preflight.
async fn confirm_lost(state: &AppState, session: &str, binding: &BindingV1) -> bool {
    use crate::execution_protocol::Command;
    let lost = matches!(
        state
            .machine_control
            .execution_request(
                &binding.environment.machine_id,
                Request {
                    service_id: state.service_id.clone(),
                    machine_id: binding.environment.machine_id.clone(),
                    action: Action::Call {
                        session_id: session.into(),
                        binding: Box::new(binding.clone()),
                        command: Command::Describe,
                    },
                },
            )
            .await,
        Ok(Response::Refused {
            reason: crate::machine_protocol::execution::Refusal::EnvironmentLost
        })
    );
    if lost {
        record_lost(state, session, binding);
    }
    lost
}

/// A loss overrides any readiness cached on the same connection: a keeper can
/// die while its Machine stays connected.
fn record_lost(state: &AppState, session: &str, binding: &BindingV1) {
    state.execution_readiness.forget(session, binding);
    state
        .hub
        .mark_execution_lost(session, &binding.environment.incarnation);
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoverRequest {
    intent: RecoveryV1,
    #[serde(default)]
    interrupt_active_turn: bool,
}

pub async fn list(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    Json(
        json!({"schema":1,"sessions":state.hub.session_list().into_iter()
        .filter(|m| m.execution_binding.is_some()).map(|m| json!({
            "id":m.id,"title":m.title,"status":m.status,"provider":m.provider,
            "provider_version":m.provider_version,"native_session_id":m.agent_session_id,
            "background_tasks":m.background_tasks,"execution_binding":m.execution_binding,
            "delivery":state.runtime_router.runtime(&m.machine_id).map(|runtime| runtime.delivery_diagnostics(&m.id)),
        })).collect::<Vec<_>>()}),
    )
}

pub async fn plan(
    State(state): State<Arc<AppState>>,
    Path(session): Path<String>,
) -> axum::response::Response {
    let Some(info) = state.hub.session_info(&session) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(record) = info.meta.execution_binding else {
        return StatusCode::CONFLICT.into_response();
    };
    let intent = if let Some(intent) = record.recovery() {
        intent
    } else {
        let Ok(previous) = record.decode() else {
            return StatusCode::CONFLICT.into_response();
        };
        RecoveryV1 {
            schema: 1,
            phase: "recovering".into(),
            operation_id: format!("execution-recover-{}-{}", previous.id, previous.revision),
            previous,
        }
    };
    let runtime_supported = match state.store.as_ref() {
        Some(store) => ensure_runtime_recovery_supported(
            &state.machine_control,
            &state.hub,
            store,
            &session,
            &info.meta.machine_id,
            false,
        )
        .await
        .is_ok(),
        None => false,
    };
    Json(json!({"schema":1,"session_id":session,"supported":state.machine_control.machine_supports(
        &intent.previous.environment.machine_id,crate::machine_protocol::EXECUTION_RECOVERY_PROTOCOL_VERSION)
        && runtime_supported,
        "request":{"intent":intent,"interrupt_active_turn":false},
        "native_session_id":info.meta.agent_session_id,"status":info.meta.status,
        "effect":"Stop this execution lifetime and its commands, retain history and worktree, resume with a new lifetime. Unknown commands are not replayed."})).into_response()
}

enum ExperimentDeliveryError {
    StoreRead,
    Invalid(&'static str),
}

impl ExperimentDeliveryError {
    fn diagnostic(self) -> String {
        match self {
            Self::StoreRead => {
                "Cannot verify session experiment assignments for worker launch".into()
            }
            Self::Invalid(reason) => format!("Invalid session experiment assignment: {reason}"),
        }
    }
}

/// Validate durable and Hub-cached experiment overrides for `session` and return
/// `(requires_experiment_protocol, requires_cowboy_mcp_delivery)`.
async fn classify_session_experiment_delivery(
    hub: &Hub,
    store: Option<&Store>,
    session: &str,
) -> Result<(bool, bool), ExperimentDeliveryError> {
    let durable_overrides = match store {
        Some(store) => {
            let rows = store
                .list_session_experiment_assignments(session)
                .await
                .map_err(|_| ExperimentDeliveryError::StoreRead)?;
            crate::core::Hub::validated_experiment_overrides_from_assignments(&rows)
                .map_err(ExperimentDeliveryError::Invalid)?
        }
        None => None,
    };
    let hub_overrides = hub.session_experiment_overrides(session);
    let requires_protocol = durable_overrides
        .as_ref()
        .is_some_and(crate::runtime_wire::ExperimentExtensionOverrides::requires_machine_delivery)
        || hub_overrides.as_ref().is_some_and(
            crate::runtime_wire::ExperimentExtensionOverrides::requires_machine_delivery,
        );
    let requires_cowboy_mcp = durable_overrides.as_ref().is_some_and(
        crate::runtime_wire::ExperimentExtensionOverrides::requires_cowboy_mcp_delivery,
    ) || hub_overrides.as_ref().is_some_and(
        crate::runtime_wire::ExperimentExtensionOverrides::requires_cowboy_mcp_delivery,
    );
    Ok((requires_protocol, requires_cowboy_mcp))
}

/// Fail closed when a restored/existing session carries a non-baseline
/// `cowboy_mcp` override whose execution target or unverified launch CLI cannot
/// deliver that profile.
fn ensure_cowboy_mcp_target_supported(hub: &Hub, session: &str) -> Result<(), String> {
    let target_unsupported = hub.session_info(session).is_some_and(|info| {
        info.meta.execution_binding.is_some() || info.meta.provider == "antigravity"
    });
    if target_unsupported {
        return Err(
            "Execution target does not support delivering non-baseline cowboy_mcp experiment overrides"
                .to_owned(),
        );
    }
    // Controller does not yet observe attested launch-CLI shim capabilities on
    // remote Machines, matching enrollment readiness in `registration.rs`.
    Err(
        "Serving cowboy mcp CLI shim capability is unverified for non-baseline cowboy_mcp experiment overrides"
            .to_owned(),
    )
}

/// Verify that `runtime_machine` can deliver any non-baseline immutable
/// experiment overrides assigned to `session` before launching or clearing a
/// worker. Returns the admitted runtime `ConnectionToken` when protocol 62 is
/// required so Clear can revalidate it immediately before fencing and enqueue.
pub(crate) async fn ensure_experiment_launch_supported(
    machine_control: &MachineControl,
    hub: &Hub,
    store: Option<&Store>,
    session: &str,
    runtime_machine: &str,
) -> Result<Option<crate::machine_control::ConnectionToken>, String> {
    let (requires_protocol, requires_cowboy_mcp) =
        classify_session_experiment_delivery(hub, store, session)
            .await
            .map_err(ExperimentDeliveryError::diagnostic)?;
    if !requires_protocol {
        return Ok(None);
    }
    let Some((connection, protocol)) = machine_control.connection_protocol(runtime_machine) else {
        return Err(format!(
            "Runtime Machine does not support protocol {} required for session experiment overrides",
            crate::machine_protocol::EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION
        ));
    };
    if protocol < crate::machine_protocol::EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION {
        return Err(format!(
            "Runtime Machine does not support protocol {} required for session experiment overrides",
            crate::machine_protocol::EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION
        ));
    }
    if requires_cowboy_mcp {
        ensure_cowboy_mcp_target_supported(hub, session)?;
    }
    Ok(Some(connection))
}

async fn ensure_runtime_recovery_supported(
    machine_control: &MachineControl,
    hub: &Hub,
    store: &Store,
    session: &str,
    runtime_machine: &str,
    automatic: bool,
) -> Result<Option<crate::machine_control::ConnectionToken>, String> {
    let Some((connection, protocol)) = machine_control.connection_protocol(runtime_machine) else {
        return Err(if automatic {
            target_not_ready()
        } else {
            "Runtime Machine does not support explicit execution recovery".into()
        });
    };
    if protocol < crate::machine_protocol::EXECUTION_RECOVERY_PROTOCOL_VERSION {
        return Err("Runtime Machine does not support explicit execution recovery".into());
    }
    let (requires_protocol, requires_cowboy_mcp) =
        classify_session_experiment_delivery(hub, Some(store), session)
            .await
            .map_err(|error| match error {
                ExperimentDeliveryError::StoreRead if automatic => target_not_ready(),
                error => error.diagnostic(),
            })?;
    if !requires_protocol {
        return Ok(None);
    }
    if protocol < crate::machine_protocol::EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION {
        return Err(format!(
            "Runtime Machine does not support protocol {} required for session experiment overrides",
            crate::machine_protocol::EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION
        ));
    }
    if requires_cowboy_mcp {
        ensure_cowboy_mcp_target_supported(hub, session)?;
    }
    Ok(Some(connection))
}

fn ensure_runtime_connection_current(
    machine_control: &MachineControl,
    runtime_connection: &crate::machine_control::ConnectionToken,
    grant: Option<&Grant>,
    detail: &str,
) -> Result<(), String> {
    if machine_control.is_current(runtime_connection) {
        Ok(())
    } else if grant.is_some() {
        Err(format!(
            "Runtime Machine connection changed{detail}; retry with the same operation"
        ))
    } else {
        Err(target_not_ready())
    }
}

async fn check_authority_and_runtime(
    state: &AppState,
    session: &str,
    grant: Option<&Grant>,
    target_lost: bool,
    runtime_connection: Option<&crate::machine_control::ConnectionToken>,
    detail: &str,
) -> Result<(), String> {
    if !authority_current(state, session, grant, target_lost).await {
        return Err(authority_refusal(grant, detail));
    }
    if let Some(connection) = runtime_connection {
        ensure_runtime_connection_current(&state.machine_control, connection, grant, detail)?;
    }
    Ok(())
}

pub async fn recover(
    State(state): State<Arc<AppState>>,
    Path(session): Path<String>,
    Extension(grant): Extension<Arc<Grant>>,
    Json(request): Json<RecoverRequest>,
) -> axum::response::Response {
    let intent = request.intent.clone();
    if !grant.current() {
        return StatusCode::FORBIDDEN.into_response();
    }
    if crate::server::agents::policy::check(&state, &session)
        .await
        .is_err()
    {
        return StatusCode::CONFLICT.into_response();
    }
    let Ok(_lifecycle) = state.hub.reserve_execution_maintenance(&session) else {
        return StatusCode::CONFLICT.into_response();
    };
    {
        let mut maintenance = state.execution_closures.lock();
        if maintenance.contains_key(&session) {
            return (
                StatusCode::CONFLICT,
                "Execution maintenance is already in progress",
            )
                .into_response();
        }
        maintenance.insert(session.clone(), super::Maintenance::Recover);
    }
    struct Fence<'a>(&'a AppState, &'a str);
    impl Drop for Fence<'_> {
        fn drop(&mut self) {
            self.0.execution_closures.lock().remove(self.1);
        }
    }
    let fence = Fence(&state, &session);
    match checked(&state, &session, Some(&grant), request, false).await {
        Ok((value, reload)) => {
            drop(fence);
            if reload
                && let Err(error) = state.supervisor.recover_execution_session(&session, intent)
            {
                return (StatusCode::CONFLICT, error).into_response();
            }
            Json(value).into_response()
        }
        Err(error) => (StatusCode::CONFLICT, error).into_response(),
    }
}

async fn checked(
    state: &Arc<AppState>,
    session: &str,
    grant: Option<&Grant>,
    request: RecoverRequest,
    target_lost: bool,
) -> Result<(serde_json::Value, bool), String> {
    let intent = request.intent;
    intent.validate()?;
    let machine = &intent.previous.environment.machine_id;
    // An offline target has no protocol to compare yet: automatic recovery
    // waits for it instead of reporting it unsupported.
    if grant.is_none() && state.machine_control.operation_connection(machine).is_err() {
        return Err(target_not_ready());
    }
    if !state.machine_control.machine_supports(
        machine,
        crate::machine_protocol::EXECUTION_RECOVERY_PROTOCOL_VERSION,
    ) {
        return Err("Target Machine does not support explicit execution recovery".into());
    }
    let store = state.store.as_ref().ok_or("Durable storage unavailable")?;
    let current = state
        .hub
        .session_info(session)
        .ok_or("Session no longer exists")?
        .meta;
    let runtime_connection = ensure_runtime_recovery_supported(
        &state.machine_control,
        &state.hub,
        store,
        session,
        &current.machine_id,
        grant.is_none(),
    )
    .await?;
    let expected = current
        .execution_binding
        .as_ref()
        .ok_or("No execution binding")?;
    let original = ExecutionBinding::from_record(
        serde_json::to_value(&intent.previous).map_err(|_| "Invalid original binding")?,
    );
    let pending = ExecutionBinding::from_record(
        serde_json::to_value(&intent).map_err(|_| "Invalid recovery intent")?,
    );
    let already_committed = expected.decode().is_ok_and(|b| intent.accepts(&b));
    if expected != &original && expected != &pending && !already_committed {
        return Err("Session binding changed; inspect the original operation".into());
    }
    original.for_runtime(&current.machine_id, &current.cwd)?;
    if grant.is_some()
        && !request.interrupt_active_turn
        && !already_committed
        && (state.hub.session_has_in_flight_prompt(session)
            || current.background_tasks > 0
            || current.status == Status::Busy)
    {
        return Err(
            "Session has unfinished work; explicitly request interruption or wait for idle".into(),
        );
    }
    let check = |detail| {
        check_authority_and_runtime(
            state,
            session,
            grant,
            target_lost,
            runtime_connection.as_ref(),
            detail,
        )
    };
    check("").await?;
    // Only automatic recovery retries a target that is not ready; an explicit
    // Operator request keeps its exact diagnostic and repeats on request.
    let target_connection = state
        .machine_control
        .operation_connection(machine)
        .map_err(|error| {
            if grant.is_none() {
                target_not_ready()
            } else {
                error
            }
        })?;
    let route = Route {
        state,
        automatic: grant.is_none(),
        machine,
        target: &target_connection,
        runtime: runtime_connection.as_ref(),
    };
    if !already_committed {
        // A refused environment must not fence a session that still works.
        route
            .select_environment(&current, &intent.previous.workspace.id)
            .await?;
        check("").await?;
        if grant.is_some() {
            super::pause::pause_actor(state, session).await?;
            check("").await?;
        }
    }
    if expected == &original {
        if !store
            .commit_execution_binding(session, original.record(), pending.record())
            .await
            .map_err(|_| "Cannot persist execution recovery intent")?
        {
            return Err("Durable execution binding changed".into());
        }
        state
            .hub
            .accept_execution_recovery(session, &original, pending.clone())?;
    }
    if !already_committed && grant.is_some() {
        // Quiesce the original worker even if authority or the runtime
        // connection changed during the Store commit.
        pause_for_operator_maintenance(state, session);
    }
    check("; recovery remains fenced").await?;
    let response = route
        .send(recovery_action(session, &intent, expected)?)
        .await?;
    let binding = recovered_binding(
        state,
        session,
        grant.is_none(),
        already_committed,
        expected,
        response,
    )?;
    if !intent.accepts(&binding) {
        return Err("Target recovery returned a different binding".into());
    }
    let prepared = ExecutionBinding::from_record(
        serde_json::to_value(&binding).map_err(|_| "Invalid recovered binding")?,
    );
    if already_committed {
        if &prepared != expected {
            return Err("Recovery operation differs from the installed binding".into());
        }
    } else {
        check("; target receipt retained").await?;
        commit_recovered_binding(state, store, session, &pending, prepared).await?;
    }
    // Once the new binding is installed, identity validation itself fences the
    // old worker. Let the replacement's startup requests through immediately.
    // A lost reply after commit must not restart a healthy replacement. A
    // failed/disconnected reload remains explicitly retryable with this receipt.
    let observed = state
        .hub
        .session_info(session)
        .ok_or("Session removed")?
        .meta;
    state.execution_readiness.remember(
        &state.machine_control,
        session,
        &binding,
        target_connection,
    );
    let reload = !already_committed
        || !state
            .runtime_router
            .runtime(&observed.machine_id)
            .is_some_and(|runtime| runtime.worker_matches_execution(session, &binding))
        || matches!(
            observed.status,
            Status::Interrupted | Status::Crashed | Status::Exited
        );
    Ok((
        json!({"schema":1,"operation_id":intent.operation_id,"session_id":session,
        "execution_binding":binding,"native_session_id":current.agent_session_id,
        "outcome":"recovered","runtime_readiness":"observe_session","queue":if grant.is_some() {"paused_for_inspection"} else {"pending_delivery"}}),
        reload,
    ))
}

async fn commit_recovered_binding(
    state: &AppState,
    store: &Store,
    session: &str,
    pending: &ExecutionBinding,
    prepared: ExecutionBinding,
) -> Result<(), String> {
    let meta = state
        .hub
        .session_info(session)
        .ok_or("Session removed")?
        .meta;
    let mut candidate = meta.clone();
    candidate.execution_binding = Some(prepared.clone());
    candidate.require_runtime_launch()?;
    if !store
        .commit_execution_binding(session, pending.record(), prepared.record())
        .await
        .map_err(|_| "Cannot commit recovered execution binding")?
    {
        return Err("Durable recovery intent changed".into());
    }
    state
        .hub
        .accept_execution_recovery(session, pending, prepared)
}

/// The queue of an actor was paused before the binding changed.
fn pause_for_operator_maintenance(state: &AppState, session: &str) {
    state.hub.set_paused(session, true);
    // No target effects can pass the intent fence. Cancel is allowed even
    // when launch is unavailable and does not start a replacement worker.
    let _ = state.supervisor.send(session, AgentCommand::Cancel);
    state.hub.set_status(
        session,
        Status::Interrupted,
        Some("Execution environment maintenance; history retained".into()),
    );
}

/// The binding a target recovery response proves: a freshly prepared one, or
/// the installed one re-observed for an already committed operation.
fn recovered_binding(
    state: &Arc<AppState>,
    session: &str,
    automatic: bool,
    already_committed: bool,
    expected: &ExecutionBinding,
    response: Response,
) -> Result<BindingV1, String> {
    match response {
        Response::Prepared { binding } if !already_committed => Ok(binding),
        Response::Call {
            response: crate::execution_protocol::Response::Ready { scope, .. },
        } if already_committed => {
            let binding = expected.decode()?;
            if scope != crate::execution_protocol::Scope::from_binding(&binding) {
                return Err("Recovered execution scope changed".into());
            }
            Ok(binding)
        }
        Response::Refused {
            reason: crate::machine_protocol::execution::Refusal::EnvironmentLost,
        } if already_committed => {
            state
                .execution_readiness
                .forget(session, &expected.decode()?);
            // The next preflight starts a new operation from the installed
            // binding. Never mutate the old operation after its commit.
            Err(if automatic {
                target_not_ready()
            } else {
                "Committed execution environment was lost; wake the session to recover its current binding".into()
            })
        }
        Response::EnvironmentRefused { refused } => {
            Err(format!("The execution environment was refused: {refused}"))
        }
        Response::Refused { reason } if automatic && transient(reason) => Err(target_not_ready()),
        Response::Refused { reason } => Err(format!(
            "Target recovery refused ({reason:?}); repeat only the saved request to observe it"
        )),
        _ => Err("Unexpected target recovery response".into()),
    }
}

/// Repeating a committed operation only observes the installed lifetime.
/// Recover can now advance a pending operation after a reboot, so replaying it
/// here would replace a binding that the Controller has already committed.
/// The connections one recovery is bound to.
struct Route<'a> {
    state: &'a AppState,
    automatic: bool,
    machine: &'a str,
    target: &'a crate::machine_control::ConnectionToken,
    runtime: Option<&'a crate::machine_control::ConnectionToken>,
}

impl Route<'_> {
    async fn send(&self, action: Action) -> Result<Response, String> {
        let control = &self.state.machine_control;
        let request = Request {
            service_id: self.state.service_id.clone(),
            machine_id: self.machine.to_owned(),
            action,
        };
        control
            .execution_request_bound(self.target, self.runtime, request)
            .await
            .map_err(|error| {
                if !self.automatic {
                    error
                } else if self
                    .runtime
                    .is_some_and(|connection| !control.is_current(connection))
                {
                    target_not_ready()
                } else {
                    unanswered(self.state, self.target, error)
                }
            })
    }

    /// The replacement keeper starts with the project environment of this
    /// moment. The running one keeps its own.
    async fn select_environment(
        &self,
        meta: &crate::core::SessionMeta,
        project: &str,
    ) -> Result<(), String> {
        use super::environment::{SelectError, selected, selection};
        // Automatic recovery waits out a passing problem.
        let refusal = |error| match error {
            SelectError::NotReady(_) if self.automatic => target_not_ready(),
            error => error.into_message(),
        };
        if let Some(select) = selection(self.state, meta, self.machine, project)
            .await
            .map_err(refusal)?
        {
            selected(self.send(select).await?).map_err(refusal)?;
        }
        Ok(())
    }
}

fn recovery_action(
    session: &str,
    intent: &RecoveryV1,
    expected: &ExecutionBinding,
) -> Result<Action, String> {
    if let Ok(binding) = expected.decode()
        && intent.accepts(&binding)
    {
        return Ok(Action::Call {
            session_id: session.into(),
            binding: Box::new(binding),
            command: crate::execution_protocol::Command::Describe,
        });
    }
    Ok(Action::Recover {
        session_id: session.into(),
        intent: Box::new(intent.clone()),
    })
}

/// Dispatch owns one not-yet-delivered prompt. An idle surviving worker may
/// be replaced only after target-proven loss; an active turn or child may not.
/// Automatic recovery has no Operator grant: it stops because the session is
/// not idle yet, so its prompt waits and retries instead of failing the send.
fn authority_refusal(grant: Option<&Grant>, detail: &str) -> String {
    if grant.is_some() {
        format!("Local Operator authority changed{detail}")
    } else {
        target_not_ready()
    }
}

async fn authority_current(
    state: &AppState,
    session: &str,
    grant: Option<&Grant>,
    target_lost: bool,
) -> bool {
    if let Some(grant) = grant {
        return grant.current();
    }
    if !idle_for_recovery(state, session, target_lost) {
        return false;
    }
    let Some(store) = &state.store else {
        return false;
    };
    matches!(store.managed_call_counts(session).await, Ok((0, _)))
        && idle_for_recovery(state, session, target_lost)
}

/// How long a worker's subagents get to finish after their target is lost.
const LOST_TARGET_BACKGROUND_GRACE: Duration = Duration::from_secs(300);

fn background_work_blocks_recovery(
    worker: &crate::runtime_wire::WorkerSnapshot,
    lost_for: Option<Duration>,
) -> bool {
    if worker.state == crate::runtime_wire::WorkerState::Exited {
        return false;
    }
    worker.has_worker_pins()
        && (worker.reports_worker_pins
            || lost_for.is_none_or(|lost| lost < LOST_TARGET_BACKGROUND_GRACE))
}

fn idle_for_recovery(state: &AppState, session: &str, target_lost: bool) -> bool {
    let Some(info) = state.hub.session_info(session) else {
        return false;
    };
    let lost_for = target_lost
        .then(|| state.hub.execution_lost_for(session))
        .flatten();
    info.meta.status != Status::Busy
        && state
            .runtime_router
            .runtime(&info.meta.machine_id)
            .is_some_and(|runtime| {
                !runtime
                    .worker_snapshot(session)
                    .is_some_and(|worker| background_work_blocks_recovery(&worker, lost_for))
                    && replaceable_worker(&runtime.delivery_diagnostics(session))
            })
}

fn replaceable_worker(delivery: &serde_json::Value) -> bool {
    let worker = &delivery["worker"];
    delivery["connected"] == true
        && delivery["pending_prompts"]
            .as_array()
            .is_some_and(Vec::is_empty)
        && delivery["pending_current_turn"]
            .as_array()
            .is_some_and(Vec::is_empty)
        && delivery["waiting_configuration"] == false
        && delivery["resetting"] == false
        && (worker.is_null()
            || (worker["current_turn_id"].is_null()
                && worker["pending_prompt_count"] == 0
                && worker["drain_requested"] == false
                && matches!(
                    worker["state"].as_str(),
                    Some("running" | "exited" | "crashed")
                )))
}

/// A target that is offline, booting or briefly saturated answers later.
/// The prompt stays queued in a resource wait that maintenance retries, so
/// it is delivered once the target reconnects instead of waiting for
/// another unrelated event.
fn target_not_ready() -> String {
    format!(
        "{}{}",
        crate::server::session_maintenance::WAIT_PREFIX,
        crate::server::session_maintenance::TARGET_WAIT_REASON
    )
}

/// A request the target never answered: its connection went away or was
/// replaced, or the reply did not arrive. Validation failures (an old
/// protocol, an identity) keep their own diagnostic.
fn unanswered(
    state: &AppState,
    connection: &crate::machine_control::ConnectionToken,
    error: String,
) -> String {
    if !state.machine_control.is_current(connection)
        || error.starts_with("Execution response unavailable")
    {
        target_not_ready()
    } else {
        error
    }
}

pub fn transient(reason: crate::machine_protocol::execution::Refusal) -> bool {
    use crate::machine_protocol::execution::Refusal;
    matches!(reason, Refusal::Unavailable | Refusal::Capacity)
}

/// A preparation has no target yet; its keeper may still be starting on a
/// loaded Machine. Hold the prompt in the retried target wait instead of
/// reporting the missing target as a placement refusal.
fn preparation_wait(record: &crate::execution_environment::ExecutionBinding) -> Result<(), String> {
    if record.preparation().is_some() {
        return Err(target_not_ready());
    }
    Ok(())
}

/// Describe is read-only. Only a target-proven dead lifetime authorizes a new
/// incarnation; link failures and uncertain commands remain fenced, never replayed.
pub async fn before_dispatch(
    state: &Arc<AppState>,
    session: &str,
) -> Result<Option<crate::supervisor::RecoveryHandoff>, String> {
    preflight(state, session, true).await
}

async fn preflight(
    state: &Arc<AppState>,
    session: &str,
    allow_cached: bool,
) -> Result<Option<crate::supervisor::RecoveryHandoff>, String> {
    state
        .hub
        .ensure_resident(session, "execution_recovery")
        .await
        .map_err(|error| error.to_string())?;
    use crate::execution_protocol::{Command, Response as KeeperResponse, Scope};
    let info = state
        .hub
        .session_info(session)
        .ok_or("Session no longer exists")?;
    let key = cowboy::session_agent_key::SessionAgentKey::new(session, info.meta.active_agent_no);
    let Some(record) = &info.meta.execution_binding else {
        return Ok(None);
    };
    if record.managed().is_some() {
        return Ok(None);
    }
    // Protect the read-only target query and any lost-state publication as
    // well as the subsequent durable recovery; an advance cannot slip in.
    let _lifecycle = reserve_auto_recovery(&state.hub, session)?;
    if state
        .hub
        .session_info(session)
        .is_none_or(|current| current.meta.active_agent_no != key.agent_no())
    {
        return Err(target_not_ready());
    }
    if !state.runtime_router.connected(&info.meta.machine_id) {
        return Err("runtime is not connected".into());
    }
    if record.is_colocated() {
        info.meta.require_runtime_launch()?;
        if !state
            .project_placement
            .snapshot()
            .allows(&info.meta.machine_id, &info.meta.machine_id)
            || !state
                .supervisor
                .runtime_allowed(&info.meta.provider, &info.meta.machine_id)
        {
            return Err("Machine policy does not permit colocated execution".into());
        }
        return Ok(None);
    }
    preparation_wait(record)?;
    let target = record
        .decode()
        .ok()
        .map(|binding| binding.environment.machine_id)
        .or_else(|| {
            record
                .recovery()
                .map(|intent| intent.previous.environment.machine_id)
        });
    if !target.as_ref().is_some_and(|target| {
        state
            .project_placement
            .snapshot()
            .allows(&info.meta.machine_id, target)
    }) || !state
        .supervisor
        .runtime_allowed(&info.meta.provider, &info.meta.machine_id)
    {
        return Err("Machine policy does not permit execution dispatch".into());
    }
    let intent = if let Some(intent) = record.recovery() {
        if !intent.operation_id.starts_with("execution-wake-") {
            return Err("Explicit execution maintenance must finish before sending".into());
        }
        record_lost(state, session, &intent.previous);
        intent
    } else {
        let previous = record
            .decode()
            .map_err(|_| "Execution preparation is not ready")?;
        if allow_cached
            && state
                .runtime_router
                .runtime(&info.meta.machine_id)
                .is_some_and(|runtime| runtime.has_worker(session))
            && state
                .execution_readiness
                .ready(&state.machine_control, session, &previous)
        {
            return worker_recovery_for_ready_target(state, session, &previous, key).await;
        }
        let target_connection = state
            .machine_control
            .operation_connection(&previous.environment.machine_id)
            .map_err(|_| target_not_ready())?;
        let response = state
            .machine_control
            .execution_request(
                &previous.environment.machine_id,
                Request {
                    service_id: state.service_id.clone(),
                    machine_id: previous.environment.machine_id.clone(),
                    action: Action::Call {
                        session_id: session.into(),
                        binding: Box::new(previous.clone()),
                        command: Command::Describe,
                    },
                },
            )
            .await
            .map_err(|error| unanswered(state, &target_connection, error))?;
        match response {
            Response::Call { response: KeeperResponse::Ready { scope, .. } } if scope == Scope::from_binding(&previous) => {
                state.execution_readiness.remember(&state.machine_control, session, &previous, target_connection);
                return worker_recovery_for_ready_target(state, session, &previous, key).await;
            }
            Response::Refused { reason: crate::machine_protocol::execution::Refusal::EnvironmentLost } => {
                record_lost(state, session, &previous);
            }
            Response::Refused { reason } if transient(reason) => return Err(target_not_ready()),
            _ => return Err("Execution target unavailable or identity changed; retained prompt was not delivered".into()),
        }
        RecoveryV1 {
            schema: 1,
            phase: "recovering".into(),
            operation_id: format!("execution-wake-{}-{}", previous.id, previous.revision),
            previous,
        }
    };
    prepare_auto_recovery(state, session, intent, true, key).await
}

pub fn verified(state: &AppState, session: &str, binding: &BindingV1) -> bool {
    state
        .execution_readiness
        .ready(&state.machine_control, session, binding)
}

/// Whether the target proves this session's execution lifetime is gone.
/// Replacing the worker cannot repair that: a new one binds the same dead
/// lifetime and crashes before readiness.
pub async fn target_proved_lost(state: &AppState, meta: &crate::core::SessionMeta) -> bool {
    let Some(record) = &meta.execution_binding else {
        return false;
    };
    if record.managed().is_some() {
        return false;
    }
    let Ok(binding) = record.decode() else {
        return false;
    };
    confirm_lost(state, &meta.id, &binding).await
}

/// Reload replaces the worker, which cannot repair a lost lifetime or finish a
/// recovery that stopped before its worker moved. Those go through recovery.
pub async fn before_reload(
    state: &Arc<AppState>,
    session: &str,
    confirm_active_turn: bool,
) -> Result<Option<crate::supervisor::RecoveryHandoff>, String> {
    crate::server::agents::policy::check(state, session).await?;
    let meta = state
        .hub
        .session_info(session)
        .ok_or("Session no longer exists")?
        .meta;
    if !reload_must_recover(state, &meta).await {
        return Ok(None);
    }
    let result = before_reset(state, session).await;
    if result.is_err() && confirm_active_turn && meta.status == Status::Busy {
        state.supervisor.send(session, AgentCommand::Cancel)?;
        return Err(
            "Stopped the turn on the lost execution environment; Reload again to recover it".into(),
        );
    }
    result
}

async fn reload_must_recover(state: &AppState, meta: &crate::core::SessionMeta) -> bool {
    let Some(record) = &meta.execution_binding else {
        return false;
    };
    if record.managed().is_some() {
        return false;
    }
    if record.recovery().is_some() {
        return true;
    }
    let Ok(binding) = record.decode() else {
        return false;
    };
    let stale_worker = state
        .runtime_router
        .runtime(&meta.machine_id)
        .and_then(|runtime| runtime.worker_execution_binding(&meta.id))
        .is_some_and(|worker| worker != binding);
    stale_worker || confirm_lost(state, &meta.id, &binding).await
}

/// Clear also starts a native agent. Verify its target and runtime experiment
/// protocol compatibility before discarding the old conversation: resetting the
/// worker cannot repair a dead keeper or a pre-62 runtime.
pub async fn before_reset(
    state: &Arc<AppState>,
    session: &str,
) -> Result<Option<crate::supervisor::RecoveryHandoff>, String> {
    crate::server::agents::policy::check(state, session).await?;
    if let Some(info) = state.hub.session_info(session) {
        ensure_experiment_launch_supported(
            &state.machine_control,
            &state.hub,
            state.store.as_ref(),
            session,
            &info.meta.machine_id,
        )
        .await?;
    }
    preflight(state, session, false).await.map_err(|error| {
        if error == "runtime is not connected" {
            "Cannot clear the conversation while the runtime is disconnected. Your conversation has been kept. Please try again after the connection is restored.".into()
        } else {
            error
        }
    })
}

fn wake_intent(previous: BindingV1) -> RecoveryV1 {
    RecoveryV1 {
        schema: 1,
        phase: "recovering".into(),
        operation_id: format!("execution-wake-{}-{}", previous.id, previous.revision),
        previous,
    }
}

async fn worker_recovery_for_ready_target(
    state: &Arc<AppState>,
    session: &str,
    binding: &BindingV1,
    key: cowboy::session_agent_key::SessionAgentKey,
) -> Result<Option<crate::supervisor::RecoveryHandoff>, String> {
    let info = state
        .hub
        .session_info(session)
        .ok_or("Session no longer exists")?;
    let runtime = state
        .runtime_router
        .runtime(&info.meta.machine_id)
        .ok_or("runtime disconnected")?;
    if runtime.worker_matches_execution(session, binding) {
        return Ok(None);
    }
    let Some(previous) = runtime.worker_execution_binding(session) else {
        return if runtime.has_worker(session) {
            Err("Worker execution identity is unknown; explicit recovery is required".into())
        } else {
            Ok(None)
        };
    };
    let intent = wake_intent(previous);
    if !intent.accepts(binding) {
        return Err(
            "Worker and target do not identify the same recovery; inspect before replacing".into(),
        );
    }
    // A committed binding can outlive its Controller before worker replacement.
    // Observe the same target-owned receipt, then finish the original operation.
    prepare_auto_recovery(state, session, intent, false, key).await
}

fn reserve_auto_recovery(
    hub: &crate::core::Hub,
    session: &str,
) -> Result<crate::core::ExecutionMaintenanceGuard, String> {
    hub.reserve_execution_maintenance(session)
        .map_err(|_| target_not_ready())
}

async fn prepare_auto_recovery(
    state: &Arc<AppState>,
    session: &str,
    intent: RecoveryV1,
    target_lost: bool,
    key: cowboy::session_agent_key::SessionAgentKey,
) -> Result<Option<crate::supervisor::RecoveryHandoff>, String> {
    crate::server::agents::policy::check(state, session).await?;
    if state
        .hub
        .session_info(session)
        .is_none_or(|info| info.meta.active_agent_no != key.agent_no())
    {
        return Err(target_not_ready());
    }
    {
        let mut maintenance = state.execution_closures.lock();
        // The reconciler and a prompt may race here: the loser waits and
        // retries rather than failing the send.
        if maintenance.contains_key(session) {
            return Err(target_not_ready());
        }
        maintenance.insert(session.into(), super::Maintenance::Recover);
    }
    struct Fence<'a>(&'a AppState, &'a str);
    impl Drop for Fence<'_> {
        fn drop(&mut self) {
            self.0.execution_closures.lock().remove(self.1);
        }
    }
    let fence = Fence(state, session);
    let request = RecoverRequest {
        intent: intent.clone(),
        interrupt_active_turn: false,
    };
    let (_, reload) = checked(state, session, None, request, target_lost).await?;
    drop(fence);
    tracing::info!(session, "prepared lost target for admitted prompt delivery");
    // Runtime worker replacement belongs to the same admission lease as the
    // prompt. Target readiness alone must never allocate a cold worker.
    Ok(reload.then_some(crate::supervisor::RecoveryHandoff { key, intent }))
}

#[cfg(test)]
mod dispatch_safety_tests {
    use super::*;

    #[test]
    fn competing_recovery_preflight_is_a_retryable_wait() {
        let hub = crate::core::Hub::new();
        let owner = reserve_auto_recovery(&hub, "fixture").unwrap();
        let Err(error) = reserve_auto_recovery(&hub, "fixture") else {
            panic!("competing preflight admitted")
        };
        assert_eq!(error, target_not_ready());
        drop(owner);
        assert!(reserve_auto_recovery(&hub, "fixture").is_ok());
    }

    #[test]
    fn a_target_that_is_not_ready_is_a_retried_wait_not_a_failed_send() {
        use crate::machine_protocol::execution::Refusal;
        assert!(target_not_ready().starts_with(crate::server::session_maintenance::WAIT_PREFIX));
        assert!(transient(Refusal::Unavailable));
        assert!(transient(Refusal::Capacity));
        for permanent in [
            Refusal::EnvironmentLost,
            Refusal::IdentityMismatch,
            Refusal::InvalidRequest,
            Refusal::WorkspaceUnavailable,
            Refusal::PreparationFailed,
        ] {
            assert!(!transient(permanent));
        }
    }

    #[test]
    fn a_prompt_sent_while_preparing_waits_for_the_target() {
        let binding = crate::execution_environment::fixture();
        assert!(preparation_wait(&binding).is_ok());
        let decoded = binding.decode().unwrap();
        let preparing = crate::execution_environment::ExecutionBinding::from_record(
            serde_json::to_value(crate::execution_environment::PreparationV1 {
                schema: 1,
                phase: "preparing".into(),
                runtime: decoded.runtime.clone(),
                machine_id: decoded.environment.machine_id.clone(),
                workspace_id: decoded.workspace.id.clone(),
                source_path: decoded.workspace.source_path.clone(),
                executor_digest: decoded.environment.executor_digest.clone(),
            })
            .unwrap(),
        );
        assert_eq!(preparation_wait(&preparing), Err(target_not_ready()));
    }

    #[test]
    fn a_lost_lifetime_ends_one_turn_per_incarnation() {
        let binding = crate::execution_environment::fixture().decode().unwrap();
        let turns = LostTurns::default();
        assert!(turns.claim("sess-1", &binding));
        assert!(!turns.claim("sess-1", &binding));
        assert!(turns.claim("sess-2", &binding));
        let mut recovered = binding.clone();
        recovered.environment.incarnation = "44444444444444444444444444444444".into();
        assert!(turns.claim("sess-1", &recovered));
        // A report that did not end a turn leaves the lifetime claimable.
        turns.release("sess-1", &binding);
        assert!(turns.claim("sess-1", &binding));
    }

    #[test]
    fn surviving_old_worker_reconstructs_the_original_committed_wake_identity() {
        let previous = crate::execution_environment::fixture().decode().unwrap();
        let mut committed = previous.clone();
        committed.revision += 1;
        committed.environment.id = "55555555555555555555555555555555".into();
        committed.environment.incarnation = "44444444444444444444444444444444".into();
        let original = wake_intent(previous.clone());
        let after_controller_restart = wake_intent(previous);
        assert_eq!(original, after_controller_restart);
        assert!(after_controller_restart.accepts(&committed));
        committed.revision += 1;
        assert!(!after_controller_restart.accepts(&committed));
    }

    #[test]
    fn committed_recovery_replay_cannot_replace_its_lifetime_after_reboot() {
        let previous = crate::execution_environment::fixture().decode().unwrap();
        let intent = wake_intent(previous.clone());
        let mut committed = previous;
        committed.revision += 1;
        committed.environment.id = "55555555555555555555555555555555".into();
        committed.environment.incarnation = "44444444444444444444444444444444".into();
        let installed = ExecutionBinding::from_record(serde_json::to_value(&committed).unwrap());
        // Even if the target has rebooted since the preflight Ready response,
        // this request can only observe loss, never create a same-revision successor.
        assert!(
            matches!(recovery_action("sess-1", &intent, &installed).unwrap(),
            Action::Call { binding, command: crate::execution_protocol::Command::Describe, .. }
                if *binding == committed)
        );
        let pending = ExecutionBinding::from_record(serde_json::to_value(&intent).unwrap());
        assert!(matches!(
            recovery_action("sess-1", &intent, &pending).unwrap(),
            Action::Recover { .. }
        ));
        let fresh = wake_intent(committed.clone());
        assert_ne!(fresh.operation_id, intent.operation_id);
        assert_eq!(fresh.previous, committed);
        assert!(
            matches!(recovery_action("sess-1", &fresh, &installed).unwrap(), Action::Recover { intent: next, .. } if *next == fresh)
        );
    }

    #[test]
    fn ready_binding_is_invalidated_by_reconnect_even_with_a_reused_epoch() {
        let control = MachineControl::new(crate::service_identity::ServiceIdentity::fixture());
        let readiness = Readiness::default();
        let binding: BindingV1 = serde_json::from_value(json!({
            "schema":1,"id":"11111111111111111111111111111111","revision":1,
            "runtime":{"machine_id":"runtime","cwd":"/runtime"},
            "environment":{"machine_id":"target","id":"22222222222222222222222222222222",
                "incarnation":"33333333333333333333333333333333",
                "executor_digest":format!("sha256:{}", "a".repeat(64)),"protocol":1},
            "workspace":{"id":"fixture","worktree_id":"sess-1","source_path":"/source","cwd":"/workspace"},
            "access":"project"
        })).unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();
        let first = control.install("target".into(), "same-epoch".into(), false, 4, tx);
        readiness.remember(&control, "sess-1", &binding, first.clone());
        assert!(readiness.ready(&control, "sess-1", &binding));
        let (tx, _rx) = mpsc::unbounded_channel();
        let second = control.install("target".into(), "same-epoch".into(), false, 4, tx);
        assert!(!readiness.ready(&control, "sess-1", &binding));
        let mut next = binding.clone();
        next.revision += 1;
        readiness.remember(&control, "sess-1", &next, second);
        readiness.remember(&control, "sess-1", &binding, first);
        assert!(readiness.ready(&control, "sess-1", &next));
        readiness.forget("sess-1", &binding);
        assert!(readiness.ready(&control, "sess-1", &next));
        readiness.forget("sess-1", &next);
        assert!(!readiness.ready(&control, "sess-1", &next));
    }

    #[test]
    fn background_work_only_holds_recovery_while_its_lifetime_may_be_alive() {
        let mut snapshot: crate::runtime_wire::WorkerSnapshot = serde_json::from_value(json!({
            "session_id": "s", "worker_epoch": "e", "generation": "g",
            "state": "running", "background_tasks": 1
        }))
        .unwrap();
        assert!(background_work_blocks_recovery(&snapshot, None));
        assert!(background_work_blocks_recovery(
            &snapshot,
            Some(Duration::ZERO)
        ));
        let expired = Some(LOST_TARGET_BACKGROUND_GRACE + Duration::from_secs(60));
        assert!(!background_work_blocks_recovery(&snapshot, expired));
        snapshot.reports_worker_pins = true;
        assert!(background_work_blocks_recovery(&snapshot, expired));
        snapshot.worker_pinned_background_tasks = Some(1);
        assert!(background_work_blocks_recovery(&snapshot, expired));
        snapshot.worker_pinned_background_tasks = Some(0);
        assert!(!background_work_blocks_recovery(&snapshot, None));
    }

    #[test]
    fn an_automatic_refusal_waits_instead_of_reporting_authority() {
        let automatic = authority_refusal(None, "; recovery remains fenced");
        assert_eq!(automatic, target_not_ready());
    }

    #[test]
    fn only_observed_idle_workers_may_replace_a_lost_target() {
        let idle = json!({"connected":true,"pending_prompts":[],"pending_current_turn":[],"waiting_configuration":false,
            "resetting":false,"worker":{"state":"running","current_turn_id":null,
            "pending_prompt_count":0,"drain_requested":false}});
        assert!(replaceable_worker(&idle));
        let mut cold = idle.clone();
        cold["worker"] = serde_json::Value::Null;
        assert!(replaceable_worker(&cold));
        for (field, value) in [
            ("current_turn_id", json!("turn-1")),
            ("pending_prompt_count", json!(1)),
            ("drain_requested", json!(true)),
            ("state", json!("starting")),
            ("state", json!("busy")),
            ("state", json!("unknown")),
        ] {
            let mut active = idle.clone();
            active["worker"][field] = value;
            assert!(!replaceable_worker(&active), "unsafe worker field {field}");
        }
        for (field, value) in [
            ("connected", json!(false)),
            ("pending_prompts", json!([{"written_to_connection":false}])),
            ("pending_current_turn", json!(["steer-one"])),
            ("waiting_configuration", json!(true)),
            ("resetting", json!(true)),
        ] {
            let mut active = idle.clone();
            active[field] = value;
            assert!(
                !replaceable_worker(&active),
                "unsafe delivery field {field}"
            );
        }
        assert!(!replaceable_worker(&json!({})));
    }

    async fn start_matrix_recovery_experiment(store: &Store, owner: &str, id: &str) -> String {
        use crate::store::experiments::{
            CommitProposalInput, CreateProposalInput, ExperimentActorKind, ExperimentPolicyFloors,
            ExperimentSpec, ProposalAction,
        };
        let spec: ExperimentSpec = serde_json::from_value(json!({
            "schema": 1,
            "id": id,
            "name": "Recovery Preflight Matrix Test",
            "layer": "matrix_mcp",
            "seed": "rec-seed",
            "preregistration": {
                "primary_metric": "mcp_calls_per_session",
                "planned_cells": [{ "provider": "codex", "model": "*" }]
            },
            "arms": [
                {
                    "id": "control",
                    "role": "control",
                    "weight_bps": 5000,
                    "overrides": { "matrix_mcp": { "surface_id": "legacy_hybrid" } }
                },
                {
                    "id": "treatment",
                    "role": "treatment",
                    "weight_bps": 5000,
                    "overrides": { "matrix_mcp": { "surface_id": "direct_v1" } }
                }
            ],
            "targeting": { "providers": ["codex"] }
        }))
        .unwrap();
        let floors = ExperimentPolicyFloors {
            enabled: true,
            max_active_experiments: 8,
            hard_min_sessions_per_arm: 5,
            hard_min_days: 1,
            hard_srm_alpha: 0.001,
        };
        let created = store
            .create_experiment(
                owner,
                &spec,
                floors,
                ExperimentActorKind::HumanUi,
                None,
                r#"{"kind":"human"}"#,
                None,
                "recovery test",
            )
            .await
            .unwrap();
        let prop = store
            .create_experiment_proposal(&CreateProposalInput {
                proposal_id: format!("prop-{id}"),
                experiment_id: created.id.clone(),
                owner_user_id: owner.into(),
                expected_revision: created.revision,
                spec_sha256: created.spec_sha256.clone(),
                transition_action: ProposalAction::Start,
                payload_json: "{}".into(),
                proposer_kind: ExperimentActorKind::HumanUi,
                proposer_session_id: None,
                origin_principal_json: r#"{"kind":"human"}"#.into(),
            })
            .await
            .unwrap();
        store
            .commit_experiment_proposal(&CommitProposalInput {
                proposal_id: prop.proposal_id,
                owner_user_id: owner.into(),
                approver_kind: ExperimentActorKind::HumanUi,
                operation_id: format!("op-{id}"),
                reason: "start".into(),
                floors,
            })
            .await
            .unwrap();
        created.id
    }

    #[tokio::test]
    async fn runtime_recovery_rejects_pre_62_machine_for_non_baseline_experiment_overrides() {
        use crate::machine_protocol::{
            EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION, WORKFLOWS_PROTOCOL_VERSION,
        };
        use crate::runtime_wire::ExperimentExtensionOverrides;
        use crate::store::experiments::{
            DebugPinRequest, EndpointReadiness, SessionEnrollmentInput,
        };

        let dir = tempfile::tempdir().unwrap();
        let url = format!(
            "sqlite:///{}?mode=rwc",
            dir.path().join("recovery.sqlite").display()
        );
        let store = Store::connect(&url, dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let owner = "0123456789abcdef0123456789abcdef";
        store
            .insert_user(&crate::store::ProductUser {
                id: owner.into(),
                username: "alice".into(),
                password_algo: "fixture".into(),
                password_hash: "unused".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
                disabled_at_ms: None,
            })
            .await
            .unwrap();

        let control = MachineControl::new(crate::service_identity::ServiceIdentity::fixture());
        let (tx_old, _rx_old) = mpsc::unbounded_channel();
        control.install(
            "runtime-old".into(),
            "epoch-old".into(),
            false,
            WORKFLOWS_PROTOCOL_VERSION,
            tx_old,
        );
        let (tx_new, _rx_new) = mpsc::unbounded_channel();
        control.install(
            "runtime-new".into(),
            "epoch-new".into(),
            false,
            EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION,
            tx_new,
        );

        let hub = Hub::new();
        // Baseline-equivalent overrides (including weaker 0.0.9 semver shim floor)
        // allow recovery on a protocol-61 runtime.
        for (sid, min_ver) in [
            ("sess-baseline", "0.1.0"),
            ("sess-baseline-weaker", "0.0.9"),
        ] {
            hub.set_session_experiment_overrides(
                sid,
                ExperimentExtensionOverrides {
                    cowboy_mcp_profile: Some("v1_current".into()),
                    cowboy_mcp_catalog_digest: Some(
                        crate::runtime_wire::CANONICAL_V1_CURRENT_CATALOG_DIGEST.into(),
                    ),
                    cowboy_mcp_min_shim_version: Some(min_ver.into()),
                    ..Default::default()
                },
            );
            assert!(
                ensure_runtime_recovery_supported(&control, &hub, &store, sid, "runtime-old", true)
                    .await
                    .unwrap()
                    .is_none(),
                "baseline overrides do not bind dispatch to the runtime connection"
            );
        }

        // Non-baseline Matrix Hub overrides fail closed on protocol 61 and pass on protocol 62.
        hub.set_session_experiment_overrides(
            "sess-direct",
            ExperimentExtensionOverrides {
                memory_surface_id: Some("direct_v1".into()),
                memory_mcp_path: Some("/mcp/direct".into()),
                ..Default::default()
            },
        );
        let err = ensure_runtime_recovery_supported(
            &control,
            &hub,
            &store,
            "sess-direct",
            "runtime-old",
            false,
        )
        .await
        .unwrap_err();
        assert!(err.contains("protocol 62"));
        ensure_runtime_recovery_supported(
            &control,
            &hub,
            &store,
            "sess-direct",
            "runtime-new",
            false,
        )
        .await
        .unwrap();

        // Durable non-baseline store assignment fails closed on protocol 61 even when
        // Hub cache is empty, and invalidates its admitted ConnectionToken on downgrade.
        let exp_id = start_matrix_recovery_experiment(&store, owner, "rec-exp-matrix-v1").await;
        let meta = crate::core::Hub::prepare_session(crate::core::SessionRegistration {
            id: "sess-durable-direct".into(),
            provider: "codex".into(),
            provider_account_id: Default::default(),
            provider_version: "1".into(),
            provider_generation_digest: "gen".into(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: "hawk".into(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: None,
            cwd: "/tmp".into(),
            title: "durable".into(),
            origin: crate::core::SessionOrigin::Web,
            system: false,
            owner_user_id: Some(owner.into()),
            owner_username: Some("alice".into()),
        });
        let mut readiness = std::collections::BTreeMap::new();
        readiness.insert(
            "matrix_mcp:legacy_hybrid".into(),
            EndpointReadiness::ready(),
        );
        readiness.insert("matrix_mcp:direct_v1".into(), EndpointReadiness::ready());
        let enrolled = store
            .insert_session_with_enrollment(
                &meta,
                Some(&SessionEnrollmentInput {
                    enabled: true,
                    endpoint_readiness: readiness,
                    debug_pin: Some(DebugPinRequest {
                        experiment_id: exp_id,
                        arm_id: "treatment".into(),
                    }),
                    ..Default::default()
                }),
            )
            .await
            .unwrap();
        assert_eq!(enrolled.len(), 1);
        let empty_hub = Hub::new();
        let durable_err = ensure_runtime_recovery_supported(
            &control,
            &empty_hub,
            &store,
            "sess-durable-direct",
            "runtime-old",
            false,
        )
        .await
        .unwrap_err();
        assert!(durable_err.contains("protocol 62"));
        let admitted_conn = ensure_runtime_recovery_supported(
            &control,
            &empty_hub,
            &store,
            "sess-durable-direct",
            "runtime-new",
            false,
        )
        .await
        .unwrap()
        .expect("direct assignment binds dispatch to the admitted runtime");
        assert!(
            ensure_runtime_connection_current(&control, &admitted_conn, None, "").is_ok(),
            "admitted protocol-62 connection remains valid until reconnect"
        );
        let (tx_downgraded, _rx_downgraded) = mpsc::unbounded_channel();
        control.install(
            "runtime-new".into(),
            "epoch-downgraded".into(),
            false,
            WORKFLOWS_PROTOCOL_VERSION,
            tx_downgraded,
        );
        assert_eq!(
            ensure_runtime_connection_current(
                &control,
                &admitted_conn,
                None,
                "; recovery remains fenced",
            ),
            Err(target_not_ready())
        );
    }

    #[tokio::test]
    async fn runtime_recovery_fails_closed_on_unverified_cowboy_mcp_and_incomplete_matrix_target() {
        use crate::machine_protocol::EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION;
        use crate::runtime_wire::ExperimentExtensionOverrides;
        use crate::store::experiments::{
            DebugPinRequest, EndpointReadiness, SessionEnrollmentInput,
        };

        let dir = tempfile::tempdir().unwrap();
        let url = format!(
            "sqlite:///{}?mode=rwc",
            dir.path().join("recovery-failclosed.sqlite").display()
        );
        let store = Store::connect(&url, dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let owner = "0123456789abcdef0123456789abcdef";
        store
            .insert_user(&crate::store::ProductUser {
                id: owner.into(),
                username: "alice".into(),
                password_algo: "fixture".into(),
                password_hash: "unused".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
                disabled_at_ms: None,
            })
            .await
            .unwrap();

        let control = MachineControl::new(crate::service_identity::ServiceIdentity::fixture());
        let (tx_new, _rx_new) = mpsc::unbounded_channel();
        control.install(
            "runtime-new".into(),
            "epoch-new".into(),
            false,
            EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION,
            tx_new,
        );

        let hub = Hub::new();
        hub.create_local_session(
            "sess-compact-codex".into(),
            "codex".into(),
            "/tmp".into(),
            "codex".into(),
            crate::core::SessionOrigin::Web,
            false,
        );
        hub.create_local_session(
            "sess-compact-agy".into(),
            "antigravity".into(),
            "/tmp".into(),
            "agy".into(),
            crate::core::SessionOrigin::Web,
            false,
        );
        for sid in ["sess-compact-codex", "sess-compact-agy"] {
            hub.set_session_experiment_overrides(
                sid,
                ExperimentExtensionOverrides {
                    cowboy_mcp_profile: Some("v2_compact".into()),
                    ..Default::default()
                },
            );
        }

        let codex_err = ensure_runtime_recovery_supported(
            &control,
            &hub,
            &store,
            "sess-compact-codex",
            "runtime-new",
            false,
        )
        .await
        .unwrap_err();
        assert!(codex_err.contains("unverified"), "unexpected: {codex_err}");

        let agy_err = ensure_runtime_recovery_supported(
            &control,
            &hub,
            &store,
            "sess-compact-agy",
            "runtime-new",
            false,
        )
        .await
        .unwrap_err();
        assert!(
            agy_err.contains("Execution target"),
            "unexpected: {agy_err}"
        );

        // Incomplete durable Matrix target row must fail closed even on protocol 62.
        let exp_id = start_matrix_recovery_experiment(&store, owner, "rec-exp-corrupt").await;
        let meta = crate::core::Hub::prepare_session(crate::core::SessionRegistration {
            id: "sess-corrupt-matrix".into(),
            provider: "codex".into(),
            provider_account_id: Default::default(),
            provider_version: "1".into(),
            provider_generation_digest: "gen".into(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: "hawk".into(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: None,
            cwd: "/tmp".into(),
            title: "corrupt".into(),
            origin: crate::core::SessionOrigin::Web,
            system: false,
            owner_user_id: Some(owner.into()),
            owner_username: Some("alice".into()),
        });
        let mut readiness = std::collections::BTreeMap::new();
        readiness.insert(
            "matrix_mcp:legacy_hybrid".into(),
            EndpointReadiness::ready(),
        );
        readiness.insert("matrix_mcp:direct_v1".into(), EndpointReadiness::ready());
        let enrolled = store
            .insert_session_with_enrollment(
                &meta,
                Some(&SessionEnrollmentInput {
                    enabled: true,
                    endpoint_readiness: readiness,
                    debug_pin: Some(DebugPinRequest {
                        experiment_id: exp_id,
                        arm_id: "treatment".into(),
                    }),
                    ..Default::default()
                }),
            )
            .await
            .unwrap();
        assert_eq!(enrolled.len(), 1);
        store
            .overwrite_session_experiment_target_json_for_test(
                "sess-corrupt-matrix",
                r#"{"surface_id":"legacy_hybrid"}"#,
            )
            .await
            .unwrap();

        let corrupt_err = ensure_runtime_recovery_supported(
            &control,
            &Hub::new(),
            &store,
            "sess-corrupt-matrix",
            "runtime-new",
            false,
        )
        .await
        .unwrap_err();
        assert!(
            corrupt_err.contains("invalid_experiment_surface_target"),
            "unexpected: {corrupt_err}"
        );
    }
}
