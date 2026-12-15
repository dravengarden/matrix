//! Shared account-aware registration for local-tool and split-execution sessions.
use super::*;

pub async fn generation(
    state: &AppState,
    inventory: &[crate::machine_protocol::PluginInventory],
    provider: &str,
    owner: &str,
    account: &crate::provider_account::ProviderAccountId,
    machine: &str,
) -> Result<ResolvedProviderGeneration, String> {
    if account.is_default() {
        return resolve_provider_generation(
            &state.provider_catalog,
            &state.plugin_catalog,
            inventory,
            provider,
            state.provider_auth.status(provider).as_ref(),
        );
    }
    if portable::provider(state, provider) {
        if !portable::machine_ready(state, machine, provider) {
            return Err(MACHINE_UPDATE_REQUIRED.into());
        }
        // Never falls back to the default account or a native login.
        let status = portable::admitted_status(state, owner, account, provider).await?;
        let mut generation = resolve_provider_generation_with_auth(
            &state.provider_catalog,
            &state.plugin_catalog,
            inventory,
            provider,
            SchedulingAuthentication::Portable(&status),
        )?;
        if crate::provider_account::named_only(provider) {
            // A native profile predates the first committed vault generation.
            // If the first receipt is unknown, only retain the current one.
            generation.retention_minimum = state
                .store
                .as_ref()
                .ok_or("account_store_unavailable")?
                .first_vault_sign_in(owner, account)
                .await
                .map_err(|_| "account_store_unavailable")?
                .unwrap_or(status.auth_generation);
        }
        return Ok(generation);
    }
    let store = state.store.as_ref().ok_or("account_store_unavailable")?;
    let Some((operation, completion)) = store
        .native_login_for_session(owner, account, machine)
        .await
        .map_err(|error| error.to_string())?
    else {
        let pending = store
            .native_login_pending(owner, account, machine)
            .await
            .unwrap_or(false);
        return Err(login_message(if pending {
            "native_login_pending"
        } else {
            "native_login_required"
        }));
    };
    store
        .with_native_login_binding(owner, &operation, &completion, || {
            resolve_provider_generation_with_auth(
                &state.provider_catalog,
                &state.plugin_catalog,
                inventory,
                provider,
                SchedulingAuthentication::Native(&completion.profile),
            )
            .map_err(|error| anyhow::Error::msg(login_message(&error)))
        })
        .await
        .map_err(|error| error.to_string())
}

/// A vault subscription session needs a Machine that runs account replicas.
pub const MACHINE_UPDATE_REQUIRED: &str =
    "The selected Machine needs a Matrix update to run this subscription.";

/// Creation errors are shown to people; keep other codes for diagnostics.
fn login_message(code: &str) -> String {
    match code {
        "native_login_required" => {
            "This subscription is not signed in on the selected Machine. Sign in from Settings → Subscriptions.".into()
        }
        "native_login_pending" => {
            "A newer sign-in for this subscription has not finished on the selected Machine. Finish or cancel it in Settings → Subscriptions.".into()
        }
        "native_provider_generation_mismatch" => {
            "The Provider was updated on the selected Machine after this subscription signed in. Sign in again from Settings → Subscriptions.".into()
        }
        other => other.to_owned(),
    }
}

/// Shown when a fork cannot reuse its source's login: a named subscription's
/// generation advances only on a real sign-in, whose old tokens may be gone.
pub const SIGNED_IN_AGAIN: &str =
    "This subscription was signed in again since the session started; use Continue in new agent";

/// Keep a creation on an older `retained` auth generation (a native fork runs
/// in its source's generation home). A Service-managed lineage (the default
/// account or a named portable account) advances its generation on every
/// token refresh or key change, and each retained home is re-projected with
/// the newest credentials, so the older generation is as current as resuming
/// the source. Native subscriptions advance only on a new sign-in and are
/// refused.
pub fn retain_auth_generation(
    generation: &mut ResolvedProviderGeneration,
    account: &crate::provider_account::ProviderAccountId,
    retained: u64,
) -> Result<(), String> {
    let service = account.is_default() || generation.service_lineage;
    if !retainable(
        generation.auth_generation,
        service,
        retained,
        generation.retention_minimum,
    ) {
        return Err(SIGNED_IN_AGAIN.into());
    }
    generation.auth_generation = Some(retained);
    Ok(())
}

