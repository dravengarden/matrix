//! Creation is a durable, non-runnable intent followed by one target-owned
//! preparation and a storage compare-and-set. Recovery reuses the same identity.

use super::super::{
    AppState, AuthenticatedProductRequest, SchedulingAuthentication, SessionCreationInheritance,
    product_session_owner, provider_accounts, resolve_machine_workspace,
    resolve_provider_generation_with_auth,
};
use super::environment;
use crate::core::Status;
use crate::execution_environment::{BindingV1, ExecutionBinding, PreparationV1};
use crate::machine_protocol::execution::{Action, ExecutorInventory, Refusal, Request, Response};
use crate::machine_protocol::{MachineCapacity, MachineWorkspace, PluginInventory};
use axum::{
    Json,
    extract::{Extension, Query, State},
    http::StatusCode,
    response::IntoResponse,
};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

use super::super::{
    folder_defaults,
    session_api::{apply_creation_settings, finalize_creation, new_session_id},
    session_births,
};
#[cfg(test)]
use cowboy_provider_sdk::ExecutionBehavior;

/// Recovery scans the same preparation set as the explicit scheduler. Hold
/// its slot while creating an inherited session so no recovery task can
/// begin between registration and settings initialization.
pub(in crate::server) struct InheritancePreparation {
    state: Arc<AppState>,
    slot: Slot,
    session_id: String,
}

/// Which of the sets of the Controller.
type Slot = fn(&AppState) -> &parking_lot::Mutex<std::collections::HashSet<String>>;

impl InheritancePreparation {
    pub(in crate::server) fn hold_required(
        state: &Arc<AppState>,
        slot: Slot,
        session_id: &str,
        required: bool,
    ) -> Result<Option<Self>, &'static str> {
        if !required {
            return Ok(None);
        }
        if !slot(state).lock().insert(session_id.to_owned()) {
            return Err("Session preparation is already running");
        }
        Ok(Some(Self {
            state: Arc::clone(state),
            slot,
            session_id: session_id.to_owned(),
        }))
    }
}

impl Drop for InheritancePreparation {
    fn drop(&mut self) {
        (self.slot)(&self.state).lock().remove(&self.session_id);
    }
}

async fn call(state: &AppState, machine_id: &str, action: Action) -> Result<Response, String> {
    state
        .machine_control
        .execution_request(
            machine_id,
            Request {
                service_id: state.service_id.clone(),
                machine_id: machine_id.to_owned(),
                action,
            },
        )
        .await
}

/// The same request on one exact connection, never a later one.
async fn call_on(
    state: &AppState,
    connection: &crate::machine_control::ConnectionToken,
    action: Action,
) -> Result<Response, String> {
    let request = Request {
        service_id: state.service_id.clone(),
        machine_id: connection.machine_id().to_owned(),
        action,
    };
    state
        .machine_control
        .execution_request_bound(connection, None, request)
        .await
}

pub async fn executor(state: &AppState, machine: &str) -> Result<ExecutorInventory, String> {
    match call(state, machine, Action::Inventory).await? {
        Response::Inventory {
            executor: Some(executor),
        } => Ok(executor),
        _ => Err("The selected environment has no compatible executor".into()),
    }
}

pub fn accepts(
    behavior: &cowboy_provider_sdk::ProviderBehaviorContract,
    executor: &ExecutorInventory,
) -> bool {
    behavior
        .execution
        .as_ref()
        .is_some_and(|contract| contract.accepts(executor.protocol, &executor.digest))
}

pub fn providers(machine: &crate::store::MachineRecord) -> Vec<PluginInventory> {
    machine
        .inventory
        .get("plugins")
        .or_else(|| machine.inventory.get("providers"))
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default()
}

#[derive(Default, Deserialize)]
pub struct AvailabilityQuery {
    runtime_machine_id: Option<String>,
    machine_id: Option<String>,
}

fn provider_compatible_with_pair(
    state: &AppState,
    provider: &str,
    generation: &super::super::ResolvedProviderGeneration,
    runtime: &str,
    target: &str,
    executor: Option<&ExecutorInventory>,
) -> bool {
    if state
        .provider_catalog
        .package(provider, &generation.version, &generation.digest)
        .is_some_and(|pkg| {
            pkg.manifest
                .runtime
                .check_execution_target(runtime, Some(target))
                .is_err()
        })
    {
        return false;
    }
    if runtime == target
        && super::super::colocated_preparation::requires_split(
            state,
            provider,
            runtime,
            Some((&generation.version, &generation.digest)),
        )
    {
        return false;
    }
    if super::super::colocated_preparation::direct_native(provider, runtime, target) {
        super::super::colocated_preparation::supports_generation(
            state,
            runtime,
            &generation.version,
            &generation.digest,
        )
    } else {
        executor.is_some_and(|executor| accepts(&generation.behavior, executor))
    }
}

