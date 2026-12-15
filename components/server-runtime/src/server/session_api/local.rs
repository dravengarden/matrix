use super::*;

pub(in crate::server) async fn create_local_session(
    state: &Arc<AppState>,
    authenticated: &AuthenticatedProductRequest,
    req: NewSessionRequest,
    session_id: String,
    cwd: Option<String>,
    provider_account_id: crate::provider_account::ProviderAccountId,
    inheritance: Option<&SessionCreationInheritance>,
) -> Response {
    let principal = &authenticated.principal;
    let named = !provider_account_id.is_default();
    if named
        && req
            .initial_prompt
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty())
    {
        return (
            StatusCode::CONFLICT,
            "named_account_requires_enrolled_runtime",
        )
            .into_response();
    }
    let registration = match prepare(
        state,
        principal,
        &req,
        &session_id,
        cwd,
        &provider_account_id,
    ) {
        Ok(r) => r,
        Err(e) => return (StatusCode::BAD_REQUEST, e).into_response(),
    };
    let initial_prompt_id = creation_prompt_id(&session_id, req.initial_prompt.as_deref());

    if let Err(error) = Box::pin(agents::policy::reserve(
        state,
        &registration,
        req.binding.as_ref(),
        req.preset.as_deref(),
        inheritance.map(|i| (i.source_session_id.as_str(), i.delegated)),
        agents::CallerKind::of(authenticated),
        Some((principal, req.folder_id.as_deref(), None)),
    ))
    .await
    {
        return (StatusCode::CONFLICT, error).into_response();
    }
    if let Err(error) = session_context::initialize_with_prompt(
        state,
        principal,
        &session_id,
        req.context_sources,
        creation_prompt_id(&session_id, req.initial_prompt.as_deref()),
        req.initial_prompt.as_deref(),
    )
    .await
    {
        return (StatusCode::CONFLICT, error).into_response();
    }
    if let Err(error) =
        provider_accounts::registration::register_local(&state.accounts, registration).await
    {
        return (StatusCode::CONFLICT, error).into_response();
    }
    if let Err(error) =
        agents::persist(state, &principal.user_id, &session_id, req.binding.as_ref()).await
    {
        return (StatusCode::CONFLICT, error).into_response();
    }
    if inheritance.is_some()
        && let Err(error) = apply_creation_settings(
            state,
            principal,
            &session_id,
            None,
            BTreeMap::new(),
            inheritance,
        )
        .await
    {
        return (StatusCode::BAD_REQUEST, error).into_response();
    }
    if !named && let Err(error) = state.supervisor.start_registered_session(&session_id) {
        return (StatusCode::BAD_REQUEST, error).into_response();
    }
    if let Some(prompt) = req
        .initial_prompt
        .filter(|prompt| !prompt.trim().is_empty())
    {
        let cmid = format!("initial:{session_id}");
        if let Err(error) =
            send_delivery::record_steer_dispatch(state, &session_id, &cmid, &authenticated.caller)
                .await
        {
            state.hub.set_status(
                &session_id,
                crate::agent_model::Status::Crashed,
                Some(format!("Initial prompt dispatch record failed: {error}")),
            );
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                "Initial prompt failed; dispatch origin could not be persisted",
            )
                .into_response();
        }
        if let Err(message) = state.supervisor.send(
            &session_id,
            AgentCommand::Prompt(
                peer_notices::goal_creation::prompt_blocks(prompt, inheritance),
                Some(cmid),
                None,
            ),
        ) {
            state.hub.set_status(
                &session_id,
                crate::agent_model::Status::Crashed,
                Some(format!("Initial prompt failed: {message}")),
            );
            return (
                StatusCode::CONFLICT,
                "Initial prompt failed; inspect session context before retrying",
            )
                .into_response();
        }
    }
    if let Err(error) = session_context::initialized(state, &session_id).await {
        return (StatusCode::CONFLICT, error).into_response();
    }
    let mut response = serde_json::json!(NewSessionResponse {
        agent_id: req.binding.as_ref().map(|b| b.id.clone()),
        agent_revision: req.binding.as_ref().map(|b| b.revision),
        session_id,
        initial_prompt_id,
        provider_version: String::new(),
        provider_generation_digest: String::new(),
        provider_account_id,
        provider_auth_generation: None,
    });
    if named {
        response["launch_blocked"] = serde_json::json!("named_account_requires_enrolled_runtime");
    }
    (StatusCode::CREATED, Json(response)).into_response()
}

fn prepare(
    state: &AppState,
    principal: &crate::product_auth::ProductPrincipal,
    req: &NewSessionRequest,
    session_id: &str,
    cwd: Option<String>,
    provider_account_id: &crate::provider_account::ProviderAccountId,
) -> Result<crate::core::SessionRegistration, String> {
    if provider_account_id.is_default() {
        return state.supervisor.prepare_session_on_with_id(
            session_id,
            &req.provider,
            cwd,
            req.origin,
            req.system,
            crate::supervisor::SessionPlacement {
                machine_id: &req.machine_id,
                workspace: None,
                execution_binding: None,
            },
            crate::supervisor::ProviderGeneration {
                account_id: Some(provider_account_id),
                version: "",
                digest: "",
                auth_generation: None,
                behavior: None,
            },
            product_session_owner(
                state.product_auth_enabled || req.binding.is_some(),
                principal,
            ),
        );
    }
    // A named local registration is durable context, never an authorization
    // to use the host login. Worker start still requires an enrolled binding.
    if !state.product_auth_enabled
        || req.machine_id != "local"
        || !state.supervisor.runtime_allowed(&req.provider, "local")
        || crate::provider::lookup(&req.provider).is_none()
    {
        return Err("invalid_local_registration".into());
    }
    let cwd = state
        .supervisor
        .workspace_root()
        .join(cwd.unwrap_or_default());
    Ok(crate::core::SessionRegistration {
        id: session_id.into(),
        provider: req.provider.clone(),
        provider_account_id: provider_account_id.clone(),
        provider_version: String::new(),
        provider_generation_digest: String::new(),
        provider_auth_generation: None,
        provider_behavior: None,
        machine_id: "local".into(),
        workspace_id: None,
        workspace_name: None,
        workspace_source_path: None,
        execution_binding: None,
        cwd: cwd.display().to_string(),
        title: format!("{} · {}", req.provider, cwd.display()),
        origin: req.origin,
        system: req.system,
        owner_user_id: Some(principal.user_id.clone()),
        owner_username: Some(principal.username.clone()),
    })
}