fn retainable(current: Option<u64>, service_account: bool, retained: u64, first: u64) -> bool {
    retained >= first
        && current
            .is_some_and(|current| current == retained || (service_account && retained < current))
}

/// Only an unambiguous, active Zion backend can serve memory experiments.
fn memory_backend_ready(backends: Vec<String>) -> bool {
    let mut backends = backends.into_iter();
    backends.next().as_deref() == Some("zion") && backends.next().is_none()
}

/// Build live multi-endpoint readiness & experiment enrollment context for a
/// newly created session across runtime Machine, memory home Machine, and
/// Matrix MCP profiles.
pub(crate) fn build_session_enrollment_input(
    state: &AppState,
    meta: &crate::core::SessionMeta,
) -> crate::store::experiments::SessionEnrollmentInput {
    let enabled = state
        .service_config
        .get(&crate::config::schema::EXPERIMENTS_ENABLED);
    let runtime_protocol = state
        .machine_control
        .connection_protocol(&meta.machine_id)
        .map(|(_, protocol)| protocol);
    let home_machine = state
        .service_config
        .get(&crate::config::schema::MEMORY_HOME_MACHINES)
        .into_iter()
        .next();
    let home_protocol = home_machine
        .as_deref()
        .and_then(|id| state.machine_control.connection_protocol(id))
        .map(|(_, protocol)| protocol);
    let session_memory_tools_enabled =
        cowboy::controller_hooks::launch_extensions(&state.hub, meta).memory_tools;
    let runtime_memory_backend_ready = memory_backend_ready(
        state
            .machine_control
            .connected_plugin_inventory()
            .into_iter()
            .filter(|entry| {
                entry.machine_id == meta.machine_id
                    && entry.plugin.plugin_kind == cowboy_plugin_sdk::PluginKind::MemoryBackend
                    && entry.plugin.state
                        == crate::machine_protocol::PluginInstallationState::Active
            })
            .map(|entry| entry.plugin.plugin_id)
            .collect(),
    );
    let execution_target_mcp_unsupported =
        meta.execution_binding.is_some() || meta.provider == "antigravity";
    // Controller does not yet receive an attested launch-CLI version and profile
    // capability probe from remote or execution-target Machines; fail closed on
    // non-baseline `cowboy_mcp` profiles until that attestation exists.
    let cowboy_mcp_shim_verified = false;
    let readiness = endpoint_readiness_for_protocols(
        runtime_protocol,
        home_machine.is_some(),
        home_protocol,
        session_memory_tools_enabled,
        runtime_memory_backend_ready,
        execution_target_mcp_unsupported,
        cowboy_mcp_shim_verified,
    );
    let runtime_supports_experiments = runtime_protocol
        .is_some_and(|p| p >= crate::machine_protocol::EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION);
    crate::store::experiments::SessionEnrollmentInput {
        enabled,
        model: None,
        folder_id: None,
        execution_machine_id: Some(meta.machine_id.clone()),
        memory_home_machine_id: home_machine,
        endpoint_readiness: readiness,
        runtime_supports_experiment_extensions: Some(runtime_supports_experiments),
        execution_target_mcp_profile_supported: Some(!execution_target_mcp_unsupported),
        cowboy_mcp_shim_verified: Some(cowboy_mcp_shim_verified),
        serving_shim_version: None,
        debug_pin: state.hub.take_experiment_debug_pin(&meta.id),
        parent_assignments: Vec::new(),
    }
}