pub async fn availability(
    State(state): State<Arc<AppState>>,
    Query(query): Query<AvailabilityQuery>,
) -> axum::response::Response {
    let policy = state.project_placement.snapshot();
    let default = policy.default_runtime_machine_id.as_deref();
    let runtime = query
        .runtime_machine_id
        .as_deref()
        .or(default)
        .unwrap_or("");
    let Some(target) = query.machine_id.as_deref() else {
        return Json(json!({"enabled":true,"default_runtime_machine_id":default})).into_response();
    };
    let machines = match &state.store {
        Some(store) => store.list_machines().await.unwrap_or_default(),
        None => Vec::new(),
    };
    let machine = machines
        .iter()
        .find(|machine| machine.id == runtime && !machine.revoked);
    let target_registered = machines
        .iter()
        .any(|machine| machine.id == target && !machine.revoked);
    let mut compatible = Vec::new();
    if policy.allows(runtime, target)
        && target_registered
        && state.runtime_router.connected(runtime)
        && let Some(machine) = machine
    {
        let executor = executor(&state, target).await.ok();
        let inventory = providers(machine);
        for installed in &inventory {
            if !state
                .supervisor
                .runtime_allowed(&installed.plugin_id, runtime)
            {
                continue;
            }
            if let Ok(generation) = resolve_provider_generation_with_auth(
                &state.provider_catalog,
                &state.plugin_catalog,
                &inventory,
                &installed.plugin_id,
                SchedulingAuthentication::Discovery,
            ) && provider_compatible_with_pair(
                &state,
                &installed.plugin_id,
                &generation,
                runtime,
                target,
                executor.as_ref(),
            ) {
                compatible.push(installed.plugin_id.clone());
            }
        }
    }
    Json(json!({"enabled":true, "default_runtime_machine_id":default,
        "runtime_machine_id":runtime, "machine_id":target, "providers":compatible}))
    .into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateRequest {
    #[serde(skip)]
    pub binding: Option<crate::server::agents::Binding>,
    #[serde(default)]
    context_sources: Vec<String>,
    #[serde(skip)]
    pub reserved_id: Option<String>,
    /// Only a native fork may keep its source's older auth generation.
    #[serde(skip)]
    pub retained_auth_generation: Option<u64>,
    #[serde(skip)]
    pub seed: session_births::Seed,
    #[serde(default)]
    provider: String,
    #[serde(default)]
    provider_account_id: Option<crate::provider_account::ProviderAccountId>,
    #[serde(default)]
    runtime_machine_id: String,
    #[serde(default)]
    machine_id: String,
    #[serde(default)]
    cwd: String,
    #[serde(default)]
    folder_id: Option<String>,
    #[serde(default)]
    preset: Option<String>,
    // Compatibility with Web/CLI releases that still send the toggle.
    #[serde(default, rename = "sol_delegation")]
    _sol_delegation: Option<bool>,
    #[serde(default)]
    origin: crate::core::SessionOrigin,
    #[serde(default)]
    initial_prompt: Option<String>,
}

pub async fn create(
    State(state): State<Arc<AppState>>,
    Extension(authenticated): Extension<AuthenticatedProductRequest>,
    inheritance: Option<Extension<SessionCreationInheritance>>,
    Json(mut request): Json<CreateRequest>,
) -> axum::response::Response {
    if !authenticated
        .principal
        .role
        .at_least(crate::admin::AdminRole::Operator)
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if let Err(error) = super::super::session_api::validate_creation_inheritance(
        &state,
        &authenticated,
        inheritance.as_deref(),
    ) {
        return (StatusCode::FORBIDDEN, error).into_response();
    }
    let has_initial_prompt = request
        .initial_prompt
        .as_ref()
        .is_some_and(|text| !text.trim().is_empty());
    let provider_account_id =
        match apply_create_defaults(&state, &authenticated.principal, &mut request).await {
            Ok(account) => account,
            Err(error) => return (StatusCode::CONFLICT, error).into_response(),
        };
    if let Some(refused) = super::super::agents::creation_refusal(
        &state,
        &authenticated,
        &request.provider,
        &provider_account_id,
    )
    .await
    {
        return refused;
    }
    if request.runtime_machine_id == request.machine_id
        && super::super::colocated_preparation::requires_split(
            &state,
            &request.provider,
            &request.runtime_machine_id,
            None,
        )
    {
        return (StatusCode::CONFLICT, "execution_target_required").into_response();
    }
    if creation_provider_fenced(&state.plugin_lifecycle_fences, &request) {
        return (
            StatusCode::CONFLICT,
            "Provider is changing on the selected Machine",
        )
            .into_response();
    }
    let session_id = request
        .reserved_id
        .clone()
        .unwrap_or_else(|| crate::server::session_create_replay::session_id(&state));
    request.reserved_id = Some(session_id.clone());
    let p10_guard =
        match super::super::session_create_replay::p10_gate_session_creation_for_runtime(
            &state,
            &authenticated.principal,
            &request.provider,
            &request.runtime_machine_id,
            &session_id,
        )
        .await
        {
            Ok(guard) => guard,
            Err(refusal) => return refusal.into_response(),
        };
    if let Err(refusal) = super::super::session_create_replay::p10_require_dispatched_now(
        &state,
        p10_guard.as_ref(),
        &session_id,
    )
    .await
    {
        return refusal.into_response();
    }
    let response = if super::super::colocated_preparation::direct_native(
        &request.provider,
        &request.runtime_machine_id,
        &request.machine_id,
    ) {
        create_colocated(
            &state,
            &authenticated,
            request,
            provider_account_id,
            inheritance.as_deref(),
        )
        .await
    } else {
        let binding = request.binding.clone();
        match create_checked(
            &state,
            &authenticated,
            request,
            provider_account_id,
            inheritance.as_deref(),
        )
        .await
        {
            Ok(meta) => (StatusCode::CREATED, Json(json!({
                "session_id":meta.id, "provider_version":meta.provider_version,
                "agent_id":binding.as_ref().map(|b|&b.id),"agent_revision":binding.as_ref().map(|b|b.revision),
                "initial_prompt_id": has_initial_prompt.then(|| format!("execution-initial:{}", meta.id)),
                "provider_generation_digest":meta.provider_generation_digest,
                "provider_auth_generation":meta.provider_auth_generation,
                "provider_account_id":meta.provider_account_id,
                "machine_id":meta.machine_id,"cwd":meta.cwd,"execution_binding":meta.execution_binding,
            }))).into_response(),
            Err(error) => (StatusCode::CONFLICT, error).into_response(),
        }
    };
    super::super::session_create_replay::p10_settle_session_creation(
        &state,
        p10_guard.as_ref(),
        &session_id,
        response.status(),
    )
    .await;
    response
}

/// The Provider runs on the runtime Machine. Split execution uses the target's
/// generic executor, not its Provider installation. Colocated Antigravity
/// still checks its execution-side Provider because both Machine IDs coincide.
fn creation_provider_fenced(
    fences: &super::super::PluginLifecycleFences,
    request: &CreateRequest,
) -> bool {
    fences
        .read()
        .contains_key(&(request.runtime_machine_id.clone(), request.provider.clone()))
}

/// The explicit execution creation endpoint also supports a colocated
/// Antigravity choice. It uses the same account-aware registration and t1
/// driver as POST /api/sessions, never allocating a remote runtime entry.
async fn create_colocated(
    state: &Arc<AppState>,
    authenticated: &AuthenticatedProductRequest,
    request: CreateRequest,
    account: crate::provider_account::ProviderAccountId,
    inheritance: Option<&SessionCreationInheritance>,
) -> axum::response::Response {
    use super::super::{NewSessionRequest, session_api::create_machine_session};
    if !state
        .supervisor
        .runtime_allowed(&request.provider, &request.runtime_machine_id)
    {
        return (
            StatusCode::CONFLICT,
            "Provider policy does not permit this runtime Machine",
        )
            .into_response();
    }
    let session_id = request
        .reserved_id
        .unwrap_or_else(|| crate::server::session_create_replay::session_id(state));
    let initial_prompt_id = request
        .initial_prompt
        .as_ref()
        .filter(|text| !text.trim().is_empty())
        .map(|_| format!("initial:{session_id}"));
    let binding = request.binding.clone();
    let cwd = Some(request.cwd);
    let req = NewSessionRequest {
        agent_id: None,
        agent_revision: None,
        overrides: serde_json::Value::Null,
        binding: request.binding,
        provider: request.provider,
        provider_account_id: Some(account.clone()),
        machine_id: request.machine_id,
        runtime_machine_id: Some(request.runtime_machine_id),
        cwd: cwd.clone(),
        folder_id: request.folder_id,
        preset: request.preset,
        sol_delegation: None,
        defer_sol_delegation_snapshot: false,
        system: false,
        origin: request.origin,
        initial_prompt: request.initial_prompt,
        context_sources: request.context_sources,
        reserved_id: None,
        retained_auth_generation: request.retained_auth_generation,
        seed: request.seed,
    };
    let response = create_machine_session(
        state,
        authenticated,
        req,
        session_id.clone(),
        cwd,
        account,
        inheritance,
    )
    .await;
    if !response.status().is_success() {
        return response;
    }
    let Some(info) = state.hub.session_info(&session_id) else {
        return (
            StatusCode::CONFLICT,
            "Session was removed during preparation",
        )
            .into_response();
    };
    let meta = info.meta;
    (
        StatusCode::CREATED,
        Json(json!({
            "session_id":meta.id, "provider_version":meta.provider_version,
            "agent_id":binding.as_ref().map(|b|&b.id),"agent_revision":binding.as_ref().map(|b|b.revision),
            "initial_prompt_id":initial_prompt_id,
            "provider_generation_digest":meta.provider_generation_digest,
            "provider_auth_generation":meta.provider_auth_generation,
            "provider_account_id":meta.provider_account_id,
            "machine_id":meta.machine_id,"cwd":meta.cwd,"execution_binding":meta.execution_binding,
        })),
    )
        .into_response()
}

impl CreateRequest {
    fn admitted_values(
        &self,
        state: &AppState,
        generation: &super::super::ResolvedProviderGeneration,
    ) -> Result<std::collections::BTreeMap<String, String>, String> {
        folder_defaults::admitted_preset(
            state,
            &self.provider,
            self.preset.as_deref(),
            self.binding.as_ref(),
            generation,
        )
    }
}

fn validate_pair(state: &AppState, request: &CreateRequest) -> Result<(), String> {
    if !state
        .supervisor
        .runtime_allowed(&request.provider, &request.runtime_machine_id)
    {
        return Err("Provider policy does not permit this runtime Machine".into());
    }
    if !state
        .project_placement
        .snapshot()
        .allows(&request.runtime_machine_id, &request.machine_id)
    {
        return Err("Machine policy does not permit this runtime and project placement".into());
    }
    if request.runtime_machine_id == request.machine_id
        || request.runtime_machine_id == "local"
        || request.machine_id == "local"
    {
        return Err("Select distinct enrolled runtime and execution Machines".into());
    }
    Ok(())
}

fn is_draining(machine: &crate::store::MachineRecord) -> bool {
    let capacity = machine.inventory.get("capacity").cloned();
    serde_json::from_value::<MachineCapacity>(capacity.unwrap_or_default())
        .unwrap_or_default()
        .draining
}

/// The preparation begins when `preparing` no longer holds its place.
fn preparation(
    state: &Arc<AppState>,
    session_id: &str,
    preparing: Option<InheritancePreparation>,
) -> impl FnOnce() + Send + use<> {
    let (state, session_id) = (Arc::clone(state), session_id.to_owned());
    move || {
        drop(preparing);
        schedule(&state, &session_id);
    }
}

async fn create_checked(
    state: &Arc<AppState>,
    authenticated: &AuthenticatedProductRequest,
    request: CreateRequest,
    provider_account_id: crate::provider_account::ProviderAccountId,
    inheritance: Option<&SessionCreationInheritance>,
) -> Result<crate::core::SessionMeta, String> {
    validate_pair(state, &request)?;
    let store = state.store.as_ref().ok_or("Machine registry unavailable")?;
    let machines = store
        .list_machines()
        .await
        .map_err(|_| "Machine registry unavailable")?;
    let runtime = machines
        .iter()
        .find(|machine| machine.id == request.runtime_machine_id && !machine.revoked)
        .ok_or("Unknown runtime Machine")?;
    let target = machines
        .iter()
        .find(|machine| machine.id == request.machine_id && !machine.revoked)
        .ok_or("Unknown execution Machine")?;
    if !state.runtime_router.connected(&runtime.id) || !state.runtime_router.connected(&target.id) {
        return Err("Both Machines must be connected before creating this session".into());
    }
    if is_draining(runtime) {
        return Err("Runtime Machine is draining".into());
    }
    let workspaces: Vec<MachineWorkspace> = serde_json::from_value(
        target
            .inventory
            .get("workspaces")
            .cloned()
            .unwrap_or_default(),
    )
    .unwrap_or_default();
    let workspace = if request.folder_id.is_some() {
        folder_defaults::workspace(&workspaces, Some(&request.cwd))?
    } else {
        resolve_machine_workspace(&workspaces, Some(&request.cwd))?
    };
    let mut generation = provider_accounts::registration::generation(
        &state.accounts,
        &providers(runtime),
        &request.provider,
        &authenticated.principal.user_id,
        &provider_account_id,
        &runtime.id,
    )
    .await?;
    let scheduling_generation = generation.auth_generation;
    if let Some(retained) = request.retained_auth_generation {
        provider_accounts::registration::retain_auth_generation(
            &mut generation,
            &provider_account_id,
            retained,
        )?;
    }
    let configuration = request.admitted_values(state, &generation)?;
    let executor = executor(state, &target.id).await?;
    if !accepts(&generation.behavior, &executor) {
        return Err("This installed Provider cannot run tools in the selected environment".into());
    }
    let session_id = new_session_id(
        state,
        authenticated,
        request.reserved_id,
        request.initial_prompt.as_deref(),
    );
    let mut registration = state.supervisor.prepare_session_on_with_id(
        &session_id,
        &request.provider,
        None,
        request.origin,
        false,
        crate::supervisor::SessionPlacement {
            machine_id: &runtime.id,
            workspace: Some(workspace),
            execution_binding: None,
        },
        crate::supervisor::ProviderGeneration {
            account_id: Some(&provider_account_id),
            version: &generation.version,
            digest: &generation.digest,
            auth_generation: generation.auth_generation,
            behavior: Some(&generation.behavior),
        },
        product_session_owner(
            state.product_auth_enabled || request.binding.is_some(),
            &authenticated.principal,
        ),
    )?;
    let preparing = InheritancePreparation::hold_required(
        state,
        |state| &state.execution_preparations,
        &session_id,
        inheritance.is_some() || authenticated.caller.is_person(),
    )?;
    let _publication = state.hub.defer_session_publication(&session_id);
    crate::server::agents::policy::reserve(
        state,
        &registration,
        request.binding.as_ref(),
        request.preset.as_deref(),
        inheritance.map(|i| (i.source_session_id.as_str(), i.delegated)),
        crate::server::agents::CallerKind::of(authenticated),
        Some((
            &authenticated.principal,
            request.folder_id.as_deref(),
            Some(target.id.as_str()),
        )),
    )
    .await?;
    let (intent, binding) = prepare_runtime_binding(
        state,
        &session_id,
        &runtime.id,
        &target.id,
        workspace,
        executor.digest,
    )
    .await?;
    registration.cwd = intent.runtime.cwd;
    registration.title = format!("{} · {}", registration.provider, registration.cwd);
    registration.execution_binding = Some(binding);
    super::super::session_context::initialize_with_prompt(
        state,
        &authenticated.principal,
        &session_id,
        request.context_sources,
        request
            .initial_prompt
            .as_ref()
            .filter(|text| !text.trim().is_empty())
            .map(|_| format!("execution-initial:{session_id}")),
        request.initial_prompt.as_deref(),
    )
    .await?;
    let birth = session_births::plan(
        state,
        session_births::New {
            registration: &registration,
            configuration: &configuration,
            inheritance,
            caller: &authenticated.caller,
            prompt: request.initial_prompt.as_deref(),
            message: format!("execution-initial:{session_id}"),
            seed: &request.seed,
        },
    )
    .await?;
    provider_accounts::registration::register(&state.accounts, registration, scheduling_generation)
        .await?;
    crate::server::agents::persist(
        state,
        &authenticated.principal.user_id,
        &session_id,
        request.binding.as_ref(),
    )
    .await?;
    apply_creation_settings(
        state,
        &authenticated.principal,
        &session_id,
        request.folder_id.as_deref(),
        configuration,
        inheritance,
    )
    .await?;
    if birth.is_none() {
        crate::server::session_maintenance::queue_initial_prompt(
            &state.hub,
            &session_id,
            request.initial_prompt,
            format!("execution-initial:{session_id}"),
            &authenticated.caller,
        );
    }
    finalize_creation(state, &authenticated.principal, &session_id).await?;
    session_births::finish(birth, preparation(state, &session_id, preparing)).await;
    state
        .hub
        .session_info(&session_id)
        .map(|info| info.meta)
        .ok_or_else(|| "Session was removed during preparation".into())
}

/// Reserve the private runtime entry before the durable registration.
async fn prepare_runtime_binding(
    state: &AppState,
    session_id: &str,
    runtime_id: &str,
    target_id: &str,
    workspace: &MachineWorkspace,
    executor_digest: String,
) -> Result<(PreparationV1, ExecutionBinding), String> {
    let Response::RuntimePrepared { runtime: location } = call(
        state,
        runtime_id,
        Action::PrepareRuntime {
            session_id: session_id.to_owned(),
        },
    )
    .await?
    else {
        return Err("Runtime Machine could not prepare a private session entry".into());
    };
    if location.machine_id != runtime_id {
        return Err("Runtime placement changed during preparation".into());
    }
    let intent = PreparationV1 {
        schema: 1,
        phase: "preparing".into(),
        runtime: location,
        machine_id: target_id.to_owned(),
        workspace_id: workspace.id.clone(),
        source_path: workspace.canonical_path.clone(),
        executor_digest,
    };
    intent.validate()?;
    let binding = ExecutionBinding::from_record(
        serde_json::to_value(&intent).map_err(|_| "Invalid execution preparation")?,
    );
    Ok((intent, binding))
}

/// Fills unset Provider, Machines, project and preset from the directory
/// defaults and resolves the Provider account the session will use.
async fn apply_create_defaults(
    state: &Arc<AppState>,
    principal: &crate::product_auth::ProductPrincipal,
    request: &mut CreateRequest,
) -> Result<crate::provider_account::ProviderAccountId, String> {
    use super::super::folder_defaults::{self, value};
    use crate::session_folders::defaults::DefaultKey;
    super::super::session_context::validate_sources(state, principal, &request.context_sources)?;
    let defaults = folder_defaults::resolve(state, principal, request.folder_id.as_deref())?;
    let provider_overridden = !request.provider.is_empty();
    if request.provider.is_empty() {
        request.provider =
            value(&defaults, DefaultKey::Provider).unwrap_or_else(|| "claude-code".into());
    }
    let provider_account_id = super::super::provider_accounts::resolve_for_create(
        &state.accounts,
        &principal.user_id,
        &request.provider,
        request.provider_account_id.as_ref(),
    )
    .await
    .map_err(str::to_owned)?;
    if request.machine_id.is_empty() {
        request.machine_id = value(&defaults, DefaultKey::Machine).unwrap_or_default();
    }
    if request.runtime_machine_id.is_empty() {
        request.runtime_machine_id = value(&defaults, DefaultKey::RuntimeMachine)
            .or_else(|| {
                state
                    .project_placement
                    .snapshot()
                    .default_runtime_machine_id
                    .clone()
            })
            .unwrap_or_default();
    }
    if request.cwd.is_empty() {
        request.cwd = value(&defaults, DefaultKey::Project).unwrap_or_default();
    }
    if request.folder_id.is_some() && (request.machine_id.is_empty() || request.cwd.is_empty()) {
        if request.cwd.is_empty() && defaults.values.get(&DefaultKey::Project) == Some(&None) {
            return Err(
                "This directory has no project binding; select a project explicitly".into(),
            );
        }
        (request.machine_id, request.cwd) = folder_defaults::default_workspace(
            state,
            (!request.machine_id.is_empty()).then_some(request.machine_id.as_str()),
            (!request.cwd.is_empty()).then_some(request.cwd.as_str()),
        )
        .await?;
    }
    if request.preset.is_none() && request.binding.is_none() {
        request.preset =
            folder_defaults::inherited_preset(&request.provider, &defaults, provider_overridden);
    }
    Ok(provider_account_id)
}

/// Re-prepare a session whose last preparation failed permanently, on an
/// explicit send or Reload. Returns `false` when it has no such failure.
pub fn retry_blocked(state: &Arc<AppState>, session_id: &str) -> bool {
    let Some(info) = state.hub.session_info(session_id) else {
        return false;
    };
    if info.meta.status != Status::Crashed
        || info
            .meta
            .execution_binding
            .as_ref()
            .and_then(ExecutionBinding::preparation)
            .is_none()
    {
        return false;
    }
    state.hub.set_status(
        session_id,
        Status::Starting,
        Some("Preparing the workspace".to_owned()),
    );
    schedule(state, session_id);
    true
}

/// Retries transient preparation failures. A permanent failure holds the
/// session `Crashed` until [`retry_blocked`], so it cannot loop.
pub fn start_recovery(state: &Arc<AppState>) {
    let state = Arc::downgrade(state);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(15)).await;
            let Some(state) = state.upgrade() else {
                return;
            };
            if *state.shutdown.borrow() {
                return;
            }
            for meta in state.hub.session_list() {
                if meta.status != Status::Crashed
                    && meta
                        .execution_binding
                        .as_ref()
                        .and_then(ExecutionBinding::preparation)
                        .is_some()
                {
                    schedule(&state, &meta.id);
                }
            }
        }
    });
}

