use super::*;

pub(super) async fn create_local_session(
    state: &Arc<AppState>,
    authenticated: &AuthenticatedProductRequest,
    req: NewSessionRequest,
    session_id: String,
    cwd: Option<String>,
    provider_account_id: crate::provider_account::ProviderAccountId,
    inheritance: Option<&SessionCreationInheritance>,
) -> Response {
    let principal = &authenticated.principal;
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
    let initial_prompt_id = creation_prompt_id(&session_id, req.initial_prompt.as_deref());
    match state.supervisor.prepare_session_on_with_id(
        &session_id,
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
            account_id: Some(&provider_account_id),
            version: "",
            digest: "",
            auth_generation: None,
            behavior: None,
        },
        product_session_owner(state.product_auth_enabled, principal),
    ) {
        Ok(registration) => {
            if let Err(error) = Box::pin(agents::policy::reserve(
                state,
                &registration,
                req.binding.as_ref(),
                req.preset.as_deref(),
                inheritance.map(|i| (i.source_session_id.as_str(), i.delegated)),
                agents::CallerKind::of(authenticated),
                Some((principal, req.folder_id.as_deref())),
            ))
            .await
            {
                return (StatusCode::CONFLICT, error).into_response();
            }
            if let Err(error) = register(&state.accounts, registration, None).await {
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
            if let Err(error) = state.supervisor.start_registered_session(&session_id) {
                return (StatusCode::BAD_REQUEST, error).into_response();
            }
            if let Some(prompt) = req
                .initial_prompt
                .filter(|prompt| !prompt.trim().is_empty())
            {
                let cmid = format!("initial:{session_id}");
                if let Err(error) = send_delivery::record_steer_dispatch(
                    state,
                    &session_id,
                    &cmid,
                    &authenticated.caller,
                )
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
            (
                StatusCode::CREATED,
                Json(NewSessionResponse {
                    agent_id: req.binding.as_ref().map(|b| b.id.clone()),
                    agent_revision: req.binding.as_ref().map(|b| b.revision),
                    session_id,
                    initial_prompt_id,
                    provider_version: String::new(),
                    provider_generation_digest: String::new(),
                    provider_account_id,
                    provider_auth_generation: None,
                }),
            )
                .into_response()
        }
        Err(message) => (StatusCode::BAD_REQUEST, message).into_response(),
    }
}
