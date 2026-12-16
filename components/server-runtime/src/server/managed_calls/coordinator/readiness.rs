//! Where a managed child's Agent runtime runs, on which subscription, and
//! whether it can run now.
#[cfg(test)]
use cowboy_provider_sdk as provider_sdk;
use futures::stream::{self, Stream, StreamExt};
use std::collections::HashSet;
use std::future::{Future, ready};

use super::super::super::AppState;

/// The signed managed-profile argument by which a context-only adapter
/// (Antigravity) declares that it enforces a round's output schema itself.
pub(in crate::server::managed_calls) const OUTPUT_CONTRACT_FLAG: &str =
    "--cowboy-output-contract=v1";
/// The signed managed-profile argument by which a context-only adapter
/// (Antigravity) declares that a replacement proxy can safely reopen the exact
/// `managed_session_id` bound in its trusted execution descriptor.
pub(in crate::server::managed_calls) const MANAGED_CONTINUE_FLAG: &str =
    "--cowboy-managed-continue=v1";

pub(in crate::server::managed_calls) struct ProviderReadiness {
    pub available: bool,
    pub reason: Option<&'static str>,
    pub generation: Option<super::super::super::ResolvedProviderGeneration>,
    pub structured_output: bool,
    pub managed_continue: bool,
    /// The subscription the child runs on: the owner's default account of
    /// the Provider, never a fallback to another account.
    pub account: crate::provider_account::ProviderAccountId,
}

impl ProviderReadiness {
    fn unavailable(reason: &'static str) -> Self {
        Self {
            available: false,
            reason: Some(reason),
            generation: None,
            structured_output: false,
            managed_continue: false,
            account: Default::default(),
        }
    }

    /// The signed presets of the generation this runtime would launch (the
    /// latest package when none is ready): what review admission ranks.
    pub(in crate::server::managed_calls) fn presets(
        &self,
        state: &AppState,
        provider: &str,
    ) -> serde_json::Value {
        let generation = self.generation.as_ref();
        super::super::super::agent_tools::presets_on(
            state,
            provider,
            generation.map(|g| (g.version.as_str(), g.digest.as_str())),
        )
    }
}

/// Where a managed child's Agent runtime runs, and whether it can. Prefer
/// the parent's runtime, then the host's Provider-specific order (a list with
/// `@execution`/`@parent` tokens alone defines that order), the execution
/// Machine, and other eligible Machines, trying one at capacity last. Split children run against
/// the execution Machine's snapshot through a keeper-enforced read-only
/// environment. Execution never moves.
pub(in crate::server::managed_calls) async fn child_runtime(
    state: &AppState,
    owner: Option<&str>,
    execution_machine: &str,
    parent_runtime: Option<&str>,
    provider: &str,
    profile: cowboy_provider_sdk::ManagedRuntimeProfile,
) -> (String, ProviderReadiness) {
    child_runtime_pinned(
        state,
        owner,
        execution_machine,
        parent_runtime,
        provider,
        profile,
        None,
    )
    .await
}

/// Whether `provider`'s image profile can run for this caller's placement.
pub(super) async fn images_run(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    machine_id: &str,
    provider: &str,
) -> bool {
    child_runtime(
        state,
        meta.owner_user_id.as_deref(),
        machine_id,
        Some(meta.machine_id.as_str()),
        provider,
        cowboy_provider_sdk::ManagedRuntimeProfile::ImageV1,
    )
    .await
    .1
    .available
}

/// `child_runtime`, preferring a runtime whose generation is `pinned` (the
/// digest admission recorded), so a claim finds the admitted generation
/// while it is still ready anywhere.
pub(in crate::server::managed_calls) async fn child_runtime_pinned(
    state: &AppState,
    owner: Option<&str>,
    execution_machine: &str,
    parent_runtime: Option<&str>,
    provider: &str,
    profile: cowboy_provider_sdk::ManagedRuntimeProfile,
    pinned: Option<&str>,
) -> (String, ProviderReadiness) {
    if profile == cowboy_provider_sdk::ManagedRuntimeProfile::ImageV1
        && state
            .machine_control
            .connection_protocol(execution_machine)
            .is_none()
    {
        return (
            execution_machine.into(),
            ProviderReadiness::unavailable("unsupported_capability"),
        );
    }
    // A context-only adapter starts only with a keeper-backed execution
    // descriptor, which only a split child supplies: never run it locally,
    // and never let a missing local login hide a remote one.
    let split_only = super::super::super::agent_tools::context_only(provider);
    // One lazy registry read serves both the fallback walk and capacity.
    let registry = tokio::sync::OnceCell::new();
    let registry = &registry;
    let machines = move || {
        registry.get_or_init(move || async move {
            match &state.store {
                Some(store) => store
                    .list_machines()
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|machine| !machine.revoked)
                    .collect::<Vec<_>>(),
                None => Vec::new(),
            }
        })
    };
    let candidates = runtime_candidates(
        state.supervisor.preferred_runtime_machines(provider),
        execution_machine,
        parent_runtime,
        split_only,
        async move {
            machines()
                .await
                .iter()
                .map(|machine| machine.id.clone())
                .collect()
        },
    );
    let skipped = move |candidate: &str, reason: &str| {
        tracing::info!(
            provider,
            execution_machine,
            candidate,
            reason,
            "managed call runtime candidate skipped"
        );
    };
    if split_only {
        skipped(execution_machine, "split_only");
    }
    select_child_runtime(
        candidates,
        execution_machine,
        split_only,
        pinned,
        move |runtime| async move {
            // A Provider being installed, upgraded or removed there cannot
            // start a child now; placement tries the next Machine.
            let changing = state
                .plugin_lifecycle_fences
                .read()
                .contains_key(&(runtime.clone(), provider.to_owned()));
            let readiness = if changing {
                skipped(&runtime, "provider_changing");
                return Some(ProviderReadiness::unavailable("provider_unavailable"));
            } else if runtime == execution_machine {
                provider_readiness(
                    state,
                    owner,
                    execution_machine,
                    execution_machine,
                    provider,
                    profile,
                )
                .await
            } else if !state.supervisor.runtime_allowed(provider, &runtime) {
                skipped(&runtime, "restricted");
                return None;
            } else if !state
                .project_placement
                .snapshot()
                .allows(&runtime, execution_machine)
            {
                skipped(&runtime, "placement_policy");
                return None;
            } else {
                runtime_readiness(state, owner, execution_machine, &runtime, provider, profile)
                    .await
            };
            if let Some(reason) = readiness.reason.filter(|_| !readiness.available) {
                skipped(&runtime, reason);
            }
            Some(readiness)
        },
        move |runtime| async move {
            use super::super::super::session_reclaim;
            // An idle Machine has room whatever its reported capacity.
            let full = session_reclaim::occupied(state, &runtime) > 0
                && machines().await.iter().any(|machine| {
                    machine.id == runtime && session_reclaim::at_capacity(state, machine)
                });
            if full {
                skipped(&runtime, "full");
            }
            full
        },
    )
    .await
}

