//! Registration has already resolved the provider/account and the execution
//! target. Recheck those decisions before reserving the durable binding.
use super::*;
tokio::task_local! {
 pub(in crate::server) static FRESH_WEB: std::sync::Arc<std::sync::atomic::AtomicBool>;
}
mod advance;
mod dispatch;
mod eligibility;
pub use advance::install;
pub(in crate::server) use eligibility::allows_call;
mod live;
tokio::task_local! {
 pub(in crate::server) static CONTINUATION: String;
}

#[cfg(test)]
mod parity;
#[cfg(test)]
mod resume_tests;
use crate::store::policy_profiles::{EffectivePolicy, Floor, Input};
pub(in crate::server) use dispatch::{Admission, admit_dispatch};
pub(in crate::server) use live::{RESUME_RETRY, check, resume_child};

fn floor(kind: Input, id: &str, revision: u64, policy: EffectivePolicy) -> Floor {
    Floor {
        kind,
        id: id.into(),
        revision,
        policy,
    }
}

struct Target<'a> {
    owner: &'a str,
    agent: &'a str,
    revision: i64,
    runtime: &'a str,
    execution: &'a str,
    initiated: bool,
    credential: Option<u64>,
    workspace: Option<&'a str>,
}

fn placement(machine: &str) -> EffectivePolicy {
    EffectivePolicy {
        placements: Some([machine.to_owned()].into()),
        ..EffectivePolicy::default()
    }
}

fn global_policy(state: &AppState, provider: &str) -> EffectivePolicy {
    tool_policy(&agent_tools::agent_defaults(state, provider).0)
}
pub(in crate::server) fn tool_policy(tools: &agent_tools::AgentTools) -> EffectivePolicy {
    let mut denials = std::collections::BTreeSet::new();
    if !tools.memory.tools {
        denials.insert("memory_tools".into());
    }
    if !tools.memory.recall {
        denials.insert("memory_recall".into());
    }
    if !tools.calls.enabled {
        denials.insert("calls".into());
    }
    if !tools.calls.images {
        denials.insert("images".into());
    }
    if !tools.calls.self_images {
        denials.insert("self_images".into());
    }
    EffectivePolicy {
        denials,
        targets: Some(
            tools
                .calls
                .targets
                .iter()
                .filter(|_| tools.calls.enabled)
                .map(|t| t.agent.clone())
                .collect(),
        ),
        delegation: Some(if tools.calls.enabled {
            u32::from(tools.calls.max_per_turn)
        } else {
            0
        }),
        concurrency: Some(u32::from(tools.calls.max_concurrent)),
        ..EffectivePolicy::default()
    }
}
pub(super) fn compatible_profile(rows: &[Floor], d: &AgentRevision) -> Result<EffectivePolicy> {
    let mut maximum = EffectivePolicy::default();
    for row in rows {
        maximum.restrict(&row.policy);
    }
    let legacy = EffectivePolicy {
        tools: d.tool_ceiling(),
        concurrency: Some(d.concurrency),
        ..EffectivePolicy::default()
    };
    maximum
        .rollback_parity(&legacy)
        .map_err(|reason| anyhow::anyhow!("{reason:?}"))?;

    Ok(legacy)
}
pub(in crate::server) async fn preview_target(
    state: &AppState,
    owner: &str,
    b: &Binding,
    runtime: &str,
    execution: &str,
    workspace: &str,
    credential: Option<u64>,
) -> bool {
    inputs(
        state,
        Target {
            owner,
            agent: &b.id,
            revision: b.revision,
            runtime,
            execution,
            initiated: false,
            credential,
            workspace: Some(workspace),
        },
    )
    .await
    .is_ok()
}
async fn inputs(state: &AppState, target: Target<'_>) -> Result<Vec<Floor>> {
    checked_inputs(state, target, None).await
}

