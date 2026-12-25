//! Directory defaults are creation inputs, never live session policy.
use super::*;
use crate::session_folders::defaults::{DefaultKey, ResolvedDefaults};

pub async fn create(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Json(body): Json<serde_json::Value>,
) -> Response {
    if !auth.principal.can_reorder() {
        return StatusCode::FORBIDDEN.into_response();
    }
    match state
        .hub
        .create_folder_with_short_id(&folder_actor(&state, &auth.principal), body)
    {
        Ok(id) => (StatusCode::CREATED, Json(serde_json::json!({"id":id}))).into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, error).into_response(),
    }
}

pub async fn list(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
) -> Response {
    let actor = folder_actor(&state, &auth.principal);
    Json(crate::session_folders::project_folders_value(
        state.hub.sync_value("folders"),
        &std::collections::HashSet::new(),
        |owner| actor.sees_all || owner == actor.user_id.as_deref(),
    ))
    .into_response()
}

pub async fn update(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
    Json(mut body): Json<serde_json::Value>,
) -> Response {
    if !auth.principal.can_reorder() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(object) = body.as_object_mut() else {
        return (StatusCode::BAD_REQUEST, "Expected an object").into_response();
    };
    object.insert("id".into(), serde_json::Value::String(id.clone()));
    match state.hub.sync_apply_as(
        &folder_actor(&state, &auth.principal),
        "folders",
        format!("defaults:{}", uuid::Uuid::new_v4()),
        "defaults",
        &body,
    ) {
        Ok(()) => get_defaults(State(state), Extension(auth), Path(id)).await,
        Err(error) => (StatusCode::BAD_REQUEST, error).into_response(),
    }
}

pub async fn get_defaults(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
) -> Response {
    match state
        .hub
        .folder_defaults(&folder_actor(&state, &auth.principal), &id)
    {
        Ok(defaults) => Json(defaults).into_response(),
        Err(error) => (StatusCode::NOT_FOUND, error).into_response(),
    }
}

pub fn resolve(
    state: &AppState,
    principal: &ProductPrincipal,
    folder: Option<&str>,
) -> Result<ResolvedDefaults, String> {
    folder.filter(|id| !id.is_empty()).map_or_else(
        || Ok(ResolvedDefaults::default()),
        |id| {
            state
                .hub
                .folder_defaults(&folder_actor(state, principal), id)
        },
    )
}

pub fn value(defaults: &ResolvedDefaults, key: DefaultKey) -> Option<String> {
    defaults.values.get(&key).cloned().flatten()
}

/// Directory preset applicable to `provider` when the caller omitted `preset`.
/// A preset belonging to `provider` is always inherited (including retired IDs,
/// so `preset_values` reports the incompatibility). A foreign preset is skipped
/// when the caller overrode the Provider or the directory paired that preset
/// with its own default Provider, so creating a session with another agent
/// uses that agent's defaults instead of failing with a cross-agent preset error.
pub fn inherited_preset(
    provider: &str,
    defaults: &ResolvedDefaults,
    provider_overridden: bool,
) -> Option<String> {
    let preset = value(defaults, DefaultKey::Preset)?;
    let owner = preset
        .split_once('/')
        .map(|(owner, _)| owner)
        .filter(|owner| !owner.is_empty());
    if owner == Some(provider) {
        return Some(preset);
    }
    let default_provider = value(defaults, DefaultKey::Provider);
    if provider_overridden
        || owner.is_some_and(|owner| {
            default_provider.as_deref() == Some(owner)
                || (default_provider.is_none() && owner == "claude-code")
        })
    {
        return None;
    }
    Some(preset)
}

/// Service-side counterpart of New Session's automatic local/connected project
/// choice. Explicit identities are filters, never hints that may be discarded.
pub async fn default_workspace(
    state: &AppState,
    machine: Option<&str>,
    project: Option<&str>,
) -> Result<(String, String), String> {
    let machines = state
        .store
        .as_ref()
        .ok_or("Machine registry unavailable")?
        .list_machines()
        .await
        .map_err(|_| "Machine registry unavailable")?;
    let policy = state.project_placement.snapshot();
    select_workspace(
        &machines,
        &policy,
        |id| state.runtime_router.connected(id),
        machine,
        project,
    )
}