/// Defer the registry walk until the earlier candidates have been exhausted.
/// In particular, a ready local runtime with no preferences needs no extra
/// registry query.
fn runtime_candidates<'a>(
    preferred: &'a [String],
    execution_machine: &'a str,
    parent_runtime: Option<&'a str>,
    split_only: bool,
    registered: impl Future<Output = Vec<String>> + Send + 'a,
) -> impl Stream<Item = String> + Send + 'a {
    let first = crate::project_placement::automatic_runtime_order(
        preferred,
        execution_machine,
        parent_runtime,
    )
    .into_iter()
    .map(str::to_owned)
    .chain((!split_only).then(|| execution_machine.to_owned()))
    .collect::<Vec<_>>();
    let registered = stream::once(async move {
        let mut machines = registered.await;
        machines.sort_unstable();
        stream::iter(machines)
    })
    .flatten();
    let mut seen = HashSet::new();
    stream::iter(first)
        .chain(registered)
        .filter(move |runtime| {
            ready((!split_only || runtime != execution_machine) && seen.insert(runtime.clone()))
        })
}

fn account_admission_blocked(readiness: &ProviderReadiness) -> bool {
    matches!(
        readiness.reason,
        Some("account_busy" | "broker_capability_missing")
    )
}

async fn select_child_runtime<Probe, Full>(
    candidates: impl Stream<Item = String> + Send,
    execution_machine: &str,
    split_only: bool,
    pinned: Option<&str>,
    mut probe: impl FnMut(String) -> Probe + Send,
    mut full: impl FnMut(String) -> Full + Send,
) -> (String, ProviderReadiness)
where
    Probe: Future<Output = Option<ProviderReadiness>> + Send,
    Full: Future<Output = bool> + Send,
{
    // Preserve the existing account-admission refusal for a context-only
    // Provider even though the execution Machine is not a launch candidate.
    if split_only
        && let Some(local) = probe(execution_machine.to_owned()).await
        && account_admission_blocked(&local)
    {
        return (execution_machine.to_owned(), local);
    }
    let on_pin = |readiness: &ProviderReadiness| {
        pinned.is_none_or(|digest| {
            readiness
                .generation
                .as_ref()
                .is_some_and(|generation| generation.digest == digest)
        })
    };
    let mut local_failure = ProviderReadiness::unavailable("provider_unavailable");
    let mut remote_reason = None;
    // The pinned generation first; else, as a context-only adapter's output
    // contract varies by generation, a runtime that enforces it over the
    // first one that merely runs.
    let mut fallback = None;
    // A ready Machine at its session capacity is chosen only when no
    // eligible Machine with room is ready.
    let mut full_fallback = None;
    futures::pin_mut!(candidates);
    while let Some(runtime) = candidates.next().await {
        let Some(readiness) = probe(runtime.clone()).await else {
            continue;
        };
        let local = runtime == execution_machine;
        // Do not hide account-admission errors or a local authentication
        // failure by falling back to another Machine.
        if account_admission_blocked(&readiness)
            || (local
                && !readiness.available
                && !matches!(
                    readiness.reason,
                    Some(
                        "runtime_policy"
                            | "provider_unavailable"
                            | "unsupported_capability"
                            | "execution_target_required"
                    )
                ))
        {
            return (runtime, readiness);
        }
        let preferred = if pinned.is_some() {
            on_pin(&readiness)
        } else {
            !split_only || readiness.structured_output
        };
        if readiness.available && full(runtime.clone()).await {
            full_fallback.get_or_insert((runtime, readiness));
            continue;
        }
        if readiness.available && preferred {
            return (runtime, readiness);
        }
        if readiness.available {
            fallback.get_or_insert((runtime, readiness));
        } else if local {
            local_failure = readiness;
        } else {
            remote_reason.get_or_insert(readiness.reason.unwrap_or("provider_unavailable"));
        }
    }
    if let Some(found) = fallback.or(full_fallback) {
        return found;
    }
    let readiness = match remote_reason {
        Some(reason) => ProviderReadiness::unavailable(reason),
        None if split_only => ProviderReadiness::unavailable("runtime_policy"),
        None => local_failure,
    };
    (execution_machine.to_owned(), readiness)
}

/// Whether a child of `provider` can run with its runtime on `runtime` and
/// its execution on `execution_machine`.
pub(in crate::server::managed_calls) async fn runtime_readiness(
    state: &AppState,
    owner: Option<&str>,
    execution_machine: &str,
    runtime: &str,
    provider: &str,
    profile: cowboy_provider_sdk::ManagedRuntimeProfile,
) -> ProviderReadiness {
    let readiness =
        provider_readiness(state, owner, runtime, execution_machine, provider, profile).await;
    if runtime == execution_machine || !readiness.available {
        return readiness;
    }
    let checked = match &readiness.generation {
        Some(generation) => remote_ready(state, execution_machine, runtime, generation).await,
        None => Err("provider_unavailable"),
    };
    match checked {
        Ok(()) => readiness,
        Err(reason) => ProviderReadiness::unavailable(reason),
    }
}

