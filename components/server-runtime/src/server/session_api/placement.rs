use super::*;
use serde_json::json;
pub async fn api_new_session(
    State(state): State<Arc<AppState>>,
    Extension(authenticated): Extension<AuthenticatedProductRequest>,
    Json(mut req): Json<NewSessionRequest>,
) -> Response {
    // Direct API requests retain caller-owned workspace semantics. Only the
    // public Web boundary imposes fresh-head admission on the shared writer.
    // reserved_id is skipped by Deserialize. Only internal continuations and
    // forks can carry their previously admitted immutable selection.
    if req.reserved_id.is_some()
        || !matches!(req.origin, crate::core::SessionOrigin::Web)
        || legacy_provider(&req)
    {
        return write(state, authenticated, req).await;
    }
    let original = req.clone();
    if let Err(response) = confirm(&state, &authenticated, &mut req).await {
        return *response;
    }
    write_confirmed(state, authenticated, req, original).await
}

pub(super) async fn prepare_for_write(
    state: &AppState,
    auth: &AuthenticatedProductRequest,
    req: &mut NewSessionRequest,
) -> Result<(), &'static str> {
    let result = agents::prepare_session(state, auth, req).await;
    if matches!(result, Err("agent_conflict" | "agent_not_found"))
        && let Ok(changed) = agents::policy::FRESH_WEB.try_with(Clone::clone)
    {
        // An archive or replacement can invalidate the pin even before
        // reserve_head_policy gets to compare it with the Agent head.
        changed.store(true, std::sync::atomic::Ordering::Release);
    }
    result
}

async fn write_confirmed(
    state: Arc<AppState>,
    authenticated: AuthenticatedProductRequest,
    req: NewSessionRequest,
    mut original: NewSessionRequest,
) -> Response {
    let changed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let response = agents::policy::FRESH_WEB
        .scope(
            changed.clone(),
            write(state.clone(), authenticated.clone(), req),
        )
        .await;
    if changed.load(std::sync::atomic::Ordering::Acquire) {
        original.agent_revision = None;
        original.runtime_machine_id = None;
        let pair = preview(&state, &authenticated, &mut original)
            .await
            .unwrap_or_else(|reason| json!({"ready":false,"reason":reason}));
        return conflict(pair);
    }
    response
}

fn legacy_provider(req: &NewSessionRequest) -> bool {
    req.agent_id.is_none() && req.agent_revision.is_none() && !req.provider.is_empty()
}
fn complete(req: &NewSessionRequest) -> bool {
    req.agent_id.as_ref().is_some_and(|s| !s.is_empty())
        && req.agent_revision.is_some_and(|n| n > 0)
        && req.cwd.as_ref().is_some_and(|s| !s.is_empty())
        && !req.machine_id.is_empty()
        && req.machine_id != "local"
        && req
            .runtime_machine_id
            .as_ref()
            .is_some_and(|s| !s.is_empty())
}
fn conflict(pair: serde_json::Value) -> Response {
    (
        StatusCode::CONFLICT,
        Json(json!({"error":"placement_changed","preview":pair})),
    )
        .into_response()
}
async fn confirm(
    state: &AppState,
    auth: &AuthenticatedProductRequest,
    req: &mut NewSessionRequest,
) -> Result<(), Box<Response>> {
    if !complete(req) {
        return Err(Box::new(
            (StatusCode::BAD_REQUEST, "placement_confirmation_required").into_response(),
        ));
    }
    let expected = req.runtime_machine_id.take();
    let revision = req.agent_revision.take();
    let pair = preview(state, auth, req)
        .await
        .unwrap_or_else(|reason| json!({"ready":false,"reason":reason}));
    if !confirmed(&pair, expected.as_deref(), revision) {
        return Err(Box::new(conflict(pair)));
    }
    req.runtime_machine_id = expected;
    req.agent_revision = revision;
    Ok(())
}