async fn checked_inputs(
    state: &AppState,
    target: Target<'_>,
    mut resume: Option<(
        &crate::store::policy_profiles::snapshot::Snapshot,
        &mut live::Resume,
    )>,
) -> Result<Vec<Floor>> {
    let Target {
        owner,
        agent,
        revision,
        runtime,
        execution,
        initiated,
        credential,
        workspace,
    } = target;
    let db = store(state)?;
    let d = db
        .agent_revision(owner, agent, revision)
        .await?
        .context("agent_not_found")?;
    let registry = db.provider_accounts(owner).await?;
    let member = registry
        .accounts
        .iter()
        .find(|m| m.id.as_str() == d.account_id && m.available())
        .context("account_unavailable")?;
    let provider = catalog::admit_pinned(&state.accounts, &registry, &d)
        .await
        .map_err(anyhow::Error::msg)?;
    let manifest = catalog::manifest(state, &provider)?;
    ensure!(
        state
            .project_placement
            .snapshot()
            .allows(runtime, execution),
        "placement_denied"
    );
    if !state.supervisor.runtime_allowed(&provider, runtime) {
        let (_, pending) = resume.as_mut().context("placement_denied")?;
        let key = db
            .machine_public_key(runtime)
            .await?
            .context("machine_unavailable")?;
        ensure!(
            state
                .supervisor
                .runtime_can_await_evidence(&provider, runtime, &key),
            "placement_denied"
        );
        // A valid first reply may have arrived during the enrollment read.
        ensure!(
            state
                .machine_control
                .connection_protocol(runtime)
                .is_none_or(|(token, _)| token.initial_witness_pending())
                || pending.awaits_renewal
                || state.supervisor.runtime_allowed(&provider, runtime),
            "placement_denied"
        );
        pending.deferred = true;
    }
    let mut rows = account_floors(
        state, owner, member, &registry, &provider, initiated, credential,
    )
    .await?;
    let global = global_policy(state, &provider);
    let profiles = db.pinned_profiles(owner, agent, revision).await?;
    rows.extend(live::machine_floors(state, runtime, execution, resume).await?);
    let mut legacy = compatible_profile(&profiles, &d)?;
    agent_bounds(&mut legacy, &d, runtime, execution, workspace)?;
    rows.extend(profiles);
    let mut runtime_policy = placement(runtime);
    if manifest.runtime.isolation.is_some() {
        runtime_policy.denials.insert("unconfined_process".into());
    }
    if manifest.runtime.network.is_some() {
        runtime_policy.denials.insert("ipv6".into());
    }
    let backend = manifest.id;
    let mut defaults = db.global_floor(owner, &provider, global).await?;
    eligibility::qualify(&mut defaults.policy, &provider);
    rows.extend([
        defaults,
        floor(
            Input::Runtime,
            &backend,
            u64::from(manifest.runtime.driver_schema),
            runtime_policy,
        ),
        floor(
            Input::Workspace,
            workspace.unwrap_or(execution),
            1,
            placement(runtime),
        ),
        floor(Input::Agent, agent, u64::try_from(revision)?, legacy),
        floor(Input::User, owner, 1, EffectivePolicy::default()),
    ]);
    EffectivePolicy::resolve_shadowed(&rows).map_err(|reason| anyhow::anyhow!("{reason:?}"))?;
    Ok(rows)
}

pub(in crate::server) async fn implicit_selector(
    state: &AppState,
    owner: &str,
    provider: &str,
    account: &str,
    preset: Option<&str>,
) -> Result<Binding, String> {
    let (binding, expected) = match legacy(state, owner, provider, Some(account), preset).await {
        Ok(b) => (b, preset.map(str::to_owned)),
        // New accounts may have only the generated manifest default. Never
        // substitute it for an explicit, inherited, or ambiguous selection.
        Err("agent_not_found") if preset.is_none() => {
            let default = catalog::manifest(state, provider)
                .map_err(refusal("provider_unavailable"))?
                .configuration
                .presets
                .into_iter()
                .find(|p| p.is_default)
                .ok_or("agent_not_found")?
                .id;
            (
                legacy(state, owner, provider, Some(account), Some(&default)).await?,
                Some(default),
            )
        }
        Err(reason) => return Err(reason.into()),
    };
    verify_selector(&binding, expected.as_deref())?;
    Ok(binding)
}

fn verify_selector(binding: &Binding, preset: Option<&str>) -> Result<(), String> {
    let expected = preset.map(|value| {
        if value.contains('/') {
            value.to_owned()
        } else {
            format!("{}/{value}", binding.provider)
        }
    });
    if binding.preset != expected {
        return Err("policy_preset_mismatch".into());
    }
    Ok(())
}

/// Orchestrators use the parent's provider and account. Keep its immutable
/// Agent revision even when a different default has since been selected.
pub(in crate::server) async fn register_child(
    state: &AppState,
    registration: crate::core::SessionRegistration,
    parent: &crate::core::SessionMeta,
) -> Result<(), String> {
    reserve_orchestrated(state, &registration, parent).await?;
    provider_accounts::registration::register(
        &state.accounts,
        registration,
        parent.provider_auth_generation,
    )
    .await
}

async fn reserve_orchestrated(
    state: &AppState,
    registration: &crate::core::SessionRegistration,
    parent: &crate::core::SessionMeta,
) -> Result<(), String> {
    let db = state.store.as_ref().ok_or("unavailable")?;
    let pinned = db
        .frozen_policy(&parent.id)
        .await
        .map_err(refusal("parent_unavailable"))?
        .map(|s| {
            let scope = s.scope();
            Binding {
                id: scope.agent.clone(),
                revision: scope.revision,
                provider: parent.provider.clone(),
                account: parent.provider_account_id.clone(),
                pair: None,
                alias: None,
                route: None,
                preset: None,
                pin: None,
            }
        });
    Box::pin(reserve(
        state,
        registration,
        pinned.as_ref(),
        None,
        Some((&parent.id, false)),
        CallerKind::AgentInitiated,
        None,
    ))
    .await
}

