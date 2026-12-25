//! Durable destination registration for a linked copy.
use super::*;

pub(super) async fn admit_duplicate(
    state: &AppState,
    auth: &AuthenticatedProductRequest,
    request: &mut DuplicateRequest,
) -> Result<Option<agents::Binding>, String> {
    let mut admitted = None;
    if let Some(id) = &request.agent_id {
        if !request.config.is_empty() {
            return Err("invalid_override".into());
        }
        let b = agents::resolve_pinned(
            state,
            &auth.principal.user_id,
            id,
            request.agent_revision,
            &request.overrides,
            auth.is_person(),
        )
        .await
        .map_err(str::to_owned)?;
        request.agent_id = Some(b.id.clone());
        admitted = Some(agents::Binding {
            alias: None,
            ..b.clone()
        });
        request.agent_revision = Some(b.revision);
        request.provider = b.provider;
        request.provider_account_id = b.account;
        request.preset = b.preset;
    }
    Ok(admitted)
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn create_duplicate_destination(
    state: &Arc<AppState>,
    auth: &AuthenticatedProductRequest,
    id: &str,
    source: &SessionMeta,
    selection: &NextAgent,
    plan: &DuplicatePlan,
    request: &DuplicateRequest,
    binding: Option<agents::Binding>,
    machine_id: String,
    runtime_machine_id: Option<String>,
    project: String,
) -> Result<(), String> {
    let mut seed = Seed {
        title: Some(marked_title(&source.title, COPY)),
        preferences: request.config.clone(),
        by_owner: auth.caller.is_person(),
        ..Seed::default()
    };
    if selection.inherit_settings {
        seed.inherit = Some(Box::new((source.clone(), selection.clone())));
        seed.drafts = state.hub.drafts_for_fork(id, &auth.caller)?;
    }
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
                title: source.title.clone(),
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
        binding,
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
        seed,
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

#[tokio::test]
async fn linked_copy_carries_nondefault_alias_binding_through_session_admission() {
    use serde_json::json;
    let fixture = crate::server::peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let (_, alias, preset) = agents::tests_support::legacy_variant(state).await.unwrap();
    agents::startup(state).await;
    let auth = AuthenticatedProductRequest {
        principal: crate::product_auth::ProductPrincipal {
            user_id: crate::server::capability_exposure::test_support::OWNER_ID.into(),
            username: "owner".into(),
            role: crate::admin::AdminRole::Owner,
        },
        caller: crate::prompt_origin::RequestCaller::Person,
        cookie_session: None,
        device_identity: None,
        permissions: None,
    };
    let mut request: DuplicateRequest =
        serde_json::from_value(json!({"operation":"linked","agent_id":alias})).unwrap();
    let binding = admit_duplicate(state, &auth, &mut request)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(binding.id, alias);
    let mut create:NewSessionRequest=serde_json::from_value(json!({"machine_id":"project","cwd":"/project","agent_id":request.agent_id,"agent_revision":request.agent_revision,"provider":request.provider,"provider_account_id":request.provider_account_id,"preset":request.preset})).unwrap();
    create.binding = Some(binding);
    agents::prepare_session(state, &auth, &mut create)
        .await
        .unwrap();
    assert_eq!(create.preset, Some(format!("codex/{}", preset.id)));
    assert_eq!(create.binding.unwrap().id, request.agent_id.unwrap());
}