pub(in crate::server) async fn confirm_stage(
    state: &AppState,
    auth: &AuthenticatedProductRequest,
    next: Option<&serde_json::Value>,
) -> Result<(), String> {
    if auth.is_person()
        && let Some(target) = next
        && (target.get("agent_id").is_some() || target.get("agent_revision").is_some())
    {
        let mut req: NewSessionRequest = serde_json::from_value(serde_json::json!({
            "agent_id":target["agent_id"],"agent_revision":target["agent_revision"],
            "machine_id":target["machine_id"],"runtime_machine_id":target["runtime_machine_id"],
            "cwd":target["cwd"],"overrides":target["overrides"],"origin":"web"
        }))
        .map_err(agents::refusal("invalid_target"))?;
        confirm(state, auth, &mut req).await.map_err(|response| {
            tracing::debug!(status=%response.status(),"staged placement refused");
            "placement_changed"
        })?;
    }
    Ok(())
}
async fn write(
    state: Arc<AppState>,
    authenticated: AuthenticatedProductRequest,
    req: NewSessionRequest,
) -> Response {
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
    state: &AppState,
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
    let (_, root) = creation_workspace(state, req, Some(&cwd))
        .await
        .map_err(|response| {
            tracing::debug!(status=%response.status(),"workspace unavailable for preview");
            "project_unavailable"
        })?;
    if root.id != cwd {
        return Err("project_changed");
    }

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
    let executor = tokio::sync::OnceCell::new();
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
        if !compatible(state, req, &m.id, &generation, &executor).await {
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
    let reason = runtime_refusal(&selected, eligible.contains(&selected), &machines, full);
    Ok(
        json!({"agent_id":b.id,"agent_revision":b.revision,"machine_id":req.machine_id,"cwd":cwd,"runtime_machine_id":selected,"ready":reason.is_none(),"reason":reason}),
    )
}

// The execution environment has its own executor admission. Only the
// selected Runtime consumes a worker slot, including for a split pair.
fn runtime_refusal(
    selected: &str,
    eligible: bool,
    machines: &[crate::store::MachineRecord],
    full: impl Fn(&crate::store::MachineRecord) -> bool,
) -> Option<&'static str> {
    if !eligible {
        return Some("runtime_unavailable");
    }
    machines
        .iter()
        .find(|m| m.id == selected)
        .and_then(|m| full(m).then_some("runtime_full"))
}