pub(crate) fn schedule(state: &Arc<AppState>, session_id: &str) {
    if state.execution_closures.lock().contains_key(session_id) {
        return;
    }
    if !state
        .execution_preparations
        .lock()
        .insert(session_id.to_owned())
    {
        return;
    }
    let state = Arc::clone(state);
    let session_id = session_id.to_owned();
    tokio::spawn(async move {
        if let Err(error) = state
            .hub
            .ensure_resident(&session_id, "execution_mutation")
            .await
        {
            tracing::warn!(%error, "execution preparation hydration failed");
            state.execution_preparations.lock().remove(&session_id);
            return;
        }
        let prepared = prepare(&state, &session_id).await;
        if prepared.is_ok() {
            let skip_mcp_defaults = state.hub.session_info(&session_id).is_some_and(|info| {
                info.meta.is_orchestrated_child()
                    && !info
                        .meta
                        .subagent_policy
                        .as_ref()
                        .is_some_and(|policy| policy.enable_mcp_tools)
                    && !info
                        .meta
                        .swarm_policy
                        .as_ref()
                        .is_some_and(|policy| policy.enable_mcp_tools)
            });
            if !skip_mcp_defaults {
                super::super::mcp_bindings::defaults::apply(&state, &session_id).await;
            }
        }
        if let Err(failure) = prepared
            && !state.execution_closures.lock().contains_key(&session_id)
            && let Some(info) = state.hub.session_info(&session_id)
        {
            if failure.retryable {
                // Stay `Starting` for the recovery loop. Each status write is
                // a durable lifecycle event, so a retry does not repeat one.
                tracing::warn!(
                    session = %session_id,
                    error = %failure.message,
                    "execution preparation will be retried"
                );
            } else if info.meta.status != Status::Crashed {
                // A queued prompt stays queued for an explicit send or Reload;
                // a retained wait would re-dispatch it every two seconds.
                super::super::session_maintenance::clear_wait(&state.hub, &session_id);
                state.hub.set_status(
                    &session_id,
                    Status::Crashed,
                    Some(format!(
                        "{} This session is retained; send a message or reload it to try again.",
                        failure.message
                    )),
                );
            }
        }
        state.execution_preparations.lock().remove(&session_id);
    });
}