/// A split child needs both Machines to understand remote managed bindings
/// and the exact runtime Provider to accept the target's executor.
async fn remote_ready(
    state: &AppState,
    execution_machine: &str,
    runtime_machine: &str,
    generation: &super::super::super::ResolvedProviderGeneration,
) -> Result<(), &'static str> {
    for machine in [execution_machine, runtime_machine] {
        match state.machine_control.connection_protocol(machine) {
            Some(_) => {}
            None => return Err("machine_unavailable"),
        }
    }
    let executor = super::super::super::execution::sessions::executor(state, execution_machine)
        .await
        .map_err(|_| "machine_unavailable")?;
    if !super::super::super::execution::sessions::accepts(&generation.behavior, &executor) {
        return Err("unsupported_capability");
    }
    Ok(())
}

/// The one Account a call to `provider` runs on, resolved once and admitted
/// for agent-initiated use before generation selection or any child exists.
async fn call_account(
    state: &AppState,
    owner: Option<&str>,
    provider: &str,
) -> Result<crate::provider_account::ProviderAccountId, &'static str> {
    // A child runs on its owner's default subscription of the Provider, as a
    // session created without an explicit account would. A named default
    // needs its native login on this Machine; it never falls back.
    let explicit = crate::server::agents::calls::account(provider);
    let account = match owner {
        Some(owner) => {
            match super::super::super::provider_accounts::resolve_for_create(
                &state.accounts,
                owner,
                provider,
                explicit.as_ref(),
            )
            .await
            {
                Ok(account) => account,
                // A retired card default needs a named selection, not a sign-in.
                Err("named_account_required") => return Err("named_account_required"),
                Err(_) => return Err("authentication_required"),
            }
        }
        None => match super::super::super::provider_accounts::creatable_default(provider) {
            Ok(()) => Default::default(),
            Err(reason) => return Err(reason),
        },
    };
    // Managed calls are agent-initiated: an Account the owner kept for their
    // own sessions is refused on this exact resolution, before generation
    // selection or any child exists. Image calls take the same path.
    if let Some(owner) = owner
        && let Err(refusal) = crate::server::agents::agent_initiated_allowed(
            &state.accounts,
            owner,
            provider,
            &account,
            crate::server::agents::CallerKind::AgentInitiated,
        )
        .await
    {
        return Err(refusal.code);
    }
    Ok(account)
}

/// Whether the exact installed Provider on the target can run this request.
pub(in crate::server::managed_calls) async fn provider_readiness(
    state: &AppState,
    owner: Option<&str>,
    machine: &str,
    execution_machine: &str,
    provider: &str,
    profile: cowboy_provider_sdk::ManagedRuntimeProfile,
) -> ProviderReadiness {
    let unavailable = ProviderReadiness::unavailable;
    let account = match call_account(state, owner, provider).await {
        Ok(account) => account,
        Err(reason) => return unavailable(reason),
    };
    let Some(store) = state.store.as_ref() else {
        return unavailable("provider_unavailable");
    };
    let Ok(machines) = store.list_machines().await else {
        return unavailable("provider_unavailable");
    };
    let Some(record) = machines
        .iter()
        .find(|record| record.id == machine && !record.revoked)
    else {
        return unavailable("provider_unavailable");
    };
    if !state.runtime_router.connected(machine) {
        return unavailable("machine_unavailable");
    }
    if profile == cowboy_provider_sdk::ManagedRuntimeProfile::ImageV1
        && state.machine_control.connection_protocol(machine).is_none()
    {
        return unavailable("unsupported_capability");
    }
    // Host policy may pin a Provider's runtime to other Machines. A managed
    // child runs on the parent's execution Machine, never elsewhere.
    if !state.supervisor.runtime_allowed(provider, machine) {
        return unavailable("runtime_policy");
    }
    let inventory = super::super::super::execution::sessions::providers(record);
    if let Err(reason) = account_admission_ready(state, machine, provider, &account, None).await {
        return unavailable(reason);
    }
    let resolved = match owner {
        Some(owner) if !account.is_default() => {
            super::super::super::provider_accounts::registration::generation(
                &state.accounts,
                &inventory,
                provider,
                owner,
                &account,
                machine,
            )
            .await
        }
        _ => super::super::super::resolve_provider_generation(
            &state.provider_catalog,
            &state.plugin_catalog,
            &inventory,
            provider,
            state.provider_auth.status(provider).as_ref(),
        ),
    };
    let generation = match resolved {
        Ok(generation) => generation,
        Err(detail) => {
            return unavailable(
                if !account.is_default() || detail.contains("auth") || detail.contains("sign") {
                    "authentication_required"
                } else {
                    "provider_unavailable"
                },
            );
        }
    };
    let package = state
        .provider_catalog
        .package(provider, &generation.version, &generation.digest);
    if let Some(package) = &package
        && let Err(reason) = package
            .manifest
            .runtime
            .check_execution_target(machine, Some(execution_machine))
    {
        return unavailable(reason);
    }
    let arguments = package.as_ref().and_then(|package| {
        package
            .manifest
            .runtime
            .launch_arguments(Some(profile))
            .ok()
    });
    let supports = arguments.is_some();
    let output_contract = enforces_output(provider, arguments);
    let managed_continue = supports_managed_continue(
        provider,
        arguments,
        state.machine_control.supports_managed_resume(machine),
    );
    if !supports {
        return ProviderReadiness {
            available: false,
            reason: Some("unsupported_capability"),
            generation: Some(generation),
            structured_output: false,
            managed_continue: false,
            account,
        };
    }
    ProviderReadiness {
        available: true,
        reason: None,
        generation: Some(generation),
        account,
        // The managed read-only profile contract includes the native turn
        // constraint; an adapter declaring it must apply the schema.
        structured_output: profile == cowboy_provider_sdk::ManagedRuntimeProfile::ReadOnlyV1
            && output_contract,
        managed_continue,
    }
}

