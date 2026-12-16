//! Provider-aware defaults for a new session. Explicit placement is still
//! admitted by the ordinary session creation handlers.

use super::super::{
    AppState, NewSessionRequest, SessionCreationInheritance, execution, folder_defaults,
};
use crate::core::Hub;
use crate::machine_protocol::{MachineCapacity, PluginInstallationState};
use crate::project_placement::Configuration;
use crate::prompt_origin::RequestCaller;
use crate::session_folders::defaults::{DefaultKey, ResolvedDefaults};
use crate::store::MachineRecord;
use crate::supervisor::Supervisor;

/// The delegation extension is already validated. Ordinary Agent API creates
/// have no inheritance extension, but their authenticated caller names the
/// parent without inheriting its Tools or other settings.
pub(super) fn parent_runtime(
    hub: &Hub,
    caller: &RequestCaller,
    inheritance: Option<&SessionCreationInheritance>,
) -> Option<String> {
    let source = inheritance
        .map(|source| source.source_session_id.as_str())
        .or(match caller {
            RequestCaller::Agent { session_id } => Some(session_id.as_str()),
            _ => None,
        })?;
    hub.session_info(source).map(|info| info.meta.machine_id)
}

pub(super) async fn runtime(
    state: &AppState,
    req: &NewSessionRequest,
    defaults: &ResolvedDefaults,
    parent_runtime: Option<&str>,
) -> Option<String> {
    let supervisor = &state.supervisor;
    let machines = if provider_default_applies(req, defaults)
        && (parent_runtime.is_some()
            || !supervisor
                .preferred_runtime_machines(&req.provider)
                .is_empty())
        && let Some(store) = &state.store
    {
        store.list_machines().await.unwrap_or_default()
    } else {
        Vec::new()
    };
    select_runtime(
        req,
        defaults,
        parent_runtime,
        supervisor,
        &state.project_placement.snapshot(),
        &machines,
        &CandidateLiveness {
            connected: &|id| state.runtime_router.connected(id),
            fenced: &|id| {
                state
                    .plugin_lifecycle_fences
                    .read()
                    .contains_key(&(id.to_owned(), req.provider.clone()))
            },
            full: &|machine| super::super::session_reclaim::at_capacity(state, machine),
        },
    )
}

/// Live state of an automatic runtime candidate, separate from the durable
/// Machine record.
pub(super) struct CandidateLiveness<'a> {
    pub connected: &'a dyn Fn(&str) -> bool,
    /// The Provider is being installed, upgraded or removed there.
    pub fenced: &'a dyn Fn(&str) -> bool,
    pub full: &'a dyn Fn(&MachineRecord) -> bool,
}

fn provider_default_applies(req: &NewSessionRequest, defaults: &ResolvedDefaults) -> bool {
    // Internal durable creations (fork, copy, continuation) have already
    // selected their placement, with None representing a colocated runtime.
    // Only ordinary creation requests may choose a new default here.
    req.runtime_machine_id.is_none()
        && !defaults.values.contains_key(&DefaultKey::RuntimeMachine)
        && req.machine_id != "local"
        && !req.system
        && req.reserved_id.is_none()
}

pub(super) fn select_runtime(
    req: &NewSessionRequest,
    defaults: &ResolvedDefaults,
    parent_runtime: Option<&str>,
    supervisor: &Supervisor,
    policy: &Configuration,
    machines: &[MachineRecord],
    live: &CandidateLiveness<'_>,
) -> Option<String> {
    if let Some(runtime) = req
        .runtime_machine_id
        .clone()
        .or_else(|| folder_defaults::value(defaults, DefaultKey::RuntimeMachine))
    {
        return Some(runtime);
    }
    if provider_default_applies(req, defaults) {
        // Automatic candidates skip a Machine at capacity while another
        // eligible one has room; when all are full, the first eligible one
        // keeps the established choice and creation admission decides.
        let mut full_fallback = None;
        let runtime = crate::project_placement::automatic_runtime_order(
            supervisor.preferred_runtime_machines(&req.provider),
            &req.machine_id,
            parent_runtime,
        )
        .into_iter()
        .find(|candidate| {
            let skip = if !supervisor.runtime_allowed(&req.provider, candidate) {
                Some("restricted")
            } else if !policy.allows(candidate, &req.machine_id) {
                Some("placement_policy")
            } else if *candidate == req.machine_id
                && super::super::colocated_preparation::refuses_colocated_provider(
                    &req.provider,
                    candidate,
                )
            {
                Some("execution_target_required")
            } else if let Some(reason) = machines
                .iter()
                .find(|machine| machine.id == *candidate)
                .map_or(Some("not_enrolled"), |machine| {
                    unavailable(machine, &req.provider)
                })
            {
                Some(reason)
            } else if (live.fenced)(candidate) {
                Some("provider_changing")
            } else if !(live.connected)(candidate) {
                Some("not_connected")
            } else if machines
                .iter()
                .any(|machine| machine.id == *candidate && (live.full)(machine))
            {
                full_fallback.get_or_insert(*candidate);
                Some("full")
            } else {
                None
            };
            if let Some(reason) = skip {
                tracing::info!(
                    provider = %req.provider,
                    execution_machine = %req.machine_id,
                    candidate = %candidate,
                    reason,
                    "automatic session runtime candidate skipped"
                );
            }
            skip.is_none()
        })
        .or(full_fallback);
        if let Some(runtime) = runtime {
            // A selected runtime matching the execution Machine is an
            // explicit local choice here, not absence of a default.
            return Some(runtime.to_owned());
        }
        if let Some(only) = supervisor
            .single_allowed_runtime_machine(&req.provider)
            .filter(|only| policy.allows(only, &req.machine_id))
        {
            // A sole allowed runtime is the default even when unavailable.
            // The ordinary creation admission reports why it cannot run.
            return Some(only.to_owned());
        }
    }
    req.folder_id
        .as_ref()
        .and_then(|_| policy.default_runtime_machine_id.clone())
}

/// Why an enrolled Machine cannot take a new session of `provider`.
pub(super) fn unavailable(machine: &MachineRecord, provider: &str) -> Option<&'static str> {
    if machine.revoked {
        return Some("not_enrolled");
    }
    let capacity: MachineCapacity =
        serde_json::from_value(machine.inventory["capacity"].clone()).unwrap_or_default();
    if capacity.draining {
        return Some("draining");
    }
    let active = execution::sessions::providers(machine)
        .iter()
        .any(|plugin| {
            plugin.plugin_id == provider && plugin.state == PluginInstallationState::Active
        });
    (!active).then_some("not_installed")
}