/// Whether this session will run where MCP bindings can be mounted.
fn mounts_mcp(
    state: &AppState,
    registration: &crate::core::SessionRegistration,
    split: bool,
) -> Result<(), String> {
    if registration.system {
        return Err("system sessions cannot use MCP bindings".into());
    }
    if split || registration.execution_binding.is_some() {
        return Ok(());
    }
    mcp_bindings::local_generation_support(
        state,
        &registration.machine_id,
        &registration.provider,
        &registration.provider_version,
        &registration.provider_generation_digest,
    )
}

/// Directory defaults are suggestions. Discard unavailable authority before
/// freezing them, without relaxing an explicit Agent pin.
fn narrow_optional(
    signed: &mut Floor,
    floors: &[Floor],
    selection: &mut mcp_bindings::defaults::Selection,
) {
    signed.revision = 2;
    let mut optional = signed.policy.clone();
    for row in floors {
        optional.restrict(&row.policy);
    }
    signed.policy.mcp = optional.mcp;
    if !selection.bindings.is_empty() && signed.policy.mcp.as_ref().is_none_or(Vec::is_empty) {
        selection.skipped =
            Some("the session's policy allows none of the directory's MCP bindings".into());
    }
}

// Split placement must be fenced before the runtime returns its private cwd.
type CreationDirectory<'a> = (
    &'a crate::product_auth::ProductPrincipal,
    Option<&'a str>,
    Option<&'a str>,
);
pub(in crate::server) async fn reserve(
    state: &AppState,
    registration: &crate::core::SessionRegistration,
    binding: Option<&Binding>,
    preset: Option<&str>,
    lineage: Option<(&str, bool)>,
    caller: CallerKind,
    directory: Option<CreationDirectory<'_>>,
) -> Result<(), String> {
    if state.store.is_none() && !state.product_auth_enabled && binding.is_none() {
        return Ok(());
    }
    let source = CONTINUATION.try_with(Clone::clone).ok();
    let parent = source.as_deref().or_else(|| lineage.map(|(id, _)| id));
    let inherit_mcp = lineage.is_some_and(|(_, delegated)| delegated);

    let owner = registration
        .owner_user_id
        .as_deref()
        .ok_or("account_owner_required")?;
    let db = state.store.as_ref().ok_or("unavailable")?;
    let implicit;
    let b = if let Some(b) = binding {
        b
    } else {
        let provider = &registration.provider;
        let preset = preset.filter(|p| !p.is_empty());
        implicit = implicit_selector(
            state,
            owner,
            provider,
            registration.provider_account_id.as_str(),
            preset,
        )
        .await?;
        &implicit
    };
    if b.account != registration.provider_account_id || b.provider != registration.provider {
        return Err("policy_target_mismatch".into());
    }
    let runtime = &registration.machine_id;
    let execution = directory
        .and_then(|(_, _, machine)| machine.map(str::to_owned))
        .or_else(|| {
            registration.execution_binding.as_ref().and_then(|v| {
                v.decode()
                    .ok()
                    .map(|b| b.environment.machine_id)
                    .or_else(|| v.preparation().map(|p| p.machine_id))
            })
        });
    let mut floors = inputs(
        state,
        Target {
            owner,
            agent: &b.id,
            revision: b.revision,
            runtime,
            execution: execution.as_ref().unwrap_or(runtime),
            initiated: caller == CallerKind::AgentInitiated,
            credential: registration.provider_auth_generation,
            workspace: registration.workspace_id.as_deref(),
        },
    )
    .await
    .map_err(refusal("policy_unavailable"))?;
    if let Some(route) = &b.route {
        let id = route["id"]
            .as_str()
            .and_then(|id| id.strip_prefix('@'))
            .ok_or("invalid_route")?;
        let selected = db
            .agent_route(owner, id)
            .await
            .map_err(refusal("route_unavailable"))?
            .ok_or("missing_route")?;
        if route["revision"] != selected.revision
            || !selected.agent_ids.contains(&b.id)
            || selected
                .overlay
                .is_some_and(|o| !o.allowed_models.iter().any(|m| route["model"] == *m))
        {
            return Err("route_changed".into());
        }
        floors.push(floor(
            Input::Route,
            id,
            selected.revision.cast_unsigned(),
            placement(runtime),
        ));
    }
    if let Some(id) = parent {
        floors.push(
            Box::pin(parent_floor(state, owner, id, 1, None, None))
                .await
                .map_err(refusal("parent_unavailable"))?,
        );
    }
    let mut selection = if let Some((principal, folder, split)) = directory {
        mcp_bindings::defaults::selection(
            state,
            execution.as_ref().unwrap_or(runtime),
            principal,
            folder,
            parent.filter(|_| inherit_mcp),
            mounts_mcp(state, registration, split.is_some()),
        )
        .await?
    } else {
        mcp_bindings::defaults::Selection {
            required: true,
            ..Default::default()
        }
    };
    if directory.is_none() {
        floors.push(floor(
            Input::Call,
            "managed",
            1,
            EffectivePolicy {
                sandboxes: Some([crate::store::policy_profiles::Sandbox::ReadOnly].into()),
                ..Default::default()
            },
        ));
    }
    let epoch = format!("{:032x}", rand::random::<u128>());
    let mut signed = Floor::signed(epoch, selection.bindings.clone())
        .map_err(|reason| format!("invalid_signed_policy: {reason:?}"))?;
    if !selection.required {
        narrow_optional(&mut signed, &floors, &mut selection);
    }
    floors.push(signed);
    let ceiling = EffectivePolicy::resolve(&floors)
        .map_err(|reason| format!("policy_refused: {reason:?}"))?;
    if ceiling
        .placements
        .as_ref()
        .is_some_and(|ps| !ps.contains(runtime))
    {
        return Err("placement_denied".into());
    }
    reserve_policy(db, &registration.id, owner, b, &floors).await?;
    if let Some(reason) = selection.skipped {
        mcp_bindings::defaults::skip(&state.hub, &registration.id, reason);
    }
    cache_memory(state, &registration.id, 1, &ceiling);
    Ok(())
}