/// Evaluate per-capability readiness from negotiated runtime and memory home
/// Machine protocol versions plus serving-shim / execution-target delivery
/// capability before cohort hashing.
///
/// Baseline `cowboy_mcp:v1_current` requires no Machine-side experiment wire
/// fields; non-baseline `cowboy_mcp:v2_compact` requires protocol 62+ on the
/// runtime Machine, target launch-context delivery support (unavailable on
/// Antigravity / execution-bound sessions whose keeper starts `cowboy mcp`
/// without experiment overrides), and verified launch-CLI shim capability.
/// New memory experiments require Zion's unified direct surface (runtime 62+
/// and home 71+). Historical assignments remain readable but cannot enroll new sessions.
#[allow(clippy::fn_params_excessive_bools)]
fn endpoint_readiness_for_protocols(
    runtime_protocol: Option<u16>,
    home_machine_configured: bool,
    home_protocol: Option<u16>,
    session_memory_tools_enabled: bool,
    runtime_memory_backend_ready: bool,
    execution_target_mcp_unsupported: bool,
    cowboy_mcp_shim_verified: bool,
) -> std::collections::BTreeMap<String, crate::store::experiments::EndpointReadiness> {
    use crate::machine_protocol::{
        EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION, UNIFIED_MATRIX_SURFACE_PROTOCOL_VERSION,
    };
    use crate::store::experiments::EndpointReadiness;

    let mut readiness = std::collections::BTreeMap::new();
    let runtime_supports_experiments =
        runtime_protocol.is_some_and(|p| p >= EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION);

    readiness.insert("cowboy_mcp:default".to_owned(), EndpointReadiness::ready());
    readiness.insert(
        "cowboy_mcp:v1_current".to_owned(),
        EndpointReadiness::ready(),
    );
    readiness.insert(
        "cowboy_mcp:v2_compact".to_owned(),
        if !runtime_supports_experiments {
            if runtime_protocol.is_some() {
                EndpointReadiness::unavailable("machine_protocol_upgrade_required")
            } else {
                EndpointReadiness::unavailable("stale_or_missing_readiness")
            }
        } else if execution_target_mcp_unsupported {
            EndpointReadiness::unavailable("execution_target_mcp_profile_unsupported")
        } else if !cowboy_mcp_shim_verified {
            EndpointReadiness::unavailable("cowboy_mcp_shim_capability_unverified")
        } else {
            EndpointReadiness::ready()
        },
    );

    let matrix_policy_block = if !session_memory_tools_enabled {
        Some("session_memory_tools_disabled")
    } else if !runtime_memory_backend_ready {
        Some("memory_backend_unavailable")
    } else {
        None
    };

    let matrix_readiness = |required_runtime: u16, required_home: u16| -> EndpointReadiness {
        if let Some(reason) = matrix_policy_block {
            EndpointReadiness::unavailable(reason)
        } else if !home_machine_configured {
            EndpointReadiness::unavailable("stale_or_missing_readiness")
        } else if !runtime_protocol.is_some_and(|p| p >= required_runtime) {
            if runtime_protocol.is_some() {
                EndpointReadiness::unavailable("machine_protocol_upgrade_required")
            } else {
                EndpointReadiness::unavailable("stale_or_missing_readiness")
            }
        } else {
            match home_protocol {
                Some(p) if p >= required_home => EndpointReadiness::ready(),
                Some(_) => {
                    EndpointReadiness::unavailable("memory_home_machine_protocol_upgrade_required")
                }
                None => EndpointReadiness::unavailable("stale_or_missing_readiness"),
            }
        }
    };

    readiness.insert(
        "matrix_mcp:direct_v2".to_owned(),
        matrix_readiness(
            EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION,
            UNIFIED_MATRIX_SURFACE_PROTOCOL_VERSION,
        ),
    );
    for retired in ["legacy_hybrid", "direct_v1", "blitz_lean"] {
        readiness.insert(
            format!("matrix_mcp:{retired}"),
            EndpointReadiness::unavailable("retired_matrix_surface"),
        );
    }
    readiness
}

/// Register while `scheduling` — the Service generation creation resolved —
/// stays immutable; the session may record an older retained generation.
pub async fn register(
    state: &AppState,
    registration: crate::core::SessionRegistration,
    scheduling: Option<u64>,
) -> Result<(), String> {
    register_with_policy(state, registration, scheduling, false).await
}

/// Only the Controller's direct local executor has no Machine login or
/// generation. Verify the exact owner/account pair again before publication.
pub async fn register_local(
    state: &AppState,
    registration: crate::core::SessionRegistration,
) -> Result<(), String> {
    register_with_policy(state, registration, None, true).await
}