/// Whether `provider`'s managed launch `arguments` enforce a round's output
/// schema. A context-only adapter has no native schema constraint: it
/// enforces one only when its signed managed profile declares the contract.
pub(in crate::server::managed_calls) fn enforces_output(
    provider: &str,
    arguments: Option<&[cowboy_provider_sdk::RuntimeValue]>,
) -> bool {
    !super::super::super::agent_tools::context_only(provider)
        || arguments.is_some_and(|arguments| {
            arguments.iter().any(|argument| {
                matches!(argument, cowboy_provider_sdk::RuntimeValue::Literal(flag)
                    if flag == OUTPUT_CONTRACT_FLAG)
            })
        })
}

/// Whether `provider` can continue a hibernated managed child on `machine`.
/// A context-only adapter needs both its signed continuation flag and a
/// Machine whose worker binds `managed_session_id` in the sandbox descriptor.
pub(in crate::server::managed_calls) fn supports_managed_continue(
    provider: &str,
    arguments: Option<&[cowboy_provider_sdk::RuntimeValue]>,
    machine_managed_resume: bool,
) -> bool {
    !super::super::super::agent_tools::context_only(provider)
        || (machine_managed_resume
            && arguments.is_some_and(|arguments| {
                arguments.iter().any(|argument| {
                    matches!(argument, cowboy_provider_sdk::RuntimeValue::Literal(flag)
                        if flag == MANAGED_CONTINUE_FLAG)
                })
            }))
}

/// Whether `child` has a resumable native session ID when its Provider
/// requires trusted native-session binding for continuation.
pub(in crate::server::managed_calls) fn child_has_resumable_native_id(
    state: &AppState,
    child: &crate::core::SessionMeta,
) -> bool {
    !super::super::super::agent_tools::context_only(&child.provider)
        || state
            .hub
            .agent_session_id_for_resume(&child.id)
            .as_deref()
            .is_some_and(|id| !id.trim().is_empty())
}

pub(in crate::server::managed_calls) fn child_continuable_under_fence(
    state: &AppState,
    child_session_id: &str,
) -> bool {
    !state
        .managed_calls
        .retiring
        .lock()
        .contains(child_session_id)
        && state
            .hub
            .session_info(child_session_id)
            .is_some_and(|child| {
                !child.meta.closing && child_has_resumable_native_id(state, &child.meta)
            })
}

/// Verify an existing child before quiescing it, returning the exact
/// resumable native ID that must still match at worker launch when continuing
/// a context-only child.
pub(in crate::server::managed_calls) fn expected_resume_for_reconfirm(
    state: &AppState,
    record: &crate::managed_calls::lifecycle::Record,
    request: &crate::managed_calls::Request,
) -> Result<Option<String>, &'static str> {
    if !matches!(
        request.conversation,
        crate::managed_calls::Conversation::Continue { .. }
    ) || !super::super::super::agent_tools::context_only(&record.provider)
    {
        return Ok(None);
    }
    state
        .hub
        .agent_session_id_for_resume(&record.child_session_id)
        .filter(|id| !id.trim().is_empty())
        .map(Some)
        .ok_or("conversation_unavailable")
}

pub(in crate::server::managed_calls) fn check_existing_child_before_quiesce(
    state: &AppState,
    child: &crate::core::SessionMeta,
    request: &crate::managed_calls::Request,
    profile: cowboy_provider_sdk::ManagedRuntimeProfile,
) -> Result<Option<String>, &'static str> {
    if !request.output.is_text() && !pinned_child_enforces_output(state, child, profile) {
        return Err("unsupported_capability");
    }
    if matches!(
        request.conversation,
        crate::managed_calls::Conversation::Continue { .. }
    ) {
        let expected_resume = if super::super::super::agent_tools::context_only(&child.provider) {
            let Some(native_id) = state
                .hub
                .agent_session_id_for_resume(&child.id)
                .filter(|id| !id.trim().is_empty())
            else {
                return Err("conversation_unavailable");
            };
            Some(native_id)
        } else {
            None
        };
        if !pinned_child_supports_continue(state, child, profile) {
            return Err("unsupported_capability");
        }
        return Ok(expected_resume);
    }
    Ok(None)
}

/// Whether an existing child's pinned signed generation enforces Cowboy's
/// structured output contract for `profile`.
pub(in crate::server::managed_calls) fn pinned_child_enforces_output(
    state: &AppState,
    child: &crate::core::SessionMeta,
    profile: cowboy_provider_sdk::ManagedRuntimeProfile,
) -> bool {
    let package = state.provider_catalog.package(
        &child.provider,
        &child.provider_version,
        &child.provider_generation_digest,
    );
    let arguments = package
        .as_ref()
        .and_then(|pkg| pkg.manifest.runtime.launch_arguments(Some(profile)).ok());
    enforces_output(&child.provider, arguments)
}

/// Whether an existing child's pinned signed generation AND pinned runtime
/// Machine support managed continuation for `profile`.
pub(in crate::server::managed_calls) fn pinned_child_supports_continue(
    state: &AppState,
    child: &crate::core::SessionMeta,
    profile: cowboy_provider_sdk::ManagedRuntimeProfile,
) -> bool {
    let package = state.provider_catalog.package(
        &child.provider,
        &child.provider_version,
        &child.provider_generation_digest,
    );
    let arguments = package
        .as_ref()
        .and_then(|pkg| pkg.manifest.runtime.launch_arguments(Some(profile)).ok());
    supports_managed_continue(
        &child.provider,
        arguments,
        state
            .machine_control
            .supports_managed_resume(&child.machine_id),
    )
}

