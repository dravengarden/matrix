use super::*;

/// The target a duplicate would create, without creating it.
#[derive(Debug, Deserialize)]
pub struct DuplicateOptionsRequest {
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub overrides: serde_json::Value,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub provider_account_id: crate::provider_account::ProviderAccountId,
    #[serde(default)]
    pub machine_id: Option<String>,
    #[serde(default)]
    pub runtime_machine_id: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub preset: Option<String>,
    #[serde(default = "inherit_by_default")]
    pub inherit_settings: bool,
}

fn non_empty(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

pub(super) fn source_execution_machine(source: &SessionMeta) -> Result<String, String> {
    let Some(binding) = &source.execution_binding else {
        return Ok(source.machine_id.clone());
    };
    if let Some(colocated) = binding.colocated() {
        return Ok(colocated.pending.machine_id);
    }
    let binding = binding.decode().map_err(|error| {
        tracing::debug!(%error,"workspace binding unavailable");
        "Wait until this session's workspace is ready before forking it"
    })?;
    if binding.managed.is_some() {
        return Err("A managed call cannot be forked".into());
    }
    Ok(binding.environment.machine_id)
}

pub(super) fn duplicate_options_placement(
    source: &SessionMeta,
    machine_id: Option<&str>,
    runtime_machine_id: Option<&str>,
    cwd: Option<&str>,
) -> Result<(String, Option<String>, String), String> {
    if source
        .execution_binding
        .as_ref()
        .and_then(|binding| binding.decode().ok())
        .is_some_and(|binding| binding.managed.is_some())
    {
        return Err("A managed call cannot be forked".into());
    }
    let req_machine = non_empty(machine_id);
    let req_runtime = non_empty(runtime_machine_id);
    let req_cwd = non_empty(cwd);
    if req_machine.is_none() && req_runtime.is_none() && req_cwd.is_none() {
        return placement(source);
    }
    let project = req_cwd
        .or_else(|| non_empty(source.workspace_id.as_deref()))
        .ok_or("This session has no project to fork")?;
    let (machine_id, runtime_machine_id) = match (req_machine, req_runtime) {
        (Some(machine), runtime) => (machine, runtime),
        (None, Some(runtime)) => (source_execution_machine(source)?, Some(runtime)),
        (None, None) => {
            let machine = source_execution_machine(source)?;
            let runtime = source
                .execution_binding
                .as_ref()
                .filter(|binding| binding.colocated().is_none())
                .map(|_| source.machine_id.clone());
            (machine, runtime)
        }
    };
    Ok((machine_id, runtime_machine_id, project))
}

/// The options a copy on another Provider or subscription would offer, so
/// the fork form can configure every option before the copy exists.
pub async fn duplicate_options(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
    Json(mut request): Json<DuplicateOptionsRequest>,
) -> Response {
    let result = async {
        current_authority(&state, &auth)?;
        let source = owned(&state, &auth.principal, &id)?.meta;
        if let Some(id) = &request.agent_id {
            let b = agents::resolve(
                &state,
                &auth.principal.user_id,
                id,
                &request.overrides,
                auth.is_person(),
            )
            .await
            .map_err(str::to_owned)?;
            request.provider = b.provider;
            request.provider_account_id = b.account;
            request.preset = b.preset;
            request.runtime_machine_id = b.pin.or(request.runtime_machine_id);
        }
        let (machine_id, runtime_machine_id, project) = duplicate_options_placement(
            &source,
            request.machine_id.as_deref(),
            request.runtime_machine_id.as_deref(),
            request.cwd.as_deref(),
        )?;
        let selection = NextAgent {
            provider: request.provider,
            provider_account_id: request.provider_account_id,
            machine_id,
            cwd: project,
            runtime_machine_id,
            preset: request.preset,
            inherit_settings: request.inherit_settings,
            config: serde_json::Map::new(),
        };
        inheritance::target_options(&state, &auth, &source, &selection).await
    }
    .await;
    match result {
        Ok(options) => Json(serde_json::json!({ "options": options })).into_response(),
        Err(error) => failure(error),
    }
}
