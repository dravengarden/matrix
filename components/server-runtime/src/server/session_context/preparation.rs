//! The new session for a prompt with another agent, and what is left when there is none.
use super::*;

pub async fn creation_error(response: Response) -> String {
    let status = response.status();
    let fallback = format!("Session creation refused (HTTP {})", status.as_u16());
    let Ok(bytes) = axum::body::to_bytes(response.into_body(), 4096).await else {
        return fallback;
    };
    if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) {
        return value
            .get("error")
            .and_then(|error| error.as_str().or_else(|| error.get("code")?.as_str()))
            .filter(|text| !text.trim().is_empty())
            .map_or(fallback, str::to_owned);
    }
    String::from_utf8(bytes.to_vec())
        .ok()
        .filter(|text| !text.trim().is_empty())
        .unwrap_or(fallback)
}

/// A continuation in the source's project on its Machine picks up the work
/// where it stands: a new worktree holding the source's commits and uncommitted
/// changes. The source's own worktree stays intact for Undo and Restore.
/// A finalized colocated binding already attests a prepared worktree, even
/// when the source has no resumable native conversation (e.g. after Clear).
pub(super) fn workspace_base(
    state: &AppState,
    source: &crate::core::SessionMeta,
    target: &NextAgent,
) -> Result<Option<String>, String> {
    let Ok((machine_id, _, project)) = fork::placement(source) else {
        return Ok(None);
    };
    let colocated = source
        .execution_binding
        .as_ref()
        .and_then(|binding| binding.colocated());
    if colocated
        .as_ref()
        .is_some_and(|binding| !binding.mode.is_worktree())
        || (colocated.is_none()
            && source.workspace_source_path.as_deref() == Some(source.cwd.as_str()))
    {
        return Ok(None);
    }
    let has_workspace =
        state.hub.agent_session_id_for_resume(&source.id).is_some() || colocated.is_some();
    if machine_id != target.machine_id || project != target.cwd || !has_workspace {
        return Ok(None);
    }
    let required_protocol = fork::workspace_fork_protocol(target);
    if state
        .machine_control
        .machine_supports(&machine_id, required_protocol)
    {
        return Ok(Some(source.id.clone()));
    }
    // An automatic handoff on a colocated target must not silently discard
    // the source's work just because the target cannot prepare that fork.
    if required_protocol == crate::machine_protocol::COLOCATED_FORK_WORKSPACE_PROTOCOL_VERSION {
        return Err(format!(
            "Machine {machine_id} must be updated before it can prepare a forked colocated workspace"
        ));
    }
    Ok(None)
}

/// Why there is no session for the new agent.
pub(super) enum Unprepared {
    /// It cannot begin at an actor. Nothing was written.
    OnlyInTheHub(String),
    Failed(String),
}

impl From<String> for Unprepared {
    fn from(error: String) -> Self {
        Self::Failed(error)
    }
}