/// Readiness of an existing parent-owned child's exact pinned runtime Machine,
/// account, and signed Provider generation (never probing another Machine or a
/// newer fresh-child generation).
pub(in crate::server::managed_calls) async fn pinned_child_readiness(
    state: &AppState,
    execution_machine: &str,
    child: &crate::core::SessionMeta,
    profile: cowboy_provider_sdk::ManagedRuntimeProfile,
) -> Result<
    (
        Option<(String, String)>,
        crate::provider_account::ProviderAccountId,
        bool,
        bool,
    ),
    &'static str,
> {
    let Some(store) = state.store.as_ref() else {
        return Err("provider_unavailable");
    };
    let Ok(machines) = store.list_machines().await else {
        return Err("provider_unavailable");
    };
    if !machines
        .iter()
        .any(|record| record.id == child.machine_id && !record.revoked)
    {
        return Err("provider_unavailable");
    }
    if !state.runtime_router.connected(&child.machine_id) {
        return Err("machine_unavailable");
    }
    if !state
        .supervisor
        .runtime_allowed(&child.provider, &child.machine_id)
    {
        return Err("runtime_policy");
    }
    if child.machine_id != execution_machine
        && (state
            .machine_control
            .connection_protocol(execution_machine)
            .is_none()
            || state
                .machine_control
                .connection_protocol(&child.machine_id)
                .is_none())
    {
        return Err("machine_unavailable");
    }
    account_admission_ready(
        state,
        &child.machine_id,
        &child.provider,
        &child.provider_account_id,
        Some(&child.id),
    )
    .await?;
    let package = state.provider_catalog.package(
        &child.provider,
        &child.provider_version,
        &child.provider_generation_digest,
    );
    if let Some(package) = &package {
        let target = child
            .execution_binding
            .as_ref()
            .and_then(|binding| binding.for_runtime(&child.machine_id, &child.cwd).ok());
        package.manifest.runtime.check_execution_target(
            &child.machine_id,
            target.as_ref().map(|b| b.environment.machine_id.as_str()),
        )?;
    }
    let arguments = package
        .as_ref()
        .and_then(|pkg| pkg.manifest.runtime.launch_arguments(Some(profile)).ok());
    if super::super::super::agent_tools::context_only(&child.provider) && arguments.is_none() {
        return Err("unsupported_capability");
    }
    if package.is_some() && arguments.is_none() {
        return Err("unsupported_capability");
    }
    let structured_output = profile == cowboy_provider_sdk::ManagedRuntimeProfile::ReadOnlyV1
        && enforces_output(&child.provider, arguments);
    let managed_continue = supports_managed_continue(
        &child.provider,
        arguments,
        state
            .machine_control
            .supports_managed_resume(&child.machine_id),
    );
    let generation = (!child.provider_version.is_empty()
        || !child.provider_generation_digest.is_empty())
    .then(|| {
        (
            child.provider_version.clone(),
            child.provider_generation_digest.clone(),
        )
    });
    Ok((
        generation,
        child.provider_account_id.clone(),
        structured_output,
        managed_continue,
    ))
}

async fn account_admission_ready(
    state: &AppState,
    machine: &str,
    provider: &str,
    account: &crate::provider_account::ProviderAccountId,
    session: Option<&str>,
) -> Result<(), &'static str> {
    state
        .machine_control
        .check_account_admission(machine, provider, account)?;
    if state
        .machine_control
        .account_is_serialized(machine, provider, account)
    {
        let holder = state
            .machine_control
            .query_account_admission(machine, provider, account)
            .await
            .map_err(|_| "broker_capability_missing")?;
        if holder.is_some_and(|holder| {
            holder.busy.holder_kind
                != crate::machine_protocol::account_admission::HolderKind::Worker
                || session.is_none()
                || holder.session_id.as_deref() != session
                || holder.state
                    == crate::machine_protocol::account_admission::AdmissionState::Stopping
        }) {
            return Err("account_busy");
        }
    }
    Ok(())
}

#[cfg(test)]
mod placement_tests {
    use super::*;
    use crate::project_placement::RuntimePreferences;

    fn available(digest: &str, structured_output: bool) -> ProviderReadiness {
        ProviderReadiness {
            available: true,
            reason: None,
            generation: Some(crate::server::ResolvedProviderGeneration {
                version: "test".into(),
                digest: digest.into(),
                auth_generation: None,
                behavior: crate::provider::legacy_behavior("codex"),
                named_carry: None,
                service_lineage: false,
                retention_minimum: 0,
            }),
            structured_output,
            managed_continue: false,
            account: Default::default(),
        }
    }

    #[tokio::test]
    async fn parent_runtime_wins_or_falls_back_to_preferred_then_execution() {
        let preferences = RuntimePreferences::parse(&[
            "codex=ovh".into(),
            "claude-code=ovh".into(),
            "antigravity=hawk".into(),
        ])
        .unwrap();
        // The requested Provider is independent of which Provider owns the
        // parent. All three may reuse an eligible split parent.
        for (provider, execution, parent, unavailable, expected) in [
            ("codex", "hawk", Some("ovh"), None, "ovh"),
            ("claude-code", "hawk", Some("ovh"), None, "ovh"),
            ("antigravity", "hawk", Some("ovh"), None, "ovh"),
            ("codex", "hawk", Some("hawk"), None, "hawk"),
            ("codex", "hawk", Some("falcon"), None, "falcon"),
            ("codex", "hawk", None, None, "ovh"),
            ("codex", "hawk", Some("falcon"), Some("falcon"), "ovh"),
            ("codex", "hawk", Some("ovh"), Some("ovh"), "hawk"),
            ("claude-code", "hawk", Some("hawk"), None, "ovh"),
            ("antigravity", "hawk", Some("hawk"), None, "ovh"),
            ("antigravity", "falcon", Some("falcon"), None, "hawk"),
        ] {
            let split_only = crate::server::agent_tools::context_only(provider);
            let (runtime, readiness) = select_child_runtime(
                runtime_candidates(
                    preferences.preferred(provider),
                    execution,
                    parent,
                    split_only,
                    ready(vec!["ovh".into(), "falcon".into(), "hawk".into()]),
                ),
                execution,
                split_only,
                None,
                |runtime| {
                    ready(Some(if provider == "claude-code" && runtime != "ovh" {
                        ProviderReadiness::unavailable("runtime_policy")
                    } else if unavailable == Some(runtime.as_str())
                        || (provider == "antigravity" && execution == "hawk" && runtime == "falcon")
                    {
                        ProviderReadiness::unavailable("provider_unavailable")
                    } else {
                        available("installed", true)
                    }))
                },
                |_| ready(false),
            )
            .await;
            // Hawk is excluded for split-only calls, and Falcon has no ready
            // Antigravity installation for the Hawk target.
            assert_eq!(runtime, expected, "{provider}:{execution}:{parent:?}");
            assert!(readiness.available);
        }
    }