async fn reserve_policy(
    db: &crate::store::Store,
    session: &str,
    owner: &str,
    b: &Binding,
    floors: &[Floor],
) -> Result<(), String> {
    let result = if let Ok(changed) = FRESH_WEB.try_with(Clone::clone) {
        let result = db
            .reserve_head_policy(session, owner, &b.id, b.revision, floors)
            .await;
        if result
            .as_ref()
            .is_err_and(|e| e.to_string() == "agent_conflict")
        {
            changed.store(true, std::sync::atomic::Ordering::Release);
        }
        result
    } else {
        db.reserve_session_policy(session, owner, &b.id, b.revision, floors)
            .await
    };
    result.map_err(refusal("policy_refused"))?;
    Ok(())
}

pub async fn current(state: &AppState, session: &str) -> Result<Option<EffectivePolicy>> {
    evaluate(state, session, None).await
}

// A resume inspection can defer unavailable evidence to finish checking
// terminal denials. Never publish its partial result as a memory grant.
async fn evaluate(
    state: &AppState,
    session: &str,
    mut resume: Option<&mut live::Resume>,
) -> Result<Option<EffectivePolicy>> {
    let result = current_at(state, session, 0, resume.as_deref_mut()).await;
    let deferred = resume.is_some_and(|r| r.deferred);
    if let Some(info) = state.hub.session_info(session) {
        match &result {
            Ok(Some(policy)) if !deferred => {
                cache_memory(state, session, info.meta.active_agent_no, policy)
            }
            Ok(Some(_)) | Err(_) => {
                state
                    .hub
                    .set_memory_ceiling(session, info.meta.active_agent_no, false, false)
            }
            Ok(None) => {}
        }
    }
    result
}
pub(super) fn cache_memory(state: &AppState, id: &str, no: u32, p: &EffectivePolicy) {
    state.hub.set_memory_ceiling(
        id,
        no,
        !p.denials.contains("memory_tools"),
        !p.denials.contains("memory_recall"),
    );
}
// A legacy parent still bounds new descendants. Pin the reader generation so
// a missing post-cutover parent can never be mistaken for a legacy one.
async fn parent_floor(
    state: &AppState,
    owner: &str,
    id: &str,
    depth: usize,
    generation: Option<u64>,
    resume: Option<&mut live::Resume>,
) -> Result<Floor> {
    let meta = state.hub.session_info(id).context("parent_missing")?.meta;
    ensure!(
        meta.owner_user_id.as_deref() == Some(owner),
        "parent_scope_mismatch"
    );
    let (revision, mut policy) = match current_at(state, id, depth, resume).await? {
        Some(policy) => (1, policy),
        None => {
            let mut legacy = tool_policy(&agent_tools::effective(state, &meta));
            eligibility::qualify(&mut legacy, &meta.provider);
            legacy.mcp = Some(
                mcp_bindings::defaults::bindings_from_session(&state.hub, &meta)
                    .map_err(anyhow::Error::msg)?,
            );
            (2, legacy)
        }
    };
    ensure!(
        generation.is_none_or(|g| g == revision),
        "parent_generation_changed"
    );
    // The parent's runtime was checked by current_at. Each child must satisfy
    // its own placement floors while inheriting all other restrictions.
    policy.placements = None;
    Ok(floor(Input::Parent, id, revision, policy))
}

/// The execution Machine a session's binding names in every phase. A pending
/// recovery keeps the Machine of the binding it replaces, so its policy target
/// does not change while the recovery waits or resumes.
fn execution_machine(binding: &crate::execution_environment::ExecutionBinding) -> Option<String> {
    binding
        .decode()
        .ok()
        .map(|b| b.environment.machine_id)
        .or_else(|| binding.preparation().map(|p| p.machine_id))
        .or_else(|| {
            binding
                .recovery()
                .map(|r| r.previous.environment.machine_id)
        })
        .or_else(|| binding.automation_run().map(|r| r.execution_machine_id))
}