/// Why a preparation failed. Only a retryable failure (the Machine or its
/// connection is not ready, capacity is full) is repeated automatically.
#[derive(Debug, PartialEq, Eq)]
struct Failure {
    message: String,
    retryable: bool,
}

impl Failure {
    fn permanent(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retryable: false,
        }
    }
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self {
            message,
            retryable: true,
        }
    }
}

impl From<environment::SelectError> for Failure {
    fn from(error: environment::SelectError) -> Self {
        Self {
            retryable: matches!(error, environment::SelectError::NotReady(_)),
            message: error.into_message(),
        }
    }
}

impl From<&str> for Failure {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

/// Fail closed if a durable Tier B subagent child or write-capable Swarm worker
/// did not receive an isolated Git worktree distinct from its parent/coordinator.
fn verify_orchestrated_child_isolation(
    state: &AppState,
    session_id: &str,
    meta: &cowboy::core::SessionMeta,
    binding: &BindingV1,
) -> Result<(), Failure> {
    let parent_id = if let Some(parent_id) = meta.subagent_parent_id.as_deref() {
        Some(parent_id)
    } else if meta
        .swarm_policy
        .as_ref()
        .is_some_and(|p| p.enable_write_tools)
    {
        meta.swarm_coordinator_id.as_deref()
    } else if meta
        .workflow_agent_policy
        .as_ref()
        .is_some_and(|p| p.enable_write_tools)
    {
        meta.workflow_parent_id.as_deref()
    } else {
        None
    };
    let Some(parent_id) = parent_id else {
        return Ok(());
    };
    let parent_cwd = state.hub.session_info(parent_id).and_then(|parent| {
        parent
            .meta
            .execution_binding
            .as_ref()
            .and_then(|b| b.decode().ok())
            .map(|b| b.workspace.cwd)
            .or(Some(parent.meta.cwd))
    });
    if !binding.workspace.is_isolated_for(session_id)
        || parent_cwd.as_deref() == Some(binding.workspace.cwd.as_str())
    {
        return Err(Failure::permanent(
            "workspace_not_isolated: orchestrated child requires an isolated Git worktree.",
        ));
    }
    Ok(())
}

/// The keeper that `Prepare` starts reads this selection once. An override
/// returns the connection that accepted it: another one may lead to a release
/// that would start the keeper without it.
async fn select_environment(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    intent: &PreparationV1,
) -> Result<Option<crate::machine_control::ConnectionToken>, Failure> {
    let machine = &intent.machine_id;
    let connection = state.machine_control.operation_connection(machine)?;
    let Some(action) = environment::selection(state, meta, machine, &intent.workspace_id).await?
    else {
        return Ok(None);
    };
    let overrides = matches!(
        &action,
        Action::SelectEnvironment { selection, .. } if !selection.overridden().is_empty()
    );
    environment::selected(call_on(state, &connection, action).await?)?;
    Ok(overrides.then_some(connection))
}

async fn prepare(state: &AppState, session_id: &str) -> Result<(), Failure> {
    let info = state
        .hub
        .session_info(session_id)
        .ok_or("Session removed")?;
    let expected = info
        .meta
        .execution_binding
        .clone()
        .ok_or("No execution preparation")?;
    let intent = expected.preparation().ok_or("No execution preparation")?;
    let store = state
        .store
        .as_ref()
        .ok_or("Execution preparation requires durable storage")?;
    // The ordinary Hub writer owns insertion. Wait for that exact intent to be
    // durable before allocating any target worktree or process.
    let mut durable = false;
    for _ in 0..50 {
        if store
            .execution_binding_matches(session_id, expected.record())
            .await
            .map_err(|_| "Cannot verify durable execution preparation")?
        {
            durable = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    if !durable {
        return Err("Execution preparation has not reached durable storage".into());
    }
    // A fork or continuation starts from its source's worktree state.
    let base_session_id = crate::session_context::workspace_base(&state.hub, session_id);
    let include_uncommitted =
        crate::session_context::workspace_include_uncommitted(&state.hub, session_id);
    // An older Machine would start from the default branch.
    if base_session_id.is_some()
        && !state.machine_control.machine_supports(
            &intent.machine_id,
            crate::machine_protocol::NATIVE_FORK_PROTOCOL_VERSION,
        )
    {
        return Err(Failure::permanent(format!(
            "Machine {} must be updated before it can prepare this workspace.",
            intent.machine_id
        )));
    }
    if base_session_id.is_some()
        && include_uncommitted == Some(false)
        && !state.machine_control.machine_supports(
            &intent.machine_id,
            crate::machine_protocol::FORK_WORKSPACE_MODE_PROTOCOL_VERSION,
        )
    {
        return Err(Failure::permanent(format!(
            "Machine {} must be updated before it can fork from committed HEAD without uncommitted changes.",
            intent.machine_id
        )));
    }
    let selected = select_environment(state, &info.meta, &intent).await?;
    let action = Action::Prepare {
        session_id: session_id.into(),
        workspace_id: intent.workspace_id.clone(),
        runtime: intent.runtime.clone(),
        base_session_id,
        include_uncommitted: (include_uncommitted == Some(false)).then_some(false),
    };
    let response = match selected {
        Some(connection) => call_on(state, &connection, action).await?,
        None => call(state, &intent.machine_id, action).await?,
    };
    let binding = prepared_response(session_id, &intent.machine_id, response)?;
    let mut resolved_source = None;
    if !intent.accepts(&binding) {
        let mut alias_intent = intent.clone();
        alias_intent
            .source_path
            .clone_from(&binding.workspace.source_path);
        if intent.validate().is_err() || !alias_intent.accepts(&binding) {
            return Err(Failure::permanent(
                "Prepared environment no longer matches the selected workspace or executor.",
            ));
        }
        // Never canonicalize a remote Machine's paths on the Controller or
        // weaken the binding comparison. The Machine's existing discovery
        // operation resolves the selected source; Prepare already verified
        // its retained contract and live keeper. Keep that binding intact.
        let discovered = state
            .machine_control
            .project_request(
                &intent.machine_id,
                crate::machine_protocol::projects::Request::Discover {
                    root: intent.source_path.clone(),
                },
            )
            .await?;
        if discovered.get("root").and_then(serde_json::Value::as_str)
            != Some(binding.workspace.source_path.as_str())
        {
            return Err(Failure::permanent(
                "Prepared environment no longer matches the selected workspace or executor.",
            ));
        }
        resolved_source = Some(binding.workspace.source_path.clone());
    }
    verify_orchestrated_child_isolation(state, session_id, &info.meta, &binding)?;
    let prepared = ExecutionBinding::from_record(
        serde_json::to_value(binding).map_err(|_| "Invalid execution binding")?,
    );
    let current = state
        .hub
        .session_info(session_id)
        .ok_or("Session removed")?;
    if current.meta.execution_binding.as_ref() != Some(&expected) {
        return Err("Session preparation changed".into());
    }
    let mut candidate = current.meta;
    candidate.execution_binding = Some(prepared.clone());
    candidate.require_runtime_launch()?;
    if !store
        .commit_execution_binding(session_id, expected.record(), prepared.record())
        .await
        .map_err(|_| "Cannot commit execution environment")?
    {
        return Err("Durable session preparation changed".into());
    }
    let closures = state.execution_closures.lock();
    if closures.contains_key(session_id) {
        return Err("Execution environment is closing".into());
    }
    state
        .supervisor
        .finish_session_preparation(session_id, |hub| {
            hub.accept_execution_binding(
                session_id,
                &expected,
                prepared,
                resolved_source.as_deref(),
            )
        })
        .map_err(Failure::from)
}

fn prepared_response(
    session_id: &str,
    machine_id: &str,
    response: Response,
) -> Result<BindingV1, Failure> {
    match response {
        Response::Prepared { binding } => Ok(binding),
        Response::EnvironmentRefused { refused } => Err(Failure::permanent(format!(
            "The execution environment was refused: {refused} ({machine_id})."
        ))),
        Response::Refused { reason } => {
            // Retain the closed, content-free Machine reason. Debug on Response
            // intentionally hides its payload, so logging that alone loses it.
            tracing::warn!(
                session = session_id,
                machine = machine_id,
                ?reason,
                "execution preparation refused"
            );
            let detail = match reason {
                Refusal::Unavailable => "The execution Machine is not ready",
                Refusal::InvalidRequest => "The execution Machine rejected the preparation request",
                Refusal::IdentityMismatch => {
                    "The execution environment does not match the selected workspace or runtime"
                }
                Refusal::WorkspaceUnavailable => "The selected workspace could not be prepared",
                Refusal::EnvironmentLost => "The execution environment could not be verified",
                Refusal::PreparationFailed => "The execution Machine could not finish preparation",
                Refusal::Capacity => "The execution Machine has reached its environment capacity",
            };
            Err(Failure {
                message: format!("{detail} ({machine_id})."),
                retryable: super::recovery::transient(reason),
            })
        }
        other => {
            tracing::warn!(
                session = session_id,
                machine = machine_id,
                response = ?other,
                "unexpected execution preparation response"
            );
            Err(Failure::permanent(format!(
                "The execution Machine returned an unexpected preparation response ({machine_id})."
            )))
        }
    }
}

/// Removing the runtime alone cannot prove remote jobs stopped. Retain the
/// visible session on missing receipts, so the user can repeat the same close.
pub fn delete(state: &AppState, session_id: &str) -> Result<(), String> {
    if state.hub.agent_advance_reserved(session_id) {
        return Err("session agent advance is pending".into());
    }
    let info = state
        .hub
        .session_info(session_id)
        .ok_or("Session no longer exists")?;
    if info.meta.is_orchestrated_child() {
        return Err("orchestrated child sessions are managed by their parent session".into());
    }
    let record = info
        .meta
        .execution_binding
        .ok_or("No execution environment")?;
    let (machine, action) = if let Some(preparation) = record.preparation() {
        (
            preparation.machine_id.clone(),
            Action::AbandonPreparation {
                session_id: session_id.to_owned(),
                preparation: Box::new(preparation),
            },
        )
    } else {
        let binding = record.decode().map_err(|_| "This execution binding is not understood; retain the session until its original environment can be stopped")?;
        (
            binding.environment.machine_id.clone(),
            Action::Close {
                session_id: session_id.to_owned(),
                binding: Box::new(binding),
            },
        )
    };
    let lifecycle = {
        let mut maintenance = state.execution_closures.lock();
        match maintenance.entry(session_id.to_owned()) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                let lifecycle = state.hub.reserve_execution_maintenance(session_id)?;
                entry.insert(super::Maintenance::Close);
                lifecycle
            }
            std::collections::hash_map::Entry::Occupied(entry)
                if *entry.get() == super::Maintenance::Close =>
            {
                return Ok(());
            }
            _ => {
                return Err(
                    "Execution recovery is in progress; retain the session until it completes"
                        .into(),
                );
            }
        }
    };
    state.supervisor.delete_session(session_id);
    // The Machine stop can outlive any client acknowledgement deadline, for
    // example while its broker connection is reconnecting.
    state.hub.set_closing(session_id, true);
    let request = Request {
        service_id: state.service_id.clone(),
        machine_id: machine.clone(),
        action,
    };
    let control = Arc::clone(&state.machine_control);
    let supervisor = Arc::clone(&state.supervisor);
    let hub = state.hub.clone();
    let closures = Arc::clone(&state.execution_closures);
    let bg_store = state.store.clone();
    let bg_coord = Arc::clone(&state.background_commands);
    let wf_service_id = state.service_id.clone();
    let session_id = session_id.to_owned();
    tokio::spawn(async move {
        let _lifecycle = lifecycle;
        // Stop and confirm active Target workflows and workflow child agents
        // BEFORE closing the parent's execution environment so live workflow
        // and `inherit` child worktree access is fenced first.
        let wf_stopped = crate::server::workflows::stop_for_session_delete(
            bg_store.as_ref(),
            &control,
            &supervisor,
            &hub,
            &wf_service_id,
            &session_id,
        )
        .await;
        let exec_closed = if wf_stopped {
            matches!(
                control.execution_request(&machine, request).await,
                Ok(Response::Closed)
            )
        } else {
            false
        };
        let bg_stopped = crate::server::background_commands::stop_for_session_delete(
            bg_store.as_ref(),
            &control,
            &bg_coord,
            &session_id,
        )
        .await;
        if let Some(store) = bg_store.as_ref() {
            let now_ms = chrono::Utc::now().timestamp_millis();
            let _ = store
                .mark_all_subagents_stopping_for_parent(&session_id, now_ms)
                .await;
        }
        if wf_stopped && exec_closed && bg_stopped {
            supervisor.delete_session(&session_id);
            hub.delete_session(&session_id);
        } else if hub
            .ensure_resident(&session_id, "execution_mutation")
            .await
            .is_ok()
        {
            hub.set_status(&session_id, Status::Crashed, Some("Remote environment stop is unconfirmed. The session and worktree are retained; retry deletion when the environment is reachable.".into()));
        }
        closures.lock().remove(&session_id);
        // Release the closure first so a retry prompted by this edge is accepted.
        hub.set_closing(&session_id, false);
    });
    Ok(())
}

/// Synchronously drive Machine `Close`/`AbandonPreparation`, stop the child
/// worker, and commit durable soft-deletion (`deleted_at`) for a Tier B
/// subagent child. Returns `true` ONLY when both Machine confirmation (or
/// proven absence of any remote preparation/binding) AND durable `deleted_at`
/// commit have succeeded.
pub(crate) async fn close_and_delete_confirmed(state: &Arc<AppState>, session_id: &str) -> bool {
    let Ok(_lifecycle) = state.hub.reserve_execution_maintenance(session_id) else {
        return false;
    };
    let maybe_info = state.hub.session_info(session_id);
    if let Some(info) = maybe_info {
        let maybe_action = match info.meta.execution_binding.as_ref() {
            None => None,
            Some(record) => {
                if let Some(preparation) = record.preparation() {
                    Some((
                        preparation.machine_id.clone(),
                        Action::AbandonPreparation {
                            session_id: session_id.to_owned(),
                            preparation: Box::new(preparation),
                        },
                    ))
                } else if let Ok(binding) = record.decode() {
                    Some((
                        binding.environment.machine_id.clone(),
                        Action::Close {
                            session_id: session_id.to_owned(),
                            binding: Box::new(binding),
                        },
                    ))
                } else {
                    // Fail closed on undecodable execution_binding: keep unconfirmed
                    // rather than falsely confirming cleanup of an unknown remote resource.
                    tracing::warn!(
                        session = %session_id,
                        "undecodable execution_binding blocks confirmed child cleanup"
                    );
                    return false;
                }
            }
        };
        state.hub.set_closing(session_id, true);
        if let Some((machine, action)) = maybe_action {
            let request = Request {
                service_id: state.service_id.clone(),
                machine_id: machine.clone(),
                action,
            };
            let closed = matches!(
                state
                    .machine_control
                    .execution_request(&machine, request)
                    .await,
                Ok(Response::Closed)
            );
            if !closed {
                state.hub.set_closing(session_id, false);
                return false;
            }
        }
        state.supervisor.delete_session(session_id);
        state.hub.delete_session(session_id);
    } else if state.supervisor.has_live_worker(session_id) {
        state.supervisor.delete_session(session_id);
    }
    if let Some(store) = state.store.as_ref()
        && let Err(error) = store.delete_session(session_id).await
    {
        tracing::warn!(session = %session_id, %error, "subagent durable delete_session failed");
        return false;
    }
    true
}

#[cfg(test)]
mod preparation_tests {
    use super::*;