    #[tokio::test]
    async fn unavailable_parent_and_preference_fall_back_to_execution() {
        let (runtime, readiness) = select_child_runtime(
            runtime_candidates(
                &["ovh".into()],
                "hawk",
                Some("falcon"),
                false,
                ready(vec![]),
            ),
            "hawk",
            false,
            None,
            |runtime| {
                ready((runtime != "falcon").then(|| {
                    if runtime == "ovh" {
                        ProviderReadiness::unavailable("machine_unavailable")
                    } else {
                        available("installed", true)
                    }
                }))
            },
            |_| ready(false),
        )
        .await;
        assert_eq!(runtime, "hawk");
        assert!(readiness.available);
    }

    #[tokio::test]
    async fn candidate_order_is_stable_and_deduplicated() {
        let preferences = ["zeta".into(), "hawk".into(), "ovh".into()];
        for (preferred, split_only, expected) in [
            (
                &preferences[..],
                false,
                vec!["ovh", "zeta", "hawk", "beta", "gamma"],
            ),
            (&preferences[..], true, vec!["ovh", "zeta", "beta", "gamma"]),
            (&[][..], false, vec!["ovh", "hawk", "beta", "gamma", "zeta"]),
            (&[][..], true, vec!["ovh", "beta", "gamma", "zeta"]),
        ] {
            let candidates = runtime_candidates(
                preferred,
                "hawk",
                Some("ovh"),
                split_only,
                ready(vec![
                    "zeta".into(),
                    "gamma".into(),
                    "hawk".into(),
                    "beta".into(),
                    "ovh".into(),
                ]),
            )
            .collect::<Vec<_>>()
            .await;
            assert_eq!(candidates, expected);
        }
        let (runtime, readiness) = select_child_runtime(
            runtime_candidates(&[], "hawk", Some("ovh"), false, async {
                panic!("parent-first admission must not walk other Machines");
            }),
            "hawk",
            false,
            None,
            |_| ready(Some(available("installed", true))),
            |_| ready(false),
        )
        .await;
        assert_eq!(runtime, "ovh");
        assert!(readiness.available);
    }

    #[tokio::test]
    async fn pins_and_split_output_contracts_outrank_an_earlier_ready_fallback() {
        for (split_only, pin, preferred) in [
            (false, Some("pinned"), "ovh"),
            (false, Some("pinned"), "hawk"),
            (true, None, "hawk"),
        ] {
            let execution = if split_only { "falcon" } else { "hawk" };
            for matching in [true, false] {
                let (runtime, readiness) = select_child_runtime(
                    runtime_candidates(
                        &[preferred.into()],
                        execution,
                        Some("ovh"),
                        split_only,
                        ready(vec!["spare".into()]),
                    ),
                    execution,
                    split_only,
                    pin,
                    |runtime| {
                        let matches = matching && runtime == "spare";
                        ready(Some(available(
                            if matches { "pinned" } else { "older" },
                            matches,
                        )))
                    },
                    |_| ready(false),
                )
                .await;
                assert_eq!(runtime, if matching { "spare" } else { "ovh" });
                assert!(readiness.available);
            }
        }
    }

    #[tokio::test]
    async fn placement_tokens_order_native_execution_before_the_parent() {
        let preferences = RuntimePreferences::parse(&[
            "codex=@execution".into(),
            "codex=ovh".into(),
            "antigravity=@execution".into(),
            "antigravity=ovh".into(),
        ])
        .unwrap();
        let registered = || ready(vec!["falcon".into(), "hawk".into(), "ovh".into()]);
        // A Claude parent on OVH no longer pulls a Codex child onto OVH.
        assert_eq!(
            runtime_candidates(
                preferences.preferred("codex"),
                "falcon",
                Some("ovh"),
                false,
                registered()
            )
            .collect::<Vec<_>>()
            .await,
            ["falcon", "ovh", "hawk"]
        );
        // Split-only Antigravity never resolves @execution to the execution
        // Machine itself.
        assert_eq!(
            runtime_candidates(
                preferences.preferred("antigravity"),
                "falcon",
                Some("ovh"),
                true,
                registered()
            )
            .collect::<Vec<_>>()
            .await,
            ["ovh", "hawk"]
        );
        let (runtime, _) = select_child_runtime(
            runtime_candidates(
                preferences.preferred("antigravity"),
                "falcon",
                Some("hawk"),
                true,
                registered(),
            ),
            "falcon",
            true,
            None,
            |_| ready(Some(available("installed", true))),
            |_| ready(false),
        )
        .await;
        assert_eq!(runtime, "ovh");
        // Without tokens the parent still comes first.
        let literal = RuntimePreferences::parse(&["codex=hawk".into()]).unwrap();
        assert_eq!(
            runtime_candidates(
                literal.preferred("codex"),
                "falcon",
                Some("ovh"),
                false,
                registered()
            )
            .collect::<Vec<_>>()
            .await,
            ["ovh", "hawk", "falcon"]
        );
    }