fn select_workspace(
    machines: &[crate::store::MachineRecord],
    policy: &crate::project_placement::Configuration,
    connected: impl Fn(&str) -> bool,
    machine: Option<&str>,
    project: Option<&str>,
) -> Result<(String, String), String> {
    let mut candidates = Vec::new();
    for entry in machines {
        if entry.revoked
            || machine.is_some_and(|id| id != entry.id)
            || !policy.policy(&entry.id).hosts_projects
        {
            continue;
        }
        let roots: Vec<crate::machine_protocol::MachineWorkspace> = serde_json::from_value(
            entry
                .inventory
                .get("workspaces")
                .cloned()
                .unwrap_or_else(|| serde_json::json!([])),
        )
        .map_err(|_| "Invalid Machine project inventory")?;
        let selected = if project.is_some() {
            workspace(&roots, project).ok()
        } else {
            roots
                .iter()
                .find(|root| root.display_name == "columbus")
                .or_else(|| roots.first())
        };
        if let Some(root) = selected {
            let connected = connected(&entry.id);
            let rank = if connected && entry.connection_mode == "local" {
                0
            } else if connected {
                1
            } else {
                2
            };
            candidates.push((
                rank,
                root.display_name != "columbus",
                entry.id.clone(),
                root.id.clone(),
            ));
        }
    }
    candidates.sort();
    candidates
        .into_iter()
        .next()
        .map(|(_, _, machine, project)| (machine, project))
        .ok_or_else(|| {
            "Directory project is unavailable; choose a registered project and Machine".into()
        })
}

pub fn workspace<'a>(
    workspaces: &'a [crate::machine_protocol::MachineWorkspace],
    requested: Option<&str>,
) -> Result<&'a crate::machine_protocol::MachineWorkspace, String> {
    if let Ok(workspace) = resolve_machine_workspace(workspaces, requested) {
        return Ok(workspace);
    }
    // Legacy project bindings contain labels. Never interpret them as paths.
    let mut matches = workspaces
        .iter()
        .filter(|workspace| Some(workspace.display_name.as_str()) == requested);
    let candidate = matches
        .next()
        .ok_or("Directory project is unavailable on the selected Machine")?;
    if matches.next().is_some() {
        return Err("Directory project name is ambiguous; select its registered project id".into());
    }
    Ok(candidate)
}

pub(super) fn admitted_values(
    state: &AppState,
    req: &NewSessionRequest,
    generation: &ResolvedProviderGeneration,
) -> Result<BTreeMap<String, String>, String> {
    admitted_preset(
        state,
        &req.provider,
        req.preset.as_deref(),
        req.binding.as_ref(),
        generation,
    )
}

pub(super) fn admitted_preset(
    state: &AppState,
    provider: &str,
    preset: Option<&str>,
    binding: Option<&agents::Binding>,
    generation: &ResolvedProviderGeneration,
) -> Result<BTreeMap<String, String>, String> {
    let values = preset_values(state, provider, generation, preset)?;
    if let Some(b) = binding {
        let model = serde_json::json!(values.get("model"));
        let effort = serde_json::json!(
            ["reasoning_effort", "effort", "thought_level"]
                .into_iter()
                .find_map(|k| values.get(k))
        );
        if b.pair.as_ref().is_some_and(|pair| pair != &(model, effort))
            || b.route
                .as_ref()
                .is_some_and(|route| route["generation"] != generation.digest)
        {
            return Err("agent_conflict".into());
        }
    }
    Ok(values)
}

pub fn preset_values(
    state: &AppState,
    provider: &str,
    generation: &ResolvedProviderGeneration,
    preset: Option<&str>,
) -> Result<BTreeMap<String, String>, String> {
    let Some(preset) = preset.filter(|value| !value.is_empty()) else {
        return Ok(BTreeMap::new());
    };
    let (owner, id) = preset
        .split_once('/')
        .ok_or("preset must be provider/preset")?;
    if owner != provider {
        return Err("Directory preset belongs to another agent; choose a compatible preset or use agent defaults".into());
    }
    let package = state
        .provider_catalog
        .package(provider, &generation.version, &generation.digest)
        .ok_or("Provider package unavailable")?;
    package
        .manifest
        .configuration
        .presets
        .iter()
        .find(|preset| preset.id == id)
        .map(|preset| preset.values.clone())
        .ok_or_else(|| "Directory preset is unavailable in the installed agent version".into())
}