    #[tokio::test]
    async fn split_inherited_alias_keeps_null_preset_over_folder_default() -> anyhow::Result<()> {
        use crate::server::{agents, capability_exposure::test_support::OWNER_ID, peer_notices};
        use crate::session_folders::defaults::DefaultKey;
        let fixture = peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let (account, _, preset) = agents::tests_support::legacy_variant(state).await?;
        agents::startup(state).await;
        let binding = agents::legacy(state, OWNER_ID, "codex", Some(&account), None)
            .await
            .unwrap();
        assert!(binding.alias.is_some() && binding.preset.is_none() && binding.pair.is_none());

        let conflict = format!("codex/{}", preset.id);
        let mut folders = state.store.as_ref().unwrap().load_session_folders().await?;
        let folder = folders.iter_mut().find(|f| f.id == "codex-one").unwrap();
        folder
            .defaults
            .insert(DefaultKey::Preset, Some(conflict.clone()));
        state.hub.restore_session_folders(folders);
        let principal = crate::product_auth::ProductPrincipal {
            user_id: OWNER_ID.into(),
            username: "owner".into(),
            role: crate::admin::AdminRole::Owner,
        };
        let mut request: CreateRequest = serde_json::from_value(json!({
            "provider":"codex","provider_account_id":account,"machine_id":"hawk",
            "runtime_machine_id":"ovh","cwd":"project","folder_id":"codex-one"
        }))?;
        request.binding = Some(binding);
        apply_create_defaults(state, &principal, &mut request)
            .await
            .unwrap();
        assert!(request.preset.is_none());
        request.binding = None;
        apply_create_defaults(state, &principal, &mut request)
            .await
            .unwrap();
        assert_eq!(request.preset, Some(conflict));
        Ok(())
    }

