//! Durable destination registration for a linked copy.
use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) async fn create_duplicate_destination(
    state: &Arc<AppState>,
    auth: &AuthenticatedProductRequest,
    id: &str,
    source_title: &str,
    plan: &DuplicatePlan,
    request: &DuplicateRequest,
    machine_id: String,
    runtime_machine_id: Option<String>,
    project: String,
) -> Result<(), String> {
    if let Err(error) = save(
        state,
        &plan.destination,
        &Context {
            revision: 1,
            applied_revision: 1,
            sources: vec![id.to_owned()],
            waiting: vec![Link {
                session_id: id.to_owned(),
                before: plan.before_seq,
                title: source_title.to_owned(),
            }],
            workspace_base: plan.ws_base.clone(),
            workspace_include_uncommitted: plan.ws_include_uncommitted,
            ..Context::default()
        },
    )
    .await
    {
        if !plan.resumed
            && let Some(store) = state.store.as_ref()
        {
            let _ = store
                .delete_duplicate_receipt(&auth.principal.user_id, id, &request.operation)
                .await;
        }
        return Err(error);
    }
    let create = NewSessionRequest {
        agent_id: request.agent_id.clone(),
        agent_revision: request.agent_revision,
        overrides: request.overrides.clone(),
        binding: None,
        provider: request.provider.clone(),
        provider_account_id: Some(request.provider_account_id.clone()),
        machine_id,
        runtime_machine_id,
        cwd: Some(project),
        preset: request.preset.clone(),
        sol_delegation: None,
        defer_sol_delegation_snapshot: false,
        folder_id: None,
        system: false,
        origin: SessionOrigin::Web,
        initial_prompt: None,
        context_sources: vec![],
        reserved_id: Some(plan.destination.clone()),
        retained_auth_generation: None,
    };
    let response =
        api_new_session(State(state.clone()), Extension(auth.clone()), Json(create)).await;
    if !response.status().is_success() {
        state.hub.set_setting(
            crate::session_context::key(&plan.destination),
            serde_json::Value::Null,
        );
        if state.hub.session_info(&plan.destination).is_none()
            && let Some(store) = state.store.as_ref()
        {
            let _ = store
                .delete_duplicate_receipt(&auth.principal.user_id, id, &request.operation)
                .await;
        }
        return Err(creation_error(response).await);
    }
    Ok(())
}