    #[tokio::test]
    async fn wildcard_preference_runs_natively_or_falls_back_to_ovh() {
        let preferences =
            RuntimePreferences::parse(&["*=@execution".into(), "*=ovh".into()]).unwrap();
        for (provider, changing_locally, expected) in [
            ("codex", false, "hawk"),
            // A fenced local Provider reports provider_unavailable.
            ("codex", true, "ovh"),
            // Restricted to OVH: the local probe reports runtime_policy.
            ("claude-code", false, "ovh"),
            // Split-only: never the execution Machine itself.
            ("antigravity", false, "ovh"),
        ] {
            let split_only = crate::server::agent_tools::context_only(provider);
            let (runtime, readiness) = select_child_runtime(
                runtime_candidates(
                    preferences.preferred(provider),
                    "hawk",
                    Some("ovh"),
                    split_only,
                    ready(vec!["falcon".into(), "hawk".into(), "ovh".into()]),
                ),
                "hawk",
                split_only,
                None,
                |runtime| {
                    ready(Some(if runtime != "hawk" {
                        available("installed", true)
                    } else if provider == "claude-code" {
                        ProviderReadiness::unavailable("runtime_policy")
                    } else if changing_locally {
                        ProviderReadiness::unavailable("provider_unavailable")
                    } else {
                        available("installed", true)
                    }))
                },
                |_| ready(false),
            )
            .await;
            assert_eq!(runtime, expected, "{provider}:{changing_locally}");
            assert!(readiness.available);
        }
    }

    #[tokio::test]
    async fn placement_skips_a_full_runtime_unless_every_ready_one_is_full() {
        let preferences =
            RuntimePreferences::parse(&["codex=@execution".into(), "codex=ovh".into()]).unwrap();
        for (full, expected) in [
            (&["hawk"][..], "ovh"),
            (&["hawk", "ovh"][..], "falcon"),
            (&["hawk", "ovh", "falcon"][..], "hawk"),
        ] {
            let (runtime, readiness) = select_child_runtime(
                runtime_candidates(
                    preferences.preferred("codex"),
                    "hawk",
                    Some("ovh"),
                    false,
                    ready(vec!["falcon".into()]),
                ),
                "hawk",
                false,
                None,
                |_| ready(Some(available("installed", true))),
                |runtime| ready(full.contains(&runtime.as_str())),
            )
            .await;
            assert_eq!(runtime, expected, "{full:?}");
            assert!(readiness.available);
        }
    }

    #[tokio::test]
    async fn placement_keeps_terminal_admission_refusals_and_legacy_failure_reporting() {
        for reason in ["account_busy", "broker_capability_missing"] {
            for (split_only, blocked) in [(false, "ovh"), (true, "hawk")] {
                let (runtime, readiness) = select_child_runtime(
                    runtime_candidates(&["ovh".into()], "hawk", None, split_only, ready(vec![])),
                    "hawk",
                    split_only,
                    None,
                    |runtime| {
                        ready(Some(if runtime == blocked {
                            ProviderReadiness::unavailable(reason)
                        } else {
                            available("installed", true)
                        }))
                    },
                    |_| ready(false),
                )
                .await;
                assert_eq!(runtime, blocked);
                assert_eq!(readiness.reason, Some(reason));
            }
        }
        let (runtime, readiness) = select_child_runtime(
            runtime_candidates(&[], "hawk", Some("hawk"), false, ready(vec!["ovh".into()])),
            "hawk",
            false,
            None,
            |runtime| {
                ready(Some(if runtime == "hawk" {
                    ProviderReadiness::unavailable("authentication_required")
                } else {
                    available("installed", true)
                }))
            },
            |_| ready(false),
        )
        .await;
        assert_eq!(runtime, "hawk");
        assert_eq!(readiness.reason, Some("authentication_required"));

        for (allow_remote, expected) in [(true, "machine_unavailable"), (false, "runtime_policy")] {
            let (runtime, readiness) = select_child_runtime(
                runtime_candidates(&[], "hawk", Some("ovh"), false, ready(vec!["spare".into()])),
                "hawk",
                false,
                None,
                |runtime| {
                    ready(match runtime.as_str() {
                        "hawk" => Some(ProviderReadiness::unavailable("runtime_policy")),
                        "ovh" if allow_remote => {
                            Some(ProviderReadiness::unavailable("machine_unavailable"))
                        }
                        "spare" if allow_remote => {
                            Some(ProviderReadiness::unavailable("provider_unavailable"))
                        }
                        _ => None,
                    })
                },
                |_| ready(false),
            )
            .await;
            assert_eq!(runtime, "hawk");
            assert_eq!(readiness.reason, Some(expected));
        }
    }
}

#[cfg(test)]
mod owner_policy_tests {
    use super::*;
    use crate::server::agents::tests_support::deny_parent;

    #[tokio::test]
    async fn a_call_never_runs_on_an_owner_started_only_account() {
        let fixture = crate::server::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let (owner, _) = deny_parent(state, "call-parent").await;
        // The account is the owner's only `codex` Account: made the default,
        // it is what a call resolves, and the single resolution is refused
        // even for image calls and without any Machine.
        let db = state.store.as_ref().unwrap();
        let registry = db.provider_accounts(&owner).await.unwrap();
        let id = registry.accounts[0].id.clone();
        db.mutate_provider_accounts(
            &owner,
            "default-codex",
            &crate::store::provider_accounts::Mutation {
                expected_revision: registry.revision,
                change: crate::store::provider_accounts::Change::SetDefault {
                    provider_id: "codex".into(),
                    id,
                },
            },
        )
        .await
        .unwrap();
        for profile in [
            provider_sdk::ManagedRuntimeProfile::ReadOnlyV1,
            provider_sdk::ManagedRuntimeProfile::ImageV1,
        ] {
            let readiness =
                provider_readiness(state, Some(&owner), "hawk", "hawk", "codex", profile).await;
            assert!(!readiness.available);
            assert_eq!(readiness.reason, Some("agent_initiated_use_denied"));
        }
        assert_eq!(
            call_account(state, Some(&owner), "codex").await,
            Err("agent_initiated_use_denied")
        );
    }