    #[tokio::test]
    async fn split_route_rechecks_generation_and_pair_before_preparation() -> anyhow::Result<()> {
        use crate::server::{
            ResolvedProviderGeneration, agents, capability_exposure::test_support::OWNER_ID,
            peer_notices,
        };
        let fixture = peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let (_, alias, _) = agents::tests_support::legacy_variant(state).await?;
        agents::startup(state).await;
        let mut binding = agents::resolve(state, OWNER_ID, &alias, &serde_json::Value::Null, false)
            .await
            .unwrap();
        let (version, digest, _) = state.provider_catalog.latest_package("codex").unwrap();
        let generation = ResolvedProviderGeneration {
            version,
            digest,
            auth_generation: None,
            named_carry: None,
            service_lineage: false,
            retention_minimum: 0,
            behavior: crate::provider::legacy_behavior("codex"),
        };
        let mut request: CreateRequest = serde_json::from_value(
            json!({"provider":"codex","machine_id":"hawk","runtime_machine_id":"ovh","preset":binding.preset}),
        )?;
        binding.route = Some(json!({"generation":"previous-generation"}));
        request.binding = Some(binding.clone());
        assert_eq!(
            request.admitted_values(state, &generation).unwrap_err(),
            "agent_conflict"
        );
        binding.route = Some(json!({"generation":generation.digest}));
        request.binding = Some(binding.clone());
        assert!(request.admitted_values(state, &generation).is_ok());
        binding.pair.as_mut().unwrap().0 = json!("outside-overlay");
        request.binding = Some(binding);
        assert_eq!(
            request.admitted_values(state, &generation).unwrap_err(),
            "agent_conflict"
        );
        Ok(())
    }