async fn register_with_policy(
    state: &AppState,
    registration: crate::core::SessionRegistration,
    scheduling: Option<u64>,
    local: bool,
) -> Result<(), String> {
    let intent = match (&state.store, &registration.owner_user_id) {
        (Some(db), Some(owner)) => Some((
            db,
            db.registration_intent(&registration.id, owner)
                .await
                .map_err(|e| format!("missing registration policy: {e}"))?,
        )),
        _ => None,
    };
    let registration = async {
        if !local {
            return register_reserved(state, registration, scheduling).await;
        }
        if registration.machine_id != "local"
            || registration.workspace_id.is_some()
            || registration.execution_binding.is_some()
            || registration.provider_auth_generation.is_some()
            || !registration.provider_version.is_empty()
            || !registration.provider_generation_digest.is_empty()
            || !state
                .supervisor
                .runtime_allowed(&registration.provider, "local")
            || state
                .provider_catalog
                .latest_package(&registration.provider)
                .is_some_and(|(_, _, p)| p.manifest.runtime.execution_required)
        {
            return Err("invalid_local_registration".into());
        }
        if !registration.provider_account_id.is_default() {
            let owner = registration
                .owner_user_id
                .as_deref()
                .ok_or("account_owner_required")?;
            let selected = resolve_for_create(
                state,
                owner,
                &registration.provider,
                Some(&registration.provider_account_id),
            )
            .await?;
            if selected != registration.provider_account_id {
                return Err("account_mismatch".into());
            }
        }
        register_in_scope(state, &state.provider_auth, registration, None).await
    };
    let result = if let Some((_, r)) = &intent {
        r.bind(registration).await
    } else {
        registration.await
    };
    if result.is_err()
        && let Some((db, reservation)) = intent
    {
        db.cancel_session_policy(&reservation)
            .await
            .map_err(|e| format!("policy cleanup failed: {e}"))?;
    }
    result
}

async fn register_reserved(
    state: &AppState,
    registration: crate::core::SessionRegistration,
    scheduling: Option<u64>,
) -> Result<(), String> {
    if let Some(package) = state.provider_catalog.package(
        &registration.provider,
        &registration.provider_version,
        &registration.provider_generation_digest,
    ) {
        let target = registration.execution_binding.as_ref().and_then(|binding| {
            binding
                .decode()
                .ok()
                .map(|b| b.environment.machine_id)
                .or_else(|| binding.preparation().map(|p| p.machine_id))
        });
        package
            .manifest
            .runtime
            .check_execution_target(&registration.machine_id, target.as_deref())?;
    }
    let key = (
        registration.machine_id.clone(),
        registration.provider.clone(),
    );
    if registration.provider_account_id.is_default() {
        return register_in_scope(state, &state.provider_auth, registration, scheduling).await;
    }
    if portable::provider(state, &registration.provider) {
        // The account's own vault, persisted under the owner lock first;
        // never the default account.
        return portable::register(state, registration, scheduling).await;
    }
    let owner = registration
        .owner_user_id
        .clone()
        .ok_or("account_owner_required")?;
    let store = state.store.as_ref().ok_or("account_store_unavailable")?;
    let (connection, _) = state
        .machine_control
        .connection_protocol(&registration.machine_id)
        .ok_or("machine_unavailable")?;
    let (operation, completion) = store
        .native_login_for_session(
            &owner,
            &registration.provider_account_id,
            &registration.machine_id,
        )
        .await
        .map_err(|error| error.to_string())?
        .ok_or("native_login_required")?;
    let meta = crate::core::Hub::prepare_session(registration);
    let enrollment = build_session_enrollment_input(state, &meta);
    store
        .register_native_session_with_projection_and_enrollment(
            &owner,
            &operation,
            &completion,
            meta,
            Some(&enrollment),
            |meta, assignments| {
                let fence = state.plugin_lifecycle_fences.read();
                anyhow::ensure!(
                    !fence.contains_key(&key),
                    "Provider is changing on the selected Machine"
                );
                anyhow::ensure!(
                    state.machine_control.is_current(&connection),
                    "machine_connection_changed"
                );
                anyhow::ensure!(
                    state
                        .supervisor
                        .runtime_allowed(&meta.provider, &meta.machine_id),
                    "runtime_not_allowed"
                );
                state
                    .hub
                    .apply_session_experiment_assignments(&meta.id, &assignments);
                anyhow::ensure!(
                    state.hub.project_persisted_session(meta),
                    "session_projection_conflict"
                );
                Ok(())
            },
        )
        .await
        .map_err(|error| error.to_string())?;
    Ok(())
}