    #[tokio::test]
    async fn call_account_honors_matrix_pi_defaults_and_owner_toggles() {
        use crate::server::capability_exposure::test_support::OWNER_ID;
        use crate::store::provider_accounts::agent_use::AgentInitiatedUse::{Allow, Deny};
        use crate::store::provider_accounts::{Change, Mutation};
        let fixture = crate::server::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let report = crate::config::check_text(
            crate::config::Scope::Service,
            "schema = 1\n[accounts]\nnative_claude_sessions = true\n",
            None,
        );
        state.service_config.reload(&report).unwrap();
        let db = state.store.as_ref().unwrap();
        for (provider, raw, default_allowed) in [
            (
                "matrix-pi-gemini",
                include_str!("../../../../../../plugins/matrix-pi-gemini/provider.json"),
                true,
            ),
            (
                "matrix-pi-openai",
                include_str!("../../../../../../plugins/matrix-pi-openai/provider.json"),
                false,
            ),
        ] {
            let source: provider_sdk::StandardProviderSource = serde_json::from_str(raw).unwrap();
            let package = provider_sdk::build_package(source.compile().unwrap()).unwrap();
            state.provider_catalog.install_fixture_package(package);
            let rev = db.provider_accounts(OWNER_ID).await.unwrap().revision;
            crate::server::provider_accounts::update_value(
                &state.accounts,
                OWNER_ID,
                &format!("create-{provider}"),
                &Mutation {
                    expected_revision: rev,
                    change: Change::Create {
                        provider_id: provider.into(),
                        label: provider.into(),
                    },
                },
            )
            .await
            .unwrap();
            let registry = db.provider_accounts(OWNER_ID).await.unwrap();
            let id = registry
                .accounts
                .iter()
                .find(|a| a.provider_id == provider)
                .unwrap()
                .id
                .clone();
            crate::server::provider_accounts::update_value(
                &state.accounts,
                OWNER_ID,
                &format!("default-{provider}"),
                &Mutation {
                    expected_revision: registry.revision,
                    change: Change::SetDefault {
                        provider_id: provider.into(),
                        id: id.clone(),
                    },
                },
            )
            .await
            .unwrap();
            if default_allowed {
                assert_eq!(
                    call_account(state, Some(OWNER_ID), provider).await,
                    Ok(id.clone())
                );
            } else {
                assert_eq!(
                    call_account(state, Some(OWNER_ID), provider).await,
                    Err("agent_initiated_use_denied")
                );
            }
            let rev = db.provider_accounts(OWNER_ID).await.unwrap().revision;
            crate::server::provider_accounts::update_value(
                &state.accounts,
                OWNER_ID,
                &format!("toggle-1-{provider}"),
                &Mutation {
                    expected_revision: rev,
                    change: Change::SetAgentInitiatedUse {
                        id: id.clone(),
                        value: if default_allowed { Deny } else { Allow },
                    },
                },
            )
            .await
            .unwrap();
            if default_allowed {
                assert_eq!(
                    call_account(state, Some(OWNER_ID), provider).await,
                    Err("agent_initiated_use_denied")
                );
                let readiness = provider_readiness(
                    state,
                    Some(OWNER_ID),
                    "hawk",
                    "hawk",
                    provider,
                    provider_sdk::ManagedRuntimeProfile::ReadOnlyV1,
                )
                .await;
                assert!(!readiness.available);
                assert_eq!(readiness.reason, Some("agent_initiated_use_denied"));
            } else {
                assert_eq!(
                    call_account(state, Some(OWNER_ID), provider).await,
                    Ok(id.clone())
                );
            }
            let rev = db.provider_accounts(OWNER_ID).await.unwrap().revision;
            crate::server::provider_accounts::update_value(
                &state.accounts,
                OWNER_ID,
                &format!("toggle-2-{provider}"),
                &Mutation {
                    expected_revision: rev,
                    change: Change::SetAgentInitiatedUse {
                        id: id.clone(),
                        value: if default_allowed { Allow } else { Deny },
                    },
                },
            )
            .await
            .unwrap();
            assert_eq!(
                call_account(state, Some(OWNER_ID), provider).await.is_ok(),
                default_allowed
            );
        }
    }
}

#[cfg(test)]
mod output_tests {
    use cowboy_provider_sdk::RuntimeValue;

    use super::*;

    #[test]
    fn only_a_declared_output_contract_makes_antigravity_structured() {
        let literal = |text: &str| RuntimeValue::Literal(text.to_owned());
        let old = [
            literal("acp"),
            literal("--cowboy-managed-profile=read-only-v1"),
        ];
        let new = [
            literal("acp"),
            literal("--cowboy-managed-profile=read-only-v1"),
            literal(OUTPUT_CONTRACT_FLAG),
        ];
        assert!(!enforces_output("antigravity", Some(&old)));
        assert!(!enforces_output("antigravity", None));
        assert!(enforces_output("antigravity", Some(&new)));
        // Codex and Claude constrain the turn natively.
        assert!(enforces_output("codex", Some(&old)));
        assert!(enforces_output("claude-code", None));
        let with_continue = [
            literal("acp"),
            literal("--cowboy-managed-profile=read-only-v1"),
            literal(OUTPUT_CONTRACT_FLAG),
            literal(MANAGED_CONTINUE_FLAG),
        ];
        assert!(!supports_managed_continue("antigravity", Some(&new), true));
        assert!(!supports_managed_continue(
            "antigravity",
            Some(&with_continue),
            false
        ));
        assert!(supports_managed_continue(
            "antigravity",
            Some(&with_continue),
            true
        ));
        assert!(supports_managed_continue("codex", Some(&old), false));
    }
}