    #[test]
    fn creation_fences_the_runtime_provider_not_the_split_executor() {
        use super::super::super::{PluginFenceState, PluginLifecycleFences};
        let fences = PluginLifecycleFences::default();
        for provider in ["codex", "antigravity"] {
            let mut request: CreateRequest = serde_json::from_value(json!({
                "provider": provider, "machine_id": "hawk", "runtime_machine_id": "ovh",
            }))
            .unwrap();
            fences.write().insert(
                ("hawk".into(), provider.into()),
                PluginFenceState::NeedsReconcile,
            );
            assert!(!creation_provider_fenced(&fences, &request));
            request.runtime_machine_id = "hawk".into();
            assert!(creation_provider_fenced(&fences, &request));
            request.runtime_machine_id = "ovh".into();
            fences.write().insert(
                ("ovh".into(), provider.into()),
                PluginFenceState::Installing,
            );
            assert!(creation_provider_fenced(&fences, &request));
        }
    }

    #[test]
    fn sol_delegation_create_request_accepts_the_retired_flag() {
        for value in [serde_json::Value::Null, json!(true), json!(false)] {
            let request: CreateRequest = serde_json::from_value(json!({
                "provider":"claude-code","machine_id":"target","runtime_machine_id":"runtime",
                "cwd":"cowboy","sol_delegation":value,
            }))
            .unwrap();
            assert_eq!(request._sol_delegation, value.as_bool());
            assert_eq!(request.provider, "claude-code");
        }
        assert!(serde_json::from_value::<CreateRequest>(json!({"sol_delegation":"yes"})).is_err());
        let request: CreateRequest = serde_json::from_value(json!({})).unwrap();
        assert!(request._sol_delegation.is_none());
    }

