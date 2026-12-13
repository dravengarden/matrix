//! Final admission at native handoff, after the Controller channel delay.
use super::*;
use crate::store::agent_api_operations::Admission;
use crate::superagent::DispatchContext;

async fn admitted(state: &AppState, context: &DispatchContext) -> Result<(), &'static str> {
    // An unattended wake or follow-up is agent-initiated: its target session
    // runs on an Account the owner may have kept for their own use.
    crate::server::agents::initiated::child_of_allowed(state, context.target())
        .await
        .map_err(|refusal| refusal.code)?;
    let (revision, config) = settings(state, &context.owner).await?;
    if revision != context.revision {
        return Err("superagent_settings_changed");
    }
    let coordinator = visible(&state.hub, &context.owner, &context.coordinator)?;
    let (_, project, mode) = target(
        &state.hub,
        &context.owner,
        &coordinator,
        &config,
        &context.worker,
    )?;
    if context.follow_up && mode != Mode::Coordinate {
        return Err("observe_only");
    }
    model_ready(state, &coordinator, project.preset)?;
    if !context.follow_up {
        wake::quota_ready(state, &context.owner, &coordinator).await?;
    }
    if scope::current_evidence(state, &context.worker)
        .await?
        .marker
        != context.evidence
    {
        return Err("evidence_changed");
    }
    let owner = state
        .store
        .as_ref()
        .ok_or("unavailable")?
        .user_by_id(&context.owner)
        .await
        .map_err(|_| "unavailable")?
        .ok_or("permission_denied")?;
    if owner.disabled_at_ms.is_some()
        || !super::super::product_principal(&state.hub, &owner).can_reorder()
    {
        return Err("permission_denied");
    }
    Ok(())
}

pub async fn dispatch(state: Arc<AppState>, req: crate::core::DispatchReq) {
    let context = req
        .ownership
        .supervision()
        .expect("typed supervision dispatch");
    let Some(cmid) = req.cmid.as_deref() else {
        return;
    };
    let Some(store) = state.store.as_ref() else {
        state.hub.abandon_superagent_prompt(&req.session_id, cmid);
        return;
    };
    let _guard = WRITES.lock().await;
    let operation = format!(
        "sa-delivery-{}",
        crate::superagent::patterns::digest(cmid.as_bytes())
    );
    let new = store
        .admit_agent_operation(
            &context.owner,
            &context.worker,
            &operation,
            &context.evidence,
        )
        .await;
    if !matches!(new, Ok(Admission::New)) {
        state.hub.abandon_superagent_prompt(&req.session_id, cmid);
        return;
    }
    let result = match admitted(&state, context).await {
        Err(reason) => Err(reason.to_owned()),
        Ok(()) => {
            if let Some(_op_guard) = state
                .hub
                .reserve_in_flight_dispatch_cmid(&req.session_id, cmid)
            {
                let record = crate::prompt_origin::PromptDispatchRecord {
                    session_id: req.session_id.clone(),
                    cmid: cmid.to_owned(),
                    origin: req.dispatch_origin.clone(),
                    trigger: req.trigger.clone(),
                    dispatched_at_ms: chrono::Utc::now().timestamp_millis(),
                    undelivered_retired: false,
                    dispatch_seq: 0,
                };
                match store.record_prompt_dispatch_if_compatible(&record).await {
                    Ok(true) => {
                        state.hub.record_prompt_dispatch(
                            &req.session_id,
                            cmid.to_owned(),
                            req.dispatch_origin.clone(),
                            req.trigger.clone(),
                            record.dispatched_at_ms,
                        );
                        drop(_op_guard);
                        deliver(&state, context, &req.text, cmid).await
                    }
                    Ok(false) => Err("dispatch_provenance_conflict".to_owned()),
                    Err(_) => Err("dispatch_provenance_unavailable".to_owned()),
                }
            } else {
                Err("operation_id_reserved".to_owned())
            }
        }
    };
    if result.is_err() {
        state.hub.abandon_superagent_prompt(&req.session_id, cmid);
    }
    let outcome = json!({"kind":"delivery","status":if result.is_ok(){"handed_off"}else{"not_sent"},
        "session_id":context.worker,"coordinator":context.coordinator,"evidence":context.evidence,
        "reason":result.err(),"completion":"Native task completion requires fresh evidence."});
    if let Err(error) = store
        .finish_agent_operation(&context.owner, &context.worker, &operation, &outcome)
        .await
    {
        tracing::warn!(%error, "superagent delivery receipt remains unknown");
    }
}

/// Hand a supervised prompt to its target worker through the same account
/// gate as every other dispatch: admission, account state and uncertain
/// effects.
async fn deliver(
    state: &Arc<AppState>,
    context: &DispatchContext,
    text: &str,
    cmid: &str,
) -> Result<(), String> {
    let target = context.target();
    super::super::provider_accounts::controls::handoff(&state.accounts, target, || {
        let key = super::super::provider_fence_key_for_session(&state.hub, target);
        let fences = state.plugin_lifecycle_fences.read();
        if key
            .as_ref()
            .and_then(|key| fences.get(key))
            .is_some_and(|s| *s != PluginFenceState::Installing)
        {
            return Err("superagent_provider_held".into());
        }
        state
            .supervisor
            .send_superagent_existing(context, text, cmid.to_owned())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::agents::tests_support::deny_parent;

    #[tokio::test]
    async fn unattended_wakes_and_follow_ups_respect_owner_started_only_accounts() {
        let fixture = crate::server::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let (owner, worker) = deny_parent(state, "sa-worker").await;
        for follow_up in [false, true] {
            let context = DispatchContext {
                owner: owner.clone(),
                coordinator: worker.clone(),
                worker: worker.clone(),
                revision: 1,
                evidence: "marker".into(),
                follow_up,
            };
            assert_eq!(
                admitted(state, &context).await,
                Err("agent_initiated_use_denied"),
                "follow_up={follow_up}"
            );
        }
    }
}
