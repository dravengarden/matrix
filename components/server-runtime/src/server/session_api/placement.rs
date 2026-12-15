use super::*;
use serde_json::json;
pub async fn api_new_session(
    State(state): State<Arc<AppState>>,
    Extension(authenticated): Extension<AuthenticatedProductRequest>,
    Json(mut req): Json<NewSessionRequest>,
) -> Response {
    if matches!(req.origin, crate::core::SessionOrigin::Web)
        && req.agent_id.is_some()
        && req.agent_revision.is_some()
        && req.reserved_id.is_none()
    {
        let expected = req.runtime_machine_id.take();
        let revision = req.agent_revision.take();
        let result = preview(&state, &authenticated, &mut req).await;
        match result {
            Ok(pair) if confirmed(&pair, expected.as_deref(), revision) => {
                req.runtime_machine_id = expected;
                req.agent_revision = revision;
            }
            Ok(pair) => {
                return (
                    StatusCode::CONFLICT,
                    Json(json!({"error":"placement_changed","preview":pair})),
                )
                    .into_response();
            }
            Err(reason) => {
                return (StatusCode::CONFLICT, Json(json!({"error":reason}))).into_response();
            }
        }
    }
    api_new_session_with_inheritance(
        State(state),
        Extension(authenticated),
        None,
        None,
        None,
        Json(AgentCreationBody {
            request: req,
            title: None,
        }),
    )
    .await
}

pub(in crate::server) async fn placement_preview(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Json(mut req): Json<NewSessionRequest>,
) -> Response {
    req.runtime_machine_id = None;
    req.agent_revision = None;
    let value = match preview(&state, &auth, &mut req).await {
        Ok(v) => v,
        Err(reason) => json!({"ready":false,"reason":reason}),
    };
    (
        [(axum::http::header::CACHE_CONTROL, "private, no-store")],
        Json(value),
    )
        .into_response()
}

async fn preview(
    state: &Arc<AppState>,
    auth: &AuthenticatedProductRequest,
    req: &mut NewSessionRequest,
) -> Result<serde_json::Value, &'static str> {
    if !auth.is_person()
        || !auth.principal.can_reorder()
        || req.system
        || req.agent_id.is_none()
        || req.machine_id == "local"
    {
        return Err("placement_denied");
    }
    let owner = &auth.principal.user_id;
    let cwd = req.cwd.clone().ok_or("select_project")?;
    let rows = state
        .machine_snapshots
        .load()
        .await
        .map_err(agents::refusal("inventory_unavailable"))?;
    let workspace = rows
        .iter()
        .find(|m| {
            m.id == req.machine_id
                && !m.picker_hidden_workspaces.contains(&cwd)
                && m.workspaces.iter().any(|w| w.id == cwd)
        })
        .ok_or("project_unavailable")?;
    if !workspace.connected {
        return Err("workspace_offline");
    }
    let (machine, root) = creation_workspace(state, req, Some(&cwd))
        .await
        .map_err(|response| {
            tracing::debug!(status=%response.status(),"workspace unavailable for preview");
            "project_unavailable"
        })?;
    if root.id != cwd {
        return Err("project_changed");
    }
    let workspace_full = super::super::session_reclaim::at_capacity(state, &machine);
    agents::prepare_session(state, auth, req).await?;
    let b = req.binding.as_ref().ok_or("agent_unavailable")?;
    if Some(&b.id) != req.agent_id.as_ref() {
        return Err("agent_changed");
    }
    let defaults = folder_defaults::resolve(state, &auth.principal, req.folder_id.as_deref())
        .map_err(agents::refusal("invalid_folder"))?;
    let machines = state
        .store
        .as_ref()
        .ok_or("unavailable")?
        .list_machines()
        .await
        .map_err(agents::refusal("inventory_unavailable"))?;
    let policy = state.project_placement.snapshot();
    let fenced = |id: &str| {
        state
            .plugin_lifecycle_fences
            .read()
            .contains_key(&(id.to_owned(), req.provider.clone()))
    };
    let connected = |id: &str| state.runtime_router.connected(id);
    let full =
        |m: &crate::store::MachineRecord| super::super::session_reclaim::at_capacity(state, m);
    let mut eligible = std::collections::BTreeSet::new();
    for m in &machines {
        if b.pin.as_ref().is_some_and(|pin| pin != &m.id)
            || !policy.allows(&m.id, &req.machine_id)
            || !state.supervisor.runtime_allowed(&req.provider, &m.id)
            || creation_defaults::unavailable(m, &req.provider).is_some()
            || fenced(&m.id)
            || !connected(&m.id)
        {
            continue;
        }
        let Ok(generation) = provider_accounts::registration::generation(
            &state.accounts,
            &runtime_inventory(m),
            &req.provider,
            owner,
            &b.account,
            &m.id,
        )
        .await
        else {
            continue;
        };
        if m.id == req.machine_id
            && state
                .provider_catalog
                .package(&req.provider, &generation.version, &generation.digest)
                .is_some_and(|p| p.manifest.runtime.execution_required)
        {
            continue;
        }
        if agents::policy::preview_target(
            state,
            owner,
            b,
            &m.id,
            &req.machine_id,
            &cwd,
            generation.auth_generation,
        )
        .await
        {
            eligible.insert(m.id.clone());
        }
    }
    let selected = creation_defaults::select_runtime(
        req,
        &defaults,
        None,
        &state.supervisor,
        &policy,
        &machines,
        &creation_defaults::CandidateLiveness {
            connected: &|id| eligible.contains(id),
            fenced: &fenced,
            full: &full,
        },
    )
    .unwrap_or_else(|| req.machine_id.clone());
    let reason = if workspace_full {
        Some("workspace_full")
    } else if !eligible.contains(&selected) {
        Some("runtime_unavailable")
    } else if machines.iter().any(|m| m.id == selected && full(m)) {
        Some("runtime_full")
    } else {
        None
    };
    Ok(
        json!({"agent_id":b.id,"agent_revision":b.revision,"machine_id":req.machine_id,"cwd":cwd,"runtime_machine_id":selected,"ready":reason.is_none(),"reason":reason}),
    )
}

fn confirmed(pair: &serde_json::Value, runtime: Option<&str>, revision: Option<i64>) -> bool {
    pair["ready"] == true
        && runtime.is_some()
        && revision.is_some()
        && pair["runtime_machine_id"].as_str() == runtime
        && pair["agent_revision"].as_i64() == revision
}

#[cfg(test)]
#[test]
fn placement_confirmation_refuses_changed_capacity_revision_or_pair() {
    let mut preview = json!({"runtime_machine_id":"ovh","agent_revision":4,"ready":true});
    assert!(confirmed(&preview, Some("ovh"), Some(4)));
    assert!(!confirmed(&preview, Some("hawk"), Some(4)));
    assert!(!confirmed(&preview, Some("ovh"), Some(3)));
    assert!(!confirmed(&preview, None, Some(4)));
    preview["ready"] = json!(false);
    assert!(!confirmed(&preview, Some("ovh"), Some(4)));
}