    #[test]
    fn preparation_preserves_the_binding_and_distinguishes_machine_refusals() {
        let binding = crate::execution_environment::fixture().decode().unwrap();
        assert_eq!(
            prepared_response(
                "session",
                "target",
                Response::Prepared {
                    binding: binding.clone()
                }
            ),
            Ok(binding)
        );
        let reasons = [
            Refusal::Unavailable,
            Refusal::InvalidRequest,
            Refusal::IdentityMismatch,
            Refusal::WorkspaceUnavailable,
            Refusal::EnvironmentLost,
            Refusal::PreparationFailed,
            Refusal::Capacity,
        ];
        let messages: std::collections::HashSet<_> = reasons
            .into_iter()
            .map(|reason| {
                let failure = prepared_response("session", "target", Response::Refused { reason })
                    .unwrap_err();
                assert!(failure.message.contains("(target)"));
                assert!(!failure.message.contains("original environment"));
                // Only a Machine that is not ready yet is retried; a refused
                // workspace, identity or environment would fail the same way.
                assert_eq!(
                    failure.retryable,
                    matches!(reason, Refusal::Unavailable | Refusal::Capacity),
                    "{reason:?}"
                );
                failure.message
            })
            .collect();
        assert_eq!(messages.len(), reasons.len());
        let unexpected = prepared_response("session", "target", Response::Closed).unwrap_err();
        assert!(unexpected.message.contains("unexpected") && !unexpected.retryable);
    }

    #[tokio::test]
    async fn availability_skips_ovh_colocated_matrix_pi_gemini() {
        let fixture = crate::server::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let digest = format!("sha256:{}", "b".repeat(64));
        let mut behavior = crate::provider_behavior::legacy_behavior("matrix-pi-gemini");
        behavior.execution = Some(ExecutionBehavior::JsonrpcV1 {
            executor_digests: std::collections::BTreeSet::from([digest.clone()]),
        });
        let generation = super::super::super::ResolvedProviderGeneration {
            version: "0.1.16".into(),
            digest: "sha256:test".into(),
            auth_generation: None,
            named_carry: None,
            service_lineage: false,
            retention_minimum: 0,
            behavior,
        };
        let executor = ExecutorInventory {
            protocol: 1,
            digest,
            version: "1.0.0".into(),
        };
        for provider in ["matrix-pi-gemini", "matrix-pi.google"] {
            assert!(!provider_compatible_with_pair(
                state,
                provider,
                &generation,
                "ovh",
                "ovh",
                Some(&executor),
            ));
            assert!(provider_compatible_with_pair(
                state,
                provider,
                &generation,
                "hawk",
                "ovh",
                Some(&executor),
            ));
            assert!(provider_compatible_with_pair(
                state,
                provider,
                &generation,
                "ovh",
                "hawk",
                Some(&executor),
            ));
            assert!(provider_compatible_with_pair(
                state,
                provider,
                &generation,
                "hawk",
                "hawk",
                Some(&executor),
            ));
        }
    }
}

#[cfg(test)]
#[test]
fn split_binding_survives_agent_advance_and_close_stays_deletion_only() {
    use crate::remote_runtime::session_agent_advance::retain_split_binding;
    use crate::store::session_agents::advance::{AgentRef, Target};
    let hub = crate::core::Hub::new();
    hub.create_local_session(
        "fixture".into(),
        "codex".into(),
        "/runtime".into(),
        "fixture".into(),
        crate::core::SessionOrigin::Web,
        false,
    );
    let mut meta = hub.session_info("fixture").unwrap().meta;
    let digest = format!("sha256:{}", "a".repeat(64));
    let binding = serde_json::json!({
        "schema":1, "id":"binding", "revision":1,
        "runtime":{"machine_id":"local","cwd":"/runtime"},
        "environment":{"machine_id":"target","id":"keeper","incarnation":"incarnation","executor_digest":digest,"protocol":1},
        "workspace":{"id":"repo","worktree_id":"fixture","source_path":"/source","cwd":"/workspace"},
        "access":"project"
    });
    meta.execution_binding = Some(ExecutionBinding::from_record(binding.clone()));
    let mut behavior = crate::provider_behavior::legacy_behavior("claude-code");
    behavior.execution = Some(ExecutionBehavior::JsonrpcV1 {
        executor_digests: std::collections::BTreeSet::from([digest]),
    });
    let mut target = Target {
        identity: AgentRef {
            agent_no: 2,
            provider: "claude-code".into(),
            provider_account_id: "default".into(),
        },
        version: "fixture".into(),
        digest: "fixture".into(),
        auth_generation: None,
        behavior: Some(serde_json::to_value(behavior).unwrap()),
        preferences: serde_json::json!({}),
        binding: None,
        native: None,
    };
    assert!(retain_split_binding(&meta, &mut target, false).is_err());
    assert!(retain_split_binding(&meta, &mut target, true).unwrap());
    // The exact durable keeper identity and workspace survive, not merely
    // a compatible replacement that could have closed the original.
    assert_eq!(target.binding, Some(binding));
    let driver = include_str!("../../../../../src/remote_runtime/session_agent_advance.rs");
    assert!(!driver.contains("Action::Close"));
}