/// Save the values of the preset. `hub` has the session.
pub(super) fn configure(
    state: &AppState,
    hub: &Hub,
    session: &str,
    configuration: BTreeMap<String, String>,
) -> Result<(), String> {
    let meta = hub.session_info(session).map(|info| info.meta);
    for (key, value) in configuration {
        if key == "model"
            && let Some(meta) = meta.as_ref()
        {
            super::session_configuration::check_orchestrator_model_allowed(state, meta, &value)?;
        }
        hub.set_config_preference(session, key, serde_json::Value::String(value))?;
    }
    Ok(())
}

pub async fn apply_created(
    state: &AppState,
    principal: &ProductPrincipal,
    session: &str,
    folder: Option<&str>,
    configuration: BTreeMap<String, String>,
) -> Result<(), String> {
    // An actor began with them.
    if !state.hub.is_actor_session(session) {
        configure(state, &state.hub, session, configuration)?;
    }
    if let Some(folder) = folder {
        let actor = folder_actor(state, principal);
        let mutation = format!("created-folder:{session}");
        let result = state.hub.sync_apply_as(&actor, "folders", mutation.clone(), "place",
            &serde_json::json!({"session_ids":[session], "folder": if folder.is_empty() { None } else { Some(folder) }}));
        // A removed directory must not turn a successfully created session into
        // an error inviting duplicate retries. Its session remains at Global.
        if result.is_err() && state.hub.folder_defaults(&actor, folder).is_err() {
            state.hub.sync_apply_as(
                &actor,
                "folders",
                mutation,
                "place",
                &serde_json::json!({"session_ids":[session],"folder":null}),
            )?;
        } else {
            result?;
        }
    }
    mcp_bindings::defaults::resolve_at_creation(state, principal, session, folder).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{inherited_preset, select_workspace, workspace};
    use crate::machine_protocol::MachineWorkspace;
    use crate::session_folders::defaults::{DefaultKey, ResolvedDefaults};

    #[test]
    fn inherited_preset_skips_foreign_preset_when_provider_changes_and_keeps_same_provider_or_broken_defaults()
     {
        let make = |provider: Option<&str>, preset: Option<&str>| {
            let mut defaults = ResolvedDefaults::default();
            if let Some(provider) = provider {
                defaults
                    .values
                    .insert(DefaultKey::Provider, Some(provider.to_owned()));
            }
            if let Some(preset) = preset {
                defaults
                    .values
                    .insert(DefaultKey::Preset, Some(preset.to_owned()));
            }
            defaults
        };

        let acme = make(Some("claude-code"), Some("claude-code/sonnet-xhigh"));
        assert_eq!(
            inherited_preset("claude-code", &acme, false).as_deref(),
            Some("claude-code/sonnet-xhigh")
        );
        assert_eq!(
            inherited_preset("claude-code", &acme, true).as_deref(),
            Some("claude-code/sonnet-xhigh")
        );
        assert_eq!(inherited_preset("antigravity", &acme, true), None);
        assert_eq!(inherited_preset("antigravity", &acme, false), None);

        let implicit_claude = make(None, Some("claude-code/sonnet-xhigh"));
        assert_eq!(
            inherited_preset("antigravity", &implicit_claude, true),
            None
        );
        assert_eq!(
            inherited_preset("antigravity", &implicit_claude, false),
            None
        );

        let retired = make(Some("antigravity"), Some("antigravity/retired"));
        assert_eq!(
            inherited_preset("antigravity", &retired, false).as_deref(),
            Some("antigravity/retired")
        );

        let broken = make(Some("claude-code"), Some("codex/missing"));
        assert_eq!(
            inherited_preset("claude-code", &broken, false).as_deref(),
            Some("codex/missing")
        );
    }

    #[test]
    fn directory_routes_use_product_authentication_and_operator_mutation_grants() {
        use super::super::{Method, RouteAuth, classify_route};
        for path in ["/api/folders", "/api/folders/f-test/defaults"] {
            assert_eq!(classify_route(&Method::GET, path), RouteAuth::Product);
            assert_eq!(classify_route(&Method::HEAD, path), RouteAuth::Product);
            assert_eq!(
                classify_route(&Method::POST, path),
                RouteAuth::ProductOperator
            );
            assert_eq!(
                classify_route(&Method::PATCH, path),
                RouteAuth::ProductOperator
            );
        }
    }

    /// A changed digest is a changed answer.
    #[test]
    fn random_machines_are_chosen_as_recorded() {
        use super::super::automations::placement_tests::{MACHINES, Rng, some_machines};
        use sha2::{Digest as _, Sha256};
        let policy = crate::project_placement::Configuration::bootstrap(None);
        let mut rng = Rng(53);
        let mut digest = Sha256::new();
        for _ in 0..50_000 {
            let mut machines = some_machines(&mut rng, 4);
            for machine in &mut machines {
                machine.connection_mode = rng.of(&["local", "outbound_wss"]).into();
            }
            let connected = rng.below(16);
            let chosen = select_workspace(
                &machines,
                &policy,
                |id| connected >> MACHINES.iter().position(|m| *m == id).unwrap() & 1 == 1,
                rng.of(&[None, None, Some("hawk"), Some("nowhere")]),
                rng.of(&[None, Some("p2"), Some("matrix"), Some("columbus")]),
            );
            digest.update(format!("{chosen:?}\n"));
        }
        assert_eq!(
            format!("{:x}", digest.finalize()),
            "1ae1e3c37e38b8c3e5f6db90f14ff41027934eb6509dfaa0367a267ec3a17d9c"
        );
    }

    #[test]
    fn automatic_placement_respects_explicit_bindings_and_revocation() {
        let machine = |id: &str, mode: &str| crate::store::MachineRecord {
            id: id.into(),
            display_name: id.into(),
            connection_mode: mode.into(),
            platform: "linux".into(),
            architecture: "x86_64".into(),
            status: "online".into(),
            inventory: serde_json::json!({"workspaces":[{"id":"project-id","display_name":"acme","canonical_path":"/trusted/acme"}]}),
            last_seen_at_ms: None,
            revoked: false,
            fingerprint: None,
        };
        let mut machines = vec![machine("remote", "remote"), machine("local-host", "local")];
        let policy = crate::project_placement::Configuration::bootstrap(None);
        assert_eq!(
            select_workspace(&machines, &policy, |_| true, None, Some("acme")).unwrap(),
            ("local-host".into(), "project-id".into())
        );
        assert_eq!(
            select_workspace(
                &machines,
                &policy,
                |_| true,
                Some("remote"),
                Some("project-id")
            )
            .unwrap()
            .0,
            "remote"
        );
        assert!(
            select_workspace(&machines, &policy, |_| true, Some("missing"), Some("acme")).is_err()
        );
        assert!(
            select_workspace(&machines, &policy, |_| true, None, Some("missing-project")).is_err()
        );
        machines[1].revoked = true;
        assert!(
            select_workspace(
                &machines,
                &policy,
                |_| true,
                Some("local-host"),
                Some("acme")
            )
            .is_err()
        );
        assert_eq!(
            select_workspace(&machines, &policy, |_| true, None, None)
                .unwrap()
                .0,
            "remote"
        );
    }

    #[test]
    fn legacy_projects_only_resolve_unambiguous_registered_roots() {
        let projects = vec![
            MachineWorkspace {
                id: "one".into(),
                display_name: "acme".into(),
                canonical_path: "/trusted/one".into(),
            },
            MachineWorkspace {
                id: "two".into(),
                display_name: "other".into(),
                canonical_path: "/trusted/two".into(),
            },
        ];
        assert_eq!(workspace(&projects, Some("one")).unwrap().id, "one");
        assert_eq!(workspace(&projects, Some("acme")).unwrap().id, "one");
        assert!(workspace(&projects, Some("/trusted/one")).is_err());
        assert!(workspace(&projects, None).is_err());
        let mut ambiguous = projects.clone();
        ambiguous[1].display_name = "acme".into();
        assert!(workspace(&ambiguous, Some("acme")).is_err());
        assert_eq!(workspace(&ambiguous, Some("one")).unwrap().id, "one");
    }
}