async fn current_at(
    state: &AppState,
    session: &str,
    depth: usize,
    mut resume: Option<&mut live::Resume>,
) -> Result<Option<EffectivePolicy>> {
    ensure!(depth < 64, "invalid_policy_lineage");
    let Some(db) = &state.store else {
        return Ok(None);
    };
    let Some(snapshot) = db.frozen_policy(session).await? else {
        return Ok(None);
    };
    let scope = snapshot.scope();
    let info = state.hub.session_info(session).context("session_missing")?;
    ensure!(
        info.meta.owner_user_id.as_deref() == Some(scope.owner.as_str())
            && info.meta.machine_id == scope.placement
            && i32::try_from(info.meta.active_agent_no)? == scope.agent_no,
        "session_policy_mismatch"
    );
    let execution = info
        .meta
        .execution_binding
        .as_ref()
        .and_then(execution_machine);
    ensure!(
        snapshot.input_id(Input::Caller) == Some(info.meta.provider_account_id.as_str())
            && snapshot.input_id(Input::WorkspaceMachine)
                == Some(execution.as_ref().unwrap_or(&scope.placement).as_str()),
        "policy_target_mismatch"
    );
    let mut floors = checked_inputs(
        state,
        Target {
            owner: &scope.owner,
            agent: &scope.agent,
            revision: scope.revision,
            runtime: &scope.placement,
            execution: execution.as_ref().unwrap_or(&scope.placement),
            initiated: snapshot.input_id(Input::Trigger) != Some("person"),
            credential: info.meta.provider_auth_generation,
            workspace: info.meta.workspace_id.as_deref(),
        },
        resume.as_deref_mut().map(|r| (&snapshot, r)),
    )
    .await?;
    if let Some(parent) = snapshot.input_id(Input::Parent) {
        floors.push(
            Box::pin(parent_floor(
                state,
                &scope.owner,
                parent,
                depth + 1,
                snapshot.input_revision(Input::Parent),
                resume,
            ))
            .await?,
        );
    }
    live::refresh(state, &snapshot, &info.meta, &mut floors).await?;
    let policy = snapshot
        .enforce(floors)
        .map_err(|reason| anyhow::anyhow!("{reason:?}"))?;
    ensure!(
        policy
            .placements
            .as_ref()
            .is_some_and(|m| m.contains(&scope.placement))
            && !policy.denials.contains("dispatch")
            && policy
                .actions
                .as_ref()
                .is_none_or(|v| v.contains("dispatch"))
            && policy.spend_micros.is_none()
            && policy.approvals.is_empty(),
        "dispatch_refused"
    );
    Ok(Some(policy))
}

/// Real P7-resolved current floors, policy revision, and optional recorded
/// pre-P7 legacy maximum for Wave P10-B2 session effect admission.
pub(in crate::server) struct P10LiveFloors {
    pub floors: Vec<Floor>,
    pub policy_revision: i64,
    pub recorded_pre_p7_legacy_maximum: Option<EffectivePolicy>,
}

/// Resolve the real live P7 floors and revisions for `meta`, or the recorded
/// pre-P7 session limits for legacy sessions without a frozen snapshot.
/// Fails closed if required store/machine/policy inputs cannot be resolved.
pub(in crate::server) async fn resolve_live_floors_for_p10(
    state: &AppState,
    meta: &crate::core::SessionMeta,
) -> Result<P10LiveFloors> {
    let db = store(state)?;
    let execution = meta
        .execution_binding
        .as_ref()
        .and_then(execution_machine)
        .unwrap_or_else(|| meta.machine_id.clone());

    if let Some(snapshot) = db.frozen_policy(&meta.id).await? {
        let scope = snapshot.scope();
        ensure!(
            meta.owner_user_id.as_deref() == Some(scope.owner.as_str())
                && meta.machine_id == scope.placement
                && i32::try_from(meta.active_agent_no)? == scope.agent_no,
            "session_policy_mismatch"
        );
        ensure!(
            snapshot.input_id(Input::Caller) == Some(meta.provider_account_id.as_str())
                && snapshot.input_id(Input::WorkspaceMachine) == Some(execution.as_str()),
            "policy_target_mismatch"
        );
        let mut floors = checked_inputs(
            state,
            Target {
                owner: &scope.owner,
                agent: &scope.agent,
                revision: scope.revision,
                runtime: &scope.placement,
                execution: &execution,
                initiated: snapshot.input_id(Input::Trigger) != Some("person"),
                credential: meta.provider_auth_generation,
                workspace: meta.workspace_id.as_deref(),
            },
            None,
        )
        .await?;
        if let Some(parent) = snapshot.input_id(Input::Parent) {
            floors.push(
                Box::pin(parent_floor(
                    state,
                    &scope.owner,
                    parent,
                    1,
                    snapshot.input_revision(Input::Parent),
                    None,
                ))
                .await?,
            );
        }
        live::refresh(state, &snapshot, meta, &mut floors).await?;
        let rev_summary: Vec<(String, &str, u64)> = floors
            .iter()
            .map(|f| (format!("{:?}", f.kind), f.id.as_str(), f.revision))
            .collect();
        let policy_revision = i64::try_from(live::revision_of(&json!(rev_summary))?)?.max(1);
        return Ok(P10LiveFloors {
            floors,
            policy_revision,
            recorded_pre_p7_legacy_maximum: None,
        });
    }

    // Pre-P7 legacy session: assemble real live floors from machine/global/tool
    // state and compute the recorded pre-P7 maximum from live session ceilings.
    resolve_pre_p7_floors(state, meta, &execution).await
}