async fn compatible(
    state: &AppState,
    req: &NewSessionRequest,
    runtime: &str,
    generation: &ResolvedProviderGeneration,
    executor: &tokio::sync::OnceCell<Option<crate::machine_protocol::execution::ExecutorInventory>>,
) -> bool {
    if folder_defaults::admitted_preset(
        state,
        &req.provider,
        req.preset.as_deref(),
        req.binding.as_ref(),
        generation,
    )
    .is_err()
    {
        return false;
    }
    if runtime != req.machine_id {
        let inventory = executor
            .get_or_init(|| async {
                execution::sessions::executor(state, &req.machine_id)
                    .await
                    .ok()
            })
            .await;
        if !inventory
            .as_ref()
            .is_some_and(|e| execution::sessions::accepts(&generation.behavior, e))
        {
            return false;
        }
    } else if super::super::colocated_preparation::direct_native(
        &req.provider,
        runtime,
        &req.machine_id,
    ) {
        if !super::super::colocated_preparation::supports_generation(
            state,
            runtime,
            &generation.version,
            &generation.digest,
        ) {
            return false;
        }
    } else if super::super::colocated_preparation::requires_split(
        state,
        &req.provider,
        runtime,
        Some((&generation.version, &generation.digest)),
    ) {
        return false;
    }
    true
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

#[cfg(test)]
#[test]
fn web_selection_requires_every_confirmation_field() {
    let tuple = json!({"agent_id":"a","agent_revision":1,"cwd":"repo","machine_id":"hawk","runtime_machine_id":"ovh","origin":"web"});
    assert!(complete(&serde_json::from_value(tuple.clone()).unwrap()));
    for key in [
        "agent_id",
        "agent_revision",
        "cwd",
        "machine_id",
        "runtime_machine_id",
    ] {
        let mut partial = tuple.clone();
        partial.as_object_mut().unwrap().remove(key);
        let req = serde_json::from_value(partial).unwrap();
        assert!(!complete(&req) && !legacy_provider(&req), "{key}");
    }
}

#[cfg(test)]
#[tokio::test]
async fn preview_filters_incompatible_installed_generations_and_staging_requires_confirmation() {
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let mut machines = state.store.as_ref().unwrap().list_machines().await.unwrap();
    let mut workspace = machines[0].clone();
    workspace.id = "hawk".into();
    machines.push(workspace);
    assert_eq!(
        runtime_refusal("ovh", true, &machines, |m| m.id == "hawk"),
        None
    );
    assert_eq!(
        runtime_refusal("hawk", true, &machines, |m| m.id == "hawk"),
        Some("runtime_full")
    );
    let auth = AuthenticatedProductRequest {
        principal: crate::product_auth::local_product_principal(),
        caller: crate::prompt_origin::RequestCaller::Person,
        cookie_session: None,
        device_identity: None,
        permissions: None,
    };
    let target =
        json!({"agent_id":"a","machine_id":"hawk","runtime_machine_id":"ovh","cwd":"repo"});
    assert_eq!(
        confirm_stage(state, &auth, Some(&target))
            .await
            .unwrap_err(),
        "placement_changed"
    );
    let mut req: NewSessionRequest = serde_json::from_value(target).unwrap();
    let generation = ResolvedProviderGeneration {
        version: "absent".into(),
        digest: "missing".into(),
        auth_generation: None,
        named_carry: None,
        service_lineage: false,
        retention_minimum: 0,
        behavior: crate::provider::legacy_behavior("codex"),
    };
    let inventory = tokio::sync::OnceCell::new_with(Some(Some(
        crate::machine_protocol::execution::ExecutorInventory {
            protocol: 0,
            digest: "incompatible".into(),
            version: "old".into(),
        },
    )));
    req.provider = "codex".into();
    assert!(!compatible(state, &req, "ovh", &generation, &inventory).await);
    assert!(compatible(state, &req, "hawk", &generation, &inventory).await);
    req.preset = Some("codex/missing".into());
    assert!(!compatible(state, &req, "hawk", &generation, &inventory).await);
    req.preset = None;
    req.provider = "antigravity".into();
    assert!(!compatible(state, &req, "hawk", &generation, &inventory).await);
    req.machine_id = "ovh".into();
    assert!(!compatible(state, &req, "ovh", &generation, &inventory).await);
    // OVH/OVH colocated matrix-pi-gemini is excluded; Hawk/Falcon native remain admitted.
    for provider in ["matrix-pi-gemini", "matrix-pi.google"] {
        req.provider = provider.into();
        req.machine_id = "ovh".into();
        assert!(!compatible(state, &req, "ovh", &generation, &inventory).await);
        req.machine_id = "hawk".into();
        assert!(compatible(state, &req, "hawk", &generation, &inventory).await);
        req.machine_id = "falcon".into();
        assert!(compatible(state, &req, "falcon", &generation, &inventory).await);
    }
}

#[tokio::test]
async fn archived_after_confirmation_returns_a_fresh_placement_conflict() -> anyhow::Result<()> {
    use crate::server::capability_exposure::test_support::OWNER_ID;
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let (default, _) = agents::tests_support::seed(state, "codex").await?;
    let db = state.store.as_ref().unwrap();
    let agent = db.agent(OWNER_ID, &default).await?.unwrap();
    let id = db
        .create_agent(OWNER_ID, "Temporary", &agent.definition, None)
        .await?;
    let auth = AuthenticatedProductRequest {
        principal: ProductPrincipal {
            user_id: OWNER_ID.into(),
            username: "owner".into(),
            role: crate::admin::AdminRole::Owner,
        },
        caller: crate::prompt_origin::RequestCaller::Person,
        cookie_session: None,
        device_identity: None,
        permissions: None,
    };
    let original: NewSessionRequest = serde_json::from_value(
        json!({"agent_id":id,"agent_revision":1,"machine_id":"hawk","cwd":"repo","runtime_machine_id":"hawk","origin":"web"}),
    )?;
    let mut prepared = original.clone();
    agents::prepare_session(state, &auth, &mut prepared)
        .await
        .map_err(anyhow::Error::msg)?;
    db.revise_agent(OWNER_ID, &id, 1, "Archived", &agent.definition, true)
        .await?;
    let response = write_confirmed(state.clone(), auth, prepared, original).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let result: serde_json::Value =
        serde_json::from_slice(&axum::body::to_bytes(response.into_body(), 8192).await?)?;
    assert_eq!(result["error"], "placement_changed", "{result}");
    assert_eq!(result["preview"]["ready"], false);
    assert!(result["preview"]["reason"].is_string());
    Ok(())
}
