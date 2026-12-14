//! Registration has already resolved the provider/account and the execution
//! target. Recheck those decisions before reserving the durable binding.
use super::*;
mod live;
#[cfg(test)]
mod parity;
use crate::store::policy_profiles::{EffectivePolicy, Floor, Input};
pub(in crate::server) use live::{check, resume_child};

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
fn compatible_profile(rows: &[Floor], d: &AgentRevision) -> Result<EffectivePolicy> {
    let mut maximum = EffectivePolicy::default();
    for row in rows {
        maximum.restrict(&row.policy);
    }
    let legacy = EffectivePolicy {
        tools: Some(d.tools.iter().cloned().collect()),
        concurrency: Some(d.concurrency),
        ..EffectivePolicy::default()
    };
    maximum
        .rollback_parity(&legacy)
        .map_err(|reason| anyhow::anyhow!("{reason:?}"))?;

    Ok(legacy)
}
async fn inputs(state: &AppState, target: Target<'_>) -> Result<Vec<Floor>> {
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
        state.supervisor.runtime_allowed(&provider, runtime)
            && state
                .project_placement
                .snapshot()
                .allows(runtime, execution),
        "placement_denied"
    );
    let mut rows = account_floors(
        state, owner, member, &registry, &provider, initiated, credential,
    )
    .await?;
    let global = global_policy(state, &provider);
    let profiles = db.pinned_profiles(owner, agent, revision).await?;
    rows.extend(live::machine_floors(state, runtime, execution).await?);
    let mut legacy = compatible_profile(&profiles, &d)?;
    for (key, value) in &d.budgets {
        match key.as_str() {
            "spend_micros" => legacy.spend_micros = Some(value.as_u64().context("invalid spend")?),
            "delegation" => legacy.delegation = Some(serde_json::from_value(value.clone())?),
            _ => anyhow::bail!("unsupported budget"),
        }
    }
    rows.extend(profiles);
    let mut runtime_policy = placement(runtime);
    if manifest.runtime.isolation.is_some() {
        runtime_policy.denials.insert("unconfined_process".into());
    }
    if manifest.runtime.network.is_some() {
        runtime_policy.denials.insert("ipv6".into());
    }
    let backend = manifest.id;
    rows.extend([
        db.global_floor(owner, &provider, global).await?,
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

pub(in crate::server) async fn reserve(
    state: &AppState,
    registration: &crate::core::SessionRegistration,
    binding: Option<&Binding>,
    parent: Option<&str>,
    caller: CallerKind,
    directory: Option<(&crate::product_auth::ProductPrincipal, Option<&str>)>,
) -> Result<(), String> {
    let Some(b) = binding else { return Ok(()) };
    let owner = registration
        .owner_user_id
        .as_deref()
        .ok_or("account_owner_required")?;
    let db = state.store.as_ref().ok_or("unavailable")?;
    let runtime = &registration.machine_id;
    let execution = registration.execution_binding.as_ref().and_then(|v| {
        v.decode()
            .ok()
            .map(|b| b.environment.machine_id)
            .or_else(|| v.preparation().map(|p| p.machine_id))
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
    if let Some(id) = parent
        && let Some(snapshot) = db
            .frozen_policy(id)
            .await
            .map_err(refusal("parent_unavailable"))?
    {
        if snapshot.scope().owner != owner {
            return Err("parent_scope_mismatch".into());
        }
        let inherited = Box::pin(current(state, id))
            .await
            .map_err(refusal("parent_unavailable"))?
            .ok_or("missing_parent_policy")?;
        floors.push(floor(Input::Parent, id, 1, inherited));
    }
    let bindings = if let Some((principal, folder)) = directory {
        mcp_bindings::defaults::selection(
            state,
            execution.as_ref().unwrap_or(runtime),
            principal,
            folder,
            parent,
        )
        .await?
    } else {
        Vec::new()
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
    let signed = Floor::signed(format!("{:032x}", rand::random::<u128>()), bindings)
        .map_err(|reason| format!("invalid_signed_policy: {reason:?}"))?;
    floors.push(signed);
    db.reserve_session_policy(&registration.id, owner, &b.id, b.revision, &floors)
        .await
        .map_err(refusal("policy_refused"))?;
    Ok(())
}

pub(in crate::server) async fn current(
    state: &AppState,
    session: &str,
) -> Result<Option<EffectivePolicy>> {
    current_at(state, session, 0).await
}
async fn current_at(
    state: &AppState,
    session: &str,
    depth: usize,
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
    let execution = info.meta.execution_binding.as_ref().and_then(|v| {
        v.decode()
            .ok()
            .map(|b| b.environment.machine_id)
            .or_else(|| v.preparation().map(|v| v.machine_id))
            .or_else(|| v.automation_run().map(|r| r.execution_machine_id))
    });
    ensure!(
        snapshot.input_id(Input::Caller) == Some(info.meta.provider_account_id.as_str())
            && snapshot.input_id(Input::WorkspaceMachine)
                == Some(execution.as_ref().unwrap_or(&scope.placement).as_str()),
        "policy_target_mismatch"
    );
    let mut floors = inputs(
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
    )
    .await?;
    if let Some(parent) = snapshot.input_id(Input::Parent) {
        let inherited = Box::pin(current_at(state, parent, depth + 1))
            .await?
            .context("missing_parent_policy")?;
        floors.push(floor(Input::Parent, parent, 1, inherited));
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
            && policy.approvals.is_empty(),
        "dispatch_refused"
    );
    Ok(Some(policy))
}

pub(in crate::server) fn child_refusal(reason: &str) -> &'static str {
    tracing::debug!(%reason,"child policy refused");
    "policy_refused"
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Adoption {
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
    Json(body): Json<Adoption>,
) -> Response {
    if auth.principal.role != crate::admin::AdminRole::Owner {
        return StatusCode::FORBIDDEN.into_response();
    }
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
                    && existing.len() == 1
                    && existing[0].id == profile.id
                    && profile.revision > 0
                    && profile.revision.cast_unsigned() > existing[0].revision,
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
    }
    .await;
    response(result)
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

/// Automation sessions bypass ordinary registration. V2 grants select an
/// immutable private Agent projection. A missing snapshot must never cause
/// such a run to fall through to the predecessor's unbound writer.
pub(in crate::server) async fn insert_automation(
    state: &AppState,
    db: &crate::store::Store,
    meta: &crate::core::SessionMeta,
    revision: &crate::store::automations::AutomationRevisionRecord,
) -> Result<()> {
    use crate::store::policy_profiles::Sandbox;
    use cowboy_provider_sdk::AutomationRuntimeProfile;
    let owner = &revision.owner_user_id;
    let binding = db.automation_binding(owner, &revision.id).await?;
    if revision.definition_digest.starts_with("sha256:") {
        ensure!(binding.is_none(), "unexpected automation grant");
    } else {
        let b = binding.context("missing automation grant")?;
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
                agent: &b.agent_id,
                revision: b.agent_revision,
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
        db.reserve_session_policy(&meta.id, owner, &b.agent_id, b.agent_revision, &rows)
            .await?;
    }
    db.insert_session(meta).await?;
    Ok(())
}