async fn resolve_pre_p7_floors(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    execution: &str,
) -> Result<P10LiveFloors> {
    let mut floors = live::machine_floors(state, &meta.machine_id, execution, None).await?;
    let tools = agent_tools::effective(state, meta);
    let mut legacy = tool_policy(&tools);
    eligibility::qualify(&mut legacy, &meta.provider);
    legacy.mcp = Some(
        mcp_bindings::defaults::bindings_from_session(&state.hub, meta)
            .map_err(anyhow::Error::msg)?,
    );
    let global = global_policy(state, &meta.provider);
    let global_rev = live::revision_of(&json!(["global", &meta.provider, &global]))?;
    let tools_rev = live::revision_of(&json!(tools))?;
    let owner = meta.owner_user_id.as_deref().unwrap_or("local");
    let account = meta.provider_account_id.as_str();
    let cred_rev = meta.provider_auth_generation.unwrap_or(1).max(1);
    let workspace_id = meta.workspace_id.as_deref().unwrap_or(&meta.cwd);
    floors.push(floor(Input::Global, "global", global_rev, global));
    floors.push(floor(
        Input::Vendor,
        &meta.provider,
        global_rev,
        placement(&meta.machine_id),
    ));
    floors.push(floor(
        Input::Identity,
        account,
        cred_rev,
        placement(&meta.machine_id),
    ));
    floors.push(floor(
        Input::Credential,
        account,
        cred_rev,
        placement(&meta.machine_id),
    ));
    floors.push(floor(Input::Grant, owner, 1, EffectivePolicy::default()));
    floors.push(floor(
        Input::Runtime,
        &meta.provider,
        live::revision_of(&json!([&meta.provider, &meta.provider_generation_digest]))?,
        placement(&meta.machine_id),
    ));
    floors.push(floor(Input::User, owner, tools_rev, legacy.clone()));
    floors.push(floor(Input::Agent, &meta.id, tools_rev, legacy.clone()));
    floors.push(floor(
        Input::Workspace,
        workspace_id,
        live::revision_of(&json!(workspace_id))?,
        EffectivePolicy::default(),
    ));
    let rev_summary: Vec<(String, &str, u64)> = floors
        .iter()
        .map(|f| (format!("{:?}", f.kind), f.id.as_str(), f.revision))
        .collect();
    let policy_revision = i64::try_from(live::revision_of(&json!(rev_summary))?)?.max(1);
    Ok(P10LiveFloors {
        floors,
        policy_revision,
        recorded_pre_p7_legacy_maximum: Some(legacy),
    })
}

pub(in crate::server) fn child_refusal(reason: &str) -> &'static str {
    tracing::warn!(%reason, "child policy refused");
    "policy_refused"
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Adoption {
    step_up: Option<preferences::step_up::StepUp>,
    expected_revision: i64,
    #[serde(default)]
    resources: Option<Vec<crate::store::policy_profiles::registry::Selection>>,
    #[serde(default)]
    profile: Option<crate::store::policy_profiles::registry::Selection>,
}