/// With `at_actor` the new session begins at its actor, or not at all.
pub(super) async fn prepare_target(
    state: &Arc<AppState>,
    auth: &AuthenticatedProductRequest,
    id: &str,
    context: &Context,
    delivery: &Delivery,
    at_actor: bool,
) -> Result<Option<String>, Unprepared> {
    crate::server::agents::policy::check(state, id).await?;
    let target_id = &delivery.session_id;
    let workspace_base = if let Some(target) = &context.next_agent {
        let staged_owner_consent = state
            .hub
            .setting(&paid_consent_key(id))
            .and_then(|value| value.as_u64())
            == Some(context.revision);
        validate_target(target, staged_owner_consent)?;
        let source = owned(state, &auth.principal, id)?.meta;
        inheritance::preflight(state, auth, &source, target).await?;
        let workspace_base = workspace_base(state, &source, target)?;
        let actor = folder_actor(state, &auth.principal);
        state.hub.continuation_folder(id, &actor)?;
        save(
            state,
            target_id,
            &Context {
                revision: 1,
                sources: context.sources.clone(),
                delivery: Some(delivery.clone()),
                workspace_base: workspace_base.clone(),
                ..Context::default()
            },
        )
        .await?;
        let create = NewSessionRequest {
            agent_id: context.staged_agent.as_ref().map(|a| a.id.clone()),
            agent_revision: context.staged_agent.as_ref().map(|a| a.revision),
            overrides: context
                .staged_agent
                .as_ref()
                .map(|a| a.overrides.clone())
                .unwrap_or_default(),
            binding: agents::staged_binding(
                state,
                &auth.principal.user_id,
                context.staged_agent.as_ref(),
            )
            .await?,
            provider: target.provider.clone(),
            provider_account_id: Some(target.provider_account_id.clone()),
            machine_id: target.machine_id.clone(),
            runtime_machine_id: target.runtime_machine_id.clone(),
            cwd: Some(target.cwd.clone()),
            preset: target.preset.clone(),
            sol_delegation: None,
            defer_sol_delegation_snapshot: false,
            folder_id: None,
            system: false,
            origin: SessionOrigin::Web,
            initial_prompt: None,
            context_sources: vec![],
            reserved_id: Some(target_id.clone()),
            retained_auth_generation: None,
            // What waits in the source follows, by a transaction of the main Store.
            seed: Seed {
                place: Place::Hub,
                ..Seed::default()
            },
        };
        if at_actor {
            begin_at_actor(
                state,
                auth,
                &source,
                target,
                target_id,
                create,
                staged_owner_consent,
            )
            .await?;
        } else {
            let response = crate::server::agents::policy::CONTINUATION
                .scope(
                    id.to_owned(),
                    api_new_session(State(state.clone()), Extension(auth.clone()), Json(create)),
                )
                .await;
            if !response.status().is_success() {
                return Err(creation_error(response).await.into());
            }
        }
        current_authority(state, auth)?;
        let source = owned(state, &auth.principal, id)?.meta;
        let destination = owned(state, &auth.principal, target_id)?.meta;
        if at_actor {
            // The actor began with the rest.
            if target.inherit_settings {
                inheritance::settle(state, &source, &destination);
            }
        } else {
            if target.inherit_settings {
                inheritance::apply(state, &source, &destination, target)?;
            }
            let staged_owner_consent = state
                .hub
                .setting(&paid_consent_key(id))
                .and_then(|value| value.as_u64())
                == Some(context.revision);
            apply_overrides(state, target_id, &target.config, staged_owner_consent)?;
        }
        state
            .hub
            .place_continuation(id, target_id, target.inherit_settings, &actor)?;
        workspace_base
    } else {
        None
    };
    current_authority(state, auth)?;
    owned(state, &auth.principal, id)?;
    let admitted = crate::session_context::read(&state.hub, id)?;
    if admitted.revision != context.revision
        || !admitted
            .delivery
            .as_ref()
            .is_some_and(|previous| previous.operation == delivery.operation)
    {
        return Err("The pending handoff changed during preparation; inspect its destination before retrying".to_owned().into());
    }
    validate_sources_for_session(state, &auth.principal, id, &context.sources).await?;
    owned(state, &auth.principal, target_id)?;
    crate::server::agents::policy::check(state, target_id).await?;
    Ok(workspace_base)
}

async fn begin_at_actor(
    state: &Arc<AppState>,
    auth: &AuthenticatedProductRequest,
    source: &crate::core::SessionMeta,
    target: &NextAgent,
    target_id: &str,
    mut create: NewSessionRequest,
    by_owner: bool,
) -> Result<(), Unprepared> {
    let inherit = target.inherit_settings;
    create.seed = Seed {
        title: Some(source.title.clone()),
        inherit: inherit.then(|| Box::new((source.clone(), target.clone()))),
        preferences: target.config.clone(),
        by_owner,
        drafts: Vec::new(),
        place: Place::Actor,
    };
    match session_births::successor(state, auth, &source.id, target_id, create).await {
        Successor::Begun => Ok(()),
        Successor::NotBegun(reason) => Err(Unprepared::OnlyInTheHub(reason)),
        Successor::Open => Err(Unprepared::Failed(
            "The new session is not ready yet, so nothing was sent.".to_owned(),
        )),
    }
}

/// No prompt has been submitted on this path. Preserve that definite outcome
/// and release any dormant destination's fence. Failed persistence remains
/// observation-only; never guess that a post-dispatch error means failure.
pub(super) async fn preparation_failed(
    state: &AppState,
    id: &str,
    context: &mut Context,
    delivery: &mut Delivery,
    error: String,
) -> Result<(), String> {
    delivery.state = "failed".into();
    delivery.error = Some(
        if delivery.session_id != id && state.hub.session_info(&delivery.session_id).is_some() {
            format!(
                "{error} A destination was created but no message was sent. Inspect or delete that session before retrying."
            )
        } else {
            error
        },
    );
    if delivery.session_id != id
        && state
            .hub
            .setting(&crate::session_context::key(&delivery.session_id))
            .is_some()
    {
        let mut target = crate::session_context::read(&state.hub, &delivery.session_id)?;
        advance_applied(&mut target)?;
        target.sources.clear();
        target.next_agent = None;
        target.staged_agent = None;
        target.injection = None;
        target.carried_queue_ids.clear();
        target.delivery = Some(delivery.clone());
        save(state, &delivery.session_id, &target).await?;
    }
    context.revision = context
        .revision
        .checked_add(1)
        .ok_or("Context revision exhausted")?;
    context.delivery = Some(delivery.clone());
    save(state, id, context).await
}
