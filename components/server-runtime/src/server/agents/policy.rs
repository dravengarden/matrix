//! Registration has already resolved the provider/account and the execution
//! target. Recheck those decisions before reserving the durable binding.
use super::*;
use crate::store::policy_profiles::{EffectivePolicy, Floor, Input};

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
}

fn placement(machine: &str) -> EffectivePolicy {
    EffectivePolicy {
        placements: Some([machine.to_owned()].into()),
        ..EffectivePolicy::default()
    }
}

fn global_policy(state: &AppState, provider: &str) -> EffectivePolicy {
    let tools = agent_tools::agent_defaults(state, provider).0;
    let mut denials = std::collections::BTreeSet::new();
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
    let account_revision = u64::try_from(member.admission_revision.unwrap_or(registry.revision))?;
    let registry_revision = u64::try_from(registry.revision)?;
    let global = global_policy(state, &provider);
    let mut rows = db.pinned_profiles(owner, agent, revision).await?;
    let runtime_protocol = state
        .machine_control
        .connection_protocol(runtime)
        .context("runtime_unavailable")?
        .1;
    let execution_protocol = state
        .machine_control
        .connection_protocol(execution)
        .context("workspace_unavailable")?
        .1;
    let legacy = compatible_profile(&rows, &d)?;
    let backend = manifest.id;
    rows.extend([
        floor(Input::Global, &provider, 1, global),
        floor(
            Input::Vendor,
            &member.provider_id,
            registry_revision,
            placement(runtime),
        ),
        floor(
            Input::Identity,
            &d.account_id,
            account_revision,
            placement(runtime),
        ),
        floor(
            Input::Credential,
            &d.account_id,
            account_revision,
            placement(runtime),
        ),
        floor(
            Input::Grant,
            &d.account_id,
            registry_revision,
            placement(runtime),
        ),
        floor(Input::RuntimeMachine, runtime, 1, placement(runtime)),
        floor(Input::WorkspaceMachine, execution, 1, placement(runtime)),
        floor(
            Input::RuntimeCapabilities,
            runtime,
            u64::from(runtime_protocol),
            placement(runtime),
        ),
        floor(
            Input::WorkspaceCapabilities,
            execution,
            u64::from(execution_protocol),
            placement(runtime),
        ),
        floor(
            Input::Runtime,
            &backend,
            u64::from(manifest.runtime.driver_schema),
            placement(runtime),
        ),
        floor(Input::Workspace, execution, 1, placement(runtime)),
        floor(Input::Agent, agent, u64::try_from(revision)?, legacy),
        floor(Input::User, owner, 1, EffectivePolicy::default()),
    ]);
    Ok(rows)
}

pub(in crate::server) async fn reserve(
    state: &AppState,
    registration: &crate::core::SessionRegistration,
    binding: Option<&Binding>,
    parent: Option<&str>,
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
        },
    )
    .await
    .map_err(refusal("policy_unavailable"))?;
    if let Some(id) = parent
        && let Some(snapshot) = db
            .frozen_policy(id)
            .await
            .map_err(refusal("parent_unavailable"))?
    {
        let inherited = snapshot.maximum;
        floors.push(floor(Input::Parent, id, 1, inherited));
    }
    db.reserve_session_policy(&registration.id, owner, &b.id, b.revision, &floors)
        .await
        .map_err(refusal("policy_refused"))?;
    Ok(())
}

pub(in crate::server) async fn current(
    state: &AppState,
    session: &str,
) -> Result<Option<EffectivePolicy>> {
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
        .and_then(|v| v.decode().ok().map(|b| b.environment.machine_id));
    let floors = inputs(
        state,
        Target {
            owner: &scope.owner,
            agent: &scope.agent,
            revision: scope.revision,
            runtime: &scope.placement,
            execution: execution.as_ref().unwrap_or(&scope.placement),
        },
    )
    .await?;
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
pub(super) struct Adoption {
    expected_revision: i64,
    resources: Vec<crate::store::policy_profiles::registry::Selection>,
}

/// Adoption is an explicit per-Agent operation. The Store rejects any set
/// whose effective projection differs from the selected Agent revision.
pub(super) async fn adopt(
    State(state): Server,
    Extension(auth): Auth,
    Path(id): Path<String>,
    Json(body): Json<Adoption>,
) -> Response {
    if let Some(reply) = auth.account_write_refusal() {
        return reply;
    }
    if !auth.is_person() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let result = async {
        let db = store(&state)?;
        let revision = db
            .adopt_resources(
                &auth.principal.user_id,
                &id,
                body.expected_revision,
                &body.resources,
            )
            .await?;
        Ok(json!({"id":id,"revision":revision}))
    }
    .await;
    response(result)
}