/// Adoption is an explicit per-Agent operation. The Store rejects any set
/// whose legacy projection would lose a restriction or add authority.
pub async fn adopt(
    State(state): Server,
    Extension(auth): Auth,
    Path(id): Path<String>,
    challenges: Option<Extension<Arc<preferences::Challenges>>>,
    peer: Option<Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
    Json(body): Json<Adoption>,
) -> Response {
    if auth.principal.role != crate::admin::AdminRole::Owner {
        return StatusCode::FORBIDDEN.into_response();
    }
    let approved = if let Some(step) = body.step_up.as_ref() {
        let Some(set) = body
            .resources
            .as_ref()
            .filter(|_| auth.is_person() && body.profile.is_none())
        else {
            return StatusCode::FORBIDDEN.into_response();
        };
        let owner = &auth.principal.user_id;
        let digest = crate::store::policy_profiles::registry::adoption_digest(
            owner,
            &id,
            body.expected_revision,
            set,
        );
        let Some(Extension(challenges)) = challenges else {
            return StatusCode::FORBIDDEN.into_response();
        };
        let mut approval = match replace::approval(
            &state,
            &auth,
            &challenges,
            peer,
            &digest,
            step,
            preferences::step_up::V4Operation::AgentPatch { agent: &id },
        )
        .await
        {
            Ok(proof) => proof,
            Err(reply) => return *reply,
        };
        let result: Result<_> = async {
            let db = store(&state)?;
            let agent = db.agent(owner, &id).await?.context("agent_not_found")?;
            let registry = db.provider_accounts(owner).await?;
            let account = registry
                .accounts
                .iter()
                .find(|a| a.available() && a.id.as_str() == agent.definition.account_id)
                .context("account_unavailable")?;
            Ok(PatchApproval {
                digest,
                registry: registry.revision,
                admission: account.admission_revision.unwrap_or(registry.revision),
            })
        }
        .await;
        match result {
            Ok(scope) => scope.bind(&mut approval),
            Err(e) => return response(Err(e)),
        }
        Some(approval)
    } else {
        None
    };
    let result = async {
        let db = store(&state)?;
        let owner = &auth.principal.user_id;
        if !auth.is_person() {
            let profile = body.profile.as_ref().context("profile_required")?;
            let existing = db
                .pinned_profiles(owner, &id, body.expected_revision)
                .await?;
            ensure!(
                profile.constraints.is_none()
                    && profile.revision > 0
                    && existing.iter().any(
                        |p| p.id == profile.id && profile.revision.cast_unsigned() > p.revision
                    ),
                "profile_change_denied"
            );
        }
        let revision = match (body.profile, body.resources) {
            (Some(profile), None) => {
                db.adopt_profile(owner, &id, body.expected_revision, profile)
                    .await?
            }
            (None, Some(set)) => {
                db.adopt_resources(owner, &id, body.expected_revision, &set)
                    .await?
            }
            _ => anyhow::bail!("invalid_resource_set"),
        };
        Ok(json!({"id":id,"revision":revision}))
    };
    let outcome = if let Some(approval) = approved {
        crate::store::portolan::authorization::authorized(approval, result).await
    } else {
        result.await
    };
    if outcome
        .as_ref()
        .is_err_and(|err| err.to_string() == "step_up_required")
    {
        return StatusCode::PRECONDITION_REQUIRED.into_response();
    }
    if let Ok(ref value) = outcome {
        let rev = crate::supervisor::p10::numeric_policy_revision(&value.to_string());
        crate::supervisor::p10::global_egress_tracker().note_policy_change_all(rev);
    }
    response(outcome)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Narrow {
    expected_revision: i64,
    concurrency: u32,
    private_agent: Option<PrivateAgent>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PrivateAgent {
    id: String,
    revision: i64,
}
pub async fn narrow(
    State(state): Server,
    Extension(auth): Auth,
    Path(id): Path<String>,
    Json(body): Json<Narrow>,
) -> Response {
    if auth.principal.role != crate::admin::AdminRole::Owner {
        return StatusCode::FORBIDDEN.into_response();
    }
    response(
        async {
            let db = store(&state)?;
            let owner = &auth.principal.user_id;
            let revision = if let Some(agent) = body.private_agent {
                db.edit_private_profile(
                    owner,
                    &id,
                    body.expected_revision,
                    &agent.id,
                    agent.revision,
                    body.concurrency,
                )
                .await?
            } else {
                db.narrow_profile(owner, &id, body.expected_revision, body.concurrency)
                    .await?
            };
            Ok(json!({"id":id,"revision":revision}))
        }
        .await,
    )
}

async fn account_floors(
    state: &AppState,
    owner: &str,
    member: &crate::store::provider_accounts::Account,
    registry: &Registry,
    provider: &str,
    initiated: bool,
    credential: Option<u64>,
) -> Result<Vec<Floor>> {
    let id = member.id.as_str();
    let metadata = store(state)?
        .account_metadata(owner, id)
        .await?
        .context("missing_account_policy")?;
    let groups = store(state)?
        .account_groups(owner, registry, |name| {
            provider_accounts::metadata::group_method(&state.accounts, name)
        })
        .await?;
    let group = groups.get(id).context("unverified_identity")?;
    ensure!(group.vendor == metadata.vendor, "vendor_mismatch");
    let revision = u64::try_from(member.admission_revision.unwrap_or(registry.revision))?;
    let mut grant = EffectivePolicy::default();
    if !member.browser_enabled {
        grant.denials.insert("browser".into());
    }
    if initiated {
        agent_initiated_allowed(
            &state.accounts,
            owner,
            provider,
            &member.id,
            CallerKind::AgentInitiated,
        )
        .await
        .map_err(|reason| anyhow::anyhow!(reason.code))?;
    }
    let mut credential_policy = EffectivePolicy::default();
    if !member.portable_credentials {
        credential_policy
            .denials
            .insert("portable_credentials".into());
    }
    Ok(vec![
        floor(
            Input::Vendor,
            &metadata.vendor,
            u64::try_from(registry.revision)?,
            EffectivePolicy::default(),
        ),
        floor(
            Input::Identity,
            &group.identity_id,
            u64::try_from(group.revision)?,
            EffectivePolicy::default(),
        ),
        floor(
            Input::Credential,
            &metadata.credential_schema,
            credential.unwrap_or(revision),
            credential_policy,
        ),
        floor(Input::Grant, &group.entitlement_id, revision, grant),
        floor(Input::Caller, id, revision, EffectivePolicy::default()),
        floor(
            Input::Trigger,
            if initiated { "agent" } else { "person" },
            revision,
            EffectivePolicy::default(),
        ),
    ])
}

fn automation_preset(config: &Value) -> Result<Option<&str>> {
    match &config["agent"]["preset"] {
        Value::Null => Ok(None),
        Value::String(id) if !id.is_empty() => Ok(Some(id.as_str())),
        _ => anyhow::bail!("invalid automation preset"),
    }
}

/// A legacy Automation definition has no immutable v2 grant. Resolve its
/// original provider/account selector for each new run, never an unbound row.
async fn automation_agent(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    revision: &crate::store::automations::AutomationRevisionRecord,
) -> Result<(String, i64)> {
    let owner = &revision.owner_user_id;
    let ledger = state.automations.ledger();
    let ledger = ledger.context("automations_unavailable")?;
    let binding = ledger.automation_binding(owner, &revision.id).await?;
    if revision.definition_digest.starts_with("sha256:") {
        ensure!(binding.is_none(), "unexpected automation grant");
        let config: Value = serde_json::from_str(&revision.canonical_config_json)?;
        let preset = automation_preset(&config)?;
        let b = legacy(
            state,
            owner,
            &meta.provider,
            Some(meta.provider_account_id.as_str()),
            preset,
        )
        .await
        .map_err(anyhow::Error::msg)?;
        verify_selector(&b, preset).map_err(anyhow::Error::msg)?;
        ensure!(
            b.provider == meta.provider && b.account == meta.provider_account_id,
            "automation target mismatch"
        );
        return Ok((b.id, b.revision));
    }
    let b = binding.context("missing automation grant")?;
    Ok((b.agent_id, b.agent_revision))
}

pub(in crate::server) async fn insert_automation(
    state: &AppState,
    db: &crate::store::Store,
    meta: &crate::core::SessionMeta,
    revision: &crate::store::automations::AutomationRevisionRecord,
) -> Result<()> {
    use crate::store::policy_profiles::Sandbox;
    use cowboy_provider_sdk::AutomationRuntimeProfile;
    let owner = &revision.owner_user_id;
    let (agent, number) = automation_agent(state, meta, revision).await?;
    let run = meta
        .execution_binding
        .as_ref()
        .and_then(|v| v.automation_run())
        .context("missing automation placement")?;
    ensure!(
        run.session_id == meta.id
            && run.revision_id == revision.id
            && run.execution_machine_id == revision.execution_machine_id
            && meta.owner_user_id.as_ref() == Some(owner),
        "automation target mismatch"
    );
    let mut rows = inputs(
        state,
        Target {
            owner,
            agent: &agent,
            revision: number,
            runtime: &meta.machine_id,
            execution: &run.execution_machine_id,
            initiated: true,
            credential: meta.provider_auth_generation,
            workspace: meta.workspace_id.as_deref(),
        },
    )
    .await?;
    let mut profile = EffectivePolicy {
        mcp: Some(Vec::new()),
        ..Default::default()
    };
    match run.profile {
        AutomationRuntimeProfile::ReadOnlyV1 => {
            profile.sandboxes = Some([Sandbox::ReadOnly].into());
            profile.denials.insert("network".into());
        }
        AutomationRuntimeProfile::WorkspaceWriteV1 => {
            profile.sandboxes = Some([Sandbox::WorkspaceWrite].into())
        }
        AutomationRuntimeProfile::InteractiveV1 => {
            profile.denials.insert("unattended".into());
        }
        AutomationRuntimeProfile::UnattendedV1 => {
            profile.sandboxes = Some([Sandbox::Unrestricted].into())
        }
    }
    rows.push(floor(Input::Trigger, &run.revision_id, 1, profile));
    let ceiling = EffectivePolicy::resolve(&rows)
        .map_err(|reason| anyhow::anyhow!("automation policy denied: {reason:?}"))?;
    db.reserve_session_policy(&meta.id, owner, &agent, number, &rows)
        .await?;
    cache_memory(state, &meta.id, meta.active_agent_no, &ceiling);
    let intent = db.registration_intent(&meta.id, owner).await?;
    if let Err(error) = intent.bind(db.insert_session(meta)).await {
        db.cancel_session_policy(&intent).await?;
        return Err(error);
    }
    Ok(())
}

fn agent_bounds(
    legacy: &mut EffectivePolicy,
    d: &AgentRevision,
    runtime: &str,
    execution: &str,
    workspace: Option<&str>,
) -> Result<()> {
    for (key, value) in &d.placement {
        let target = match key.as_str() {
            "machine_id" | "runtime_machine_id" => runtime,
            "execution_machine_id" | "workspace_machine_id" => execution,
            "workspace_id" => workspace.context("workspace_required")?,
            _ => anyhow::bail!("unsupported placement"),
        };
        ensure!(
            value == target
                || value.as_array().is_some_and(
                    |ids| ids.iter().all(Value::is_string) && ids.iter().any(|id| id == target)
                ),
            "placement_denied"
        );
        legacy.placements = placement(runtime).placements;
    }
    for (key, value) in &d.budgets {
        match key.as_str() {
            "spend_micros" => anyhow::bail!("spend_ceiling_unavailable"),
            "delegation" => legacy.delegation = Some(serde_json::from_value(value.clone())?),
            _ => anyhow::bail!("unsupported budget"),
        }
    }
    Ok(())
}