/// Register while the Service-held generation of `scope` stays immutable.
async fn register_in_scope(
    state: &AppState,
    scope: &crate::provider_service::ProviderAuthService,
    registration: crate::core::SessionRegistration,
    scheduling: Option<u64>,
) -> Result<(), String> {
    let key = (
        registration.machine_id.clone(),
        registration.provider.clone(),
    );
    let provider = registration.provider.clone();
    if let Some(store) = state.store.as_ref()
        && registration.owner_user_id.is_some()
    {
        // Atomic durable session creation + experiment enrollment BEFORE Hub publication (H10).
        let mut meta = crate::core::Hub::prepare_session(registration);
        if meta.machine_id == "local" && !meta.provider_account_id.is_default() {
            meta.status = crate::agent_model::Status::Exited;
        }
        let enrollment = build_session_enrollment_input(state, &meta);
        let assignments = store
            .insert_session_with_enrollment(&meta, Some(&enrollment))
            .await
            .map_err(|error| error.to_string())?;
        state
            .hub
            .apply_session_experiment_assignments(&meta.id, &assignments);
        let fence = state.plugin_lifecycle_fences.read();
        if fence.contains_key(&key) {
            return Err("Provider is changing on the selected Machine".into());
        }
        let retained = meta.provider_auth_generation;
        if let (Some(current), Some(retained)) = (scheduling, retained)
            && current != retained
        {
            return scope
                .with_retained_scheduling_generation(&provider, current, retained, || {
                    state.hub.project_persisted_session(meta)
                })
                .map_err(|error| error.to_string())
                .and_then(|ok| {
                    if ok {
                        Ok(())
                    } else {
                        Err("session_projection_conflict".into())
                    }
                });
        }
        return scope
            .with_scheduling_generation(&provider, retained.is_some(), retained, || {
                state.hub.project_persisted_session(meta)
            })
            .map_err(|error| error.to_string())
            .and_then(|ok| {
                if ok {
                    Ok(())
                } else {
                    Err("session_projection_conflict".into())
                }
            });
    }
    let fence = state.plugin_lifecycle_fences.read();
    if fence.contains_key(&key) {
        return Err("Provider is changing on the selected Machine".into());
    }
    if let (Some(current), Some(retained)) = (scheduling, registration.provider_auth_generation)
        && current != retained
    {
        return scope
            .with_retained_scheduling_generation(&provider, current, retained, || {
                state.hub.create_session(registration)
            })
            .map_err(|error| error.to_string());
    }
    scope
        .with_scheduling_generation(
            &provider,
            registration.provider_auth_generation.is_some(),
            registration.provider_auth_generation,
            || state.hub.create_session(registration),
        )
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn enrollment_memory_backend_readiness_requires_only_zion() {
        for (ids, ready) in [
            (&["zion", "matrix"][..], false),
            (&["matrix", "zion"][..], false),
            (&["zion", "other"][..], false),
            (&["matrix", "other"][..], false),
            (&["zion", "matrix", "other"][..], false),
            (&["zion"][..], true),
            (&["matrix"][..], false),
            (&[][..], false),
        ] {
            assert_eq!(
                super::memory_backend_ready(ids.iter().map(|id| (*id).to_owned()).collect()),
                ready,
                "{ids:?}"
            );
        }
    }

    #[test]
    fn a_fork_keeps_only_a_service_refresh_generation() {
        // Service (default) account: a token refresh advanced 76 -> 180.
        assert!(super::retainable(Some(180), true, 76, 0));
        assert!(super::retainable(Some(76), true, 76, 0));
        // Never ahead of the current generation, never without one.
        assert!(!super::retainable(Some(76), true, 180, 0));
        assert!(!super::retainable(None, true, 76, 0));
        // A named subscription moves only on a real sign-in.
        assert!(super::retainable(Some(6), false, 6, 0));
        assert!(!super::retainable(Some(7), false, 6, 0));
        // Promotion started the vault at 77, above the source's native 76.
        assert!(!super::retainable(Some(180), true, 76, 77));
        assert!(super::retainable(Some(180), true, 77, 77));
    }

    #[test]
    fn login_refusals_tell_people_how_to_recover() {
        for code in [
            "native_login_required",
            "native_login_pending",
            "native_provider_generation_mismatch",
        ] {
            let message = super::login_message(code);
            assert!(message.contains("Settings → Subscriptions"), "{message}");
        }
        assert_eq!(
            super::login_message("machine_unavailable"),
            "machine_unavailable"
        );
    }

    #[test]
    fn enrollment_readiness_gates_non_baseline_surfaces_on_machine_protocol_62() {
        use crate::machine_protocol::{
            EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION, SWARM_LAUNCH_POLICY_PROTOCOL_VERSION,
            WORKFLOWS_PROTOCOL_VERSION,
        };

        // Pre-62 runtime allows baseline v1_current, not v2_compact or direct_v2.
        let legacy_runtime = super::endpoint_readiness_for_protocols(
            Some(SWARM_LAUNCH_POLICY_PROTOCOL_VERSION),
            true,
            Some(EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION),
            true,
            true,
            false,
            true,
        );
        assert!(legacy_runtime["cowboy_mcp:v1_current"].ready);
        assert!(!legacy_runtime["cowboy_mcp:v2_compact"].ready);
        assert_eq!(
            legacy_runtime["cowboy_mcp:v2_compact"].reason.as_deref(),
            Some("machine_protocol_upgrade_required")
        );
        assert!(!legacy_runtime["matrix_mcp:direct_v2"].ready);
        assert_eq!(
            legacy_runtime["matrix_mcp:direct_v2"].reason.as_deref(),
            Some("machine_protocol_upgrade_required")
        );
        assert!(!legacy_runtime["matrix_mcp:blitz_lean"].ready);

        // Protocol-62 Antigravity / execution-bound session cannot deliver v2_compact
        // through the target keeper yet; home protocol is too old for direct_v2.
        let sandboxed_target = super::endpoint_readiness_for_protocols(
            Some(EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION),
            true,
            Some(EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION),
            true,
            true,
            true,
            true,
        );
        assert!(sandboxed_target["cowboy_mcp:v1_current"].ready);
        assert!(!sandboxed_target["cowboy_mcp:v2_compact"].ready);
        assert_eq!(
            sandboxed_target["cowboy_mcp:v2_compact"].reason.as_deref(),
            Some("execution_target_mcp_profile_unsupported")
        );
        assert!(!sandboxed_target["matrix_mcp:direct_v2"].ready);
        assert!(!sandboxed_target["matrix_mcp:blitz_lean"].ready);

        // Protocol-62 runtime without verified launch-CLI shim attestation keeps
        // v2_compact unavailable (retained protocol-60 0.1.0 CLIs lack v2_compact).
        let unverified_shim = super::endpoint_readiness_for_protocols(
            Some(EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION),
            true,
            Some(EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION),
            true,
            true,
            false,
            false,
        );
        assert!(unverified_shim["cowboy_mcp:v1_current"].ready);
        assert!(!unverified_shim["cowboy_mcp:v2_compact"].ready);
        assert_eq!(
            unverified_shim["cowboy_mcp:v2_compact"].reason.as_deref(),
            Some("cowboy_mcp_shim_capability_unverified")
        );
        assert!(!unverified_shim["matrix_mcp:direct_v2"].ready);

        // Protocol-62 runtime with verified shim + pre-62 memory home Machine:
        // cowboy_mcp v2_compact is ready, while non-baseline Matrix surfaces fail readiness.
        let legacy_home = super::endpoint_readiness_for_protocols(
            Some(EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION),
            true,
            Some(WORKFLOWS_PROTOCOL_VERSION),
            true,
            true,
            false,
            true,
        );
        assert!(legacy_home["cowboy_mcp:v2_compact"].ready);
        assert!(!legacy_home["matrix_mcp:direct_v2"].ready);
        assert_eq!(
            legacy_home["matrix_mcp:direct_v2"].reason.as_deref(),
            Some("memory_home_machine_protocol_upgrade_required")
        );
        assert!(!legacy_home["matrix_mcp:blitz_lean"].ready);

        // Disconnected or unconfigured home Machine blocks Matrix surfaces even on protocol 62.
        let disconnected_home = super::endpoint_readiness_for_protocols(
            Some(EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION),
            true,
            None,
            true,
            true,
            false,
            true,
        );
        assert!(disconnected_home["cowboy_mcp:v2_compact"].ready);
        assert!(!disconnected_home["matrix_mcp:direct_v2"].ready);

        let unconfigured_home = super::endpoint_readiness_for_protocols(
            Some(EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION),
            false,
            None,
            true,
            true,
            false,
            true,
        );
        assert!(unconfigured_home["cowboy_mcp:v2_compact"].ready);
        assert!(!unconfigured_home["matrix_mcp:direct_v2"].ready);

        // Pre-relay protocol (< 41) on either runtime or home blocks direct_v2.
        let pre_relay_home = super::endpoint_readiness_for_protocols(
            Some(EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION),
            true,
            Some(crate::machine_protocol::MEMORY_RELAY_PROTOCOL_VERSION - 1),
            true,
            true,
            false,
            true,
        );
        assert!(!pre_relay_home["matrix_mcp:direct_v2"].ready);
        assert_eq!(
            pre_relay_home["matrix_mcp:direct_v2"].reason.as_deref(),
            Some("memory_home_machine_protocol_upgrade_required")
        );
        let pre_relay_runtime = super::endpoint_readiness_for_protocols(
            Some(crate::machine_protocol::MEMORY_RELAY_PROTOCOL_VERSION - 1),
            true,
            Some(EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION),
            true,
            true,
            false,
            true,
        );
        assert!(!pre_relay_runtime["matrix_mcp:direct_v2"].ready);
        assert_eq!(
            pre_relay_runtime["matrix_mcp:direct_v2"].reason.as_deref(),
            Some("machine_protocol_upgrade_required")
        );

        // Protocol 62 + verified shim + protocol-62/70 home still gates direct_v2, which
        // remains gated until the memory home Machine speaks protocol 71.
        let home_62 = super::endpoint_readiness_for_protocols(
            Some(EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION),
            true,
            Some(EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION),
            true,
            true,
            false,
            true,
        );
        assert!(!home_62["matrix_mcp:direct_v2"].ready);
        assert_eq!(
            home_62["matrix_mcp:direct_v2"].reason.as_deref(),
            Some("memory_home_machine_protocol_upgrade_required")
        );

        // Protocol-71 home unlocks only direct_v2.
        let upgraded = super::endpoint_readiness_for_protocols(
            Some(EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION),
            true,
            Some(crate::machine_protocol::UNIFIED_MATRIX_SURFACE_PROTOCOL_VERSION),
            true,
            true,
            false,
            true,
        );
        for key in [
            "cowboy_mcp:default",
            "cowboy_mcp:v1_current",
            "cowboy_mcp:v2_compact",
            "matrix_mcp:direct_v2",
        ] {
            assert!(upgraded[key].ready, "expected {key} ready");
        }
        for key in [
            "matrix_mcp:legacy_hybrid",
            "matrix_mcp:direct_v1",
            "matrix_mcp:blitz_lean",
        ] {
            assert!(!upgraded[key].ready);
            assert_eq!(
                upgraded[key].reason.as_deref(),
                Some("retired_matrix_surface")
            );
        }
    }

    #[test]
    fn enrollment_readiness_gates_matrix_on_memory_policy_and_backend_plugin() {
        use crate::machine_protocol::EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION;

        let memory_disabled = super::endpoint_readiness_for_protocols(
            Some(EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION),
            true,
            Some(EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION),
            false,
            true,
            false,
            false,
        );
        assert!(memory_disabled["cowboy_mcp:v1_current"].ready);
        assert!(!memory_disabled["matrix_mcp:direct_v2"].ready);
        assert_eq!(
            memory_disabled["matrix_mcp:direct_v2"].reason.as_deref(),
            Some("session_memory_tools_disabled")
        );
        assert!(!memory_disabled["matrix_mcp:blitz_lean"].ready);
        assert_eq!(
            memory_disabled["matrix_mcp:blitz_lean"].reason.as_deref(),
            Some("retired_matrix_surface")
        );

        let no_backend = super::endpoint_readiness_for_protocols(
            Some(EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION),
            true,
            Some(EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION),
            true,
            false,
            false,
            false,
        );
        assert!(no_backend["cowboy_mcp:v1_current"].ready);
        assert!(!no_backend["matrix_mcp:direct_v2"].ready);
        assert_eq!(
            no_backend["matrix_mcp:direct_v2"].reason.as_deref(),
            Some("memory_backend_unavailable")
        );
        assert!(!no_backend["matrix_mcp:blitz_lean"].ready);
        assert_eq!(
            no_backend["matrix_mcp:blitz_lean"].reason.as_deref(),
            Some("retired_matrix_surface")
        );
    }
}
