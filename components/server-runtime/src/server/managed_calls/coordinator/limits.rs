use super::*;

type Retry<'a> = (&'a str, Option<&'a str>, &'a Request, tokio::time::Instant);

pub(super) async fn existing(
    state: &Arc<AppState>,
    ledger: &Ledger,
    (requested, preset, request, deadline): Retry<'_>,
) -> Option<Value> {
    match ledger.observe(&request.request_id).await {
        Ok(Some(original)) => Some(
            replay(
                state,
                ledger,
                &original,
                (requested, preset),
                request,
                deadline,
            )
            .await,
        ),
        Ok(None) => None,
        Err(_) => Some(error("capacity", "not_submitted")),
    }
}

/// Never await approval, worker readiness or replay while holding this lock.
#[allow(clippy::too_many_arguments)]
pub(super) async fn reserve<'a>(
    state: &'a Arc<AppState>,
    meta: &crate::core::SessionMeta,
    ledger: &Ledger,
    retry: Retry<'_>,
    target: &str,
    target_runtime_machine: &str,
    owner_turn: i64,
    mandatory: bool,
) -> Result<tokio::sync::MutexGuard<'a, ()>, Value> {
    let serial = state.managed_calls.admission.lock().await;
    let (submitted, preset, request, deadline) = retry;
    match ledger.observe(&request.request_id).await {
        Ok(Some(original)) => {
            drop(serial);
            return Err(replay(
                state,
                ledger,
                &original,
                (submitted, preset),
                request,
                deadline,
            )
            .await);
        }
        Err(_) => return Err(error("capacity", "not_submitted")),
        Ok(None) => {}
    }
    let latest = agent_tools::admitted_calls(state, meta).await;
    if mandatory {
        let Ok(Some(policy)) =
            Box::pin(crate::server::agents::policy::current(state, &meta.id)).await
        else {
            return Err(error("policy_unavailable", "not_submitted"));
        };
        if !crate::server::agents::policy::allows_call(
            &policy,
            &meta.provider,
            target,
            request,
            &latest,
        ) {
            return Err(error("mandatory_policy_denied", "not_submitted"));
        }
    }
    let actual = turn_budget::admit(&state.hub, state.store.as_ref(), &meta.id, &latest).await?;
    if actual != owner_turn {
        return Err(error("owner_turn_changed", "not_submitted"));
    }
    super::super::p10_gate::check_and_reserve_managed_call(
        state,
        meta,
        target,
        target_runtime_machine,
        request,
        owner_turn,
    )
    .await?;
    Ok(serial)
}

/// Pin the exact child runtime Machine, acquire the serialized admission lock,
/// reserve the P10 hold, run preflight/ledger admission, and cancel the
/// `Prepared` P10 hold on any confirmed pre-insert failure.
#[allow(clippy::too_many_arguments)]
pub(super) async fn reserve_and_admit(
    state: &Arc<AppState>,
    meta: &crate::core::SessionMeta,
    ledger: &Ledger,
    retry: Retry<'_>,
    target: &agent_tools::CallTarget,
    continued: Option<&crate::core::SessionMeta>,
    selection: &'static str,
    generation: Option<(String, String)>,
    owner_turn: i64,
    mandatory: bool,
    ids: (&str, &str),
) -> Result<Record, Value> {
    let (submitted, preset, request, deadline) = retry;
    if super::super::release::requested(request)
        && (submitted != "auto"
            || preset.is_some()
            || crate::server::agents::calls::active().is_some())
    {
        return Err(error("invalid_contract", "not_submitted"));
    }
    let claim = super::super::release::prepare(
        state,
        generation.as_ref(),
        request,
        meta,
        &target.agent,
        target.recorded_preset(),
        ids.0,
    )
    .await
    .map_err(|cause| {
        error(
            super::super::release::admission(request, &meta.id, ids.0, &cause),
            "not_submitted",
        )
    })?;
    let target_runtime_machine = match continued {
        Some(child) => child.machine_id.clone(),
        None => {
            super::child_runtime_pinned(
                state,
                meta.owner_user_id.as_deref(),
                &meta.machine_id,
                Some(meta.machine_id.as_str()),
                &target.agent,
                request.purpose.profile(),
                generation.as_ref().map(|(_, digest)| digest.as_str()),
            )
            .await
            .0
        }
    };
    let serial = reserve(
        state,
        meta,
        ledger,
        retry,
        &target.agent,
        &target_runtime_machine,
        owner_turn,
        mandatory,
    )
    .await?;
    let choice = crate::managed_calls::service::Choice {
        preset: target.recorded_preset(),
        selection,
        generation,
        owner_turn: Some(owner_turn),
    };
    let fence = match preflight::admission_fence(state, &request.conversation).await {
        Ok(fence) => fence,
        Err(refusal) => {
            drop(serial);
            super::super::p10_gate::cancel_prepared_on_preinsert_failure(
                state, meta, ledger, request, owner_turn, false,
            )
            .await;
            return Err(refusal);
        }
    };
    if let Err(cause) = super::super::release::reserve(state, claim).await {
        let reason = super::super::release::reservation(request, &meta.id, ids.0, &cause);
        drop(fence);
        drop(serial);
        super::super::p10_gate::cancel_prepared_on_preinsert_failure(
            state, meta, ledger, request, owner_turn, false,
        )
        .await;
        return Err(error(reason, "not_submitted"));
    }
    let admission =
        preflight::admit_in(state, meta, ledger, &target.agent, request, ids, &choice).await;
    drop(fence);
    drop(serial);
    match admission {
        Ok(record) => {
            if record.call_id != ids.0 {
                super::super::release::admission_lost(request, ids.0);
            }
            Ok(record)
        }
        Err(preflight::AdmitError::Preflight(refusal)) => {
            super::super::release::admission_lost(request, ids.0);
            super::super::p10_gate::cancel_prepared_on_preinsert_failure(
                state, meta, ledger, request, owner_turn, false,
            )
            .await;
            Err(replay::or_refuse(state, ledger, retry, refusal).await)
        }
        Err(preflight::AdmitError::Ledger(error_detail)) => {
            super::super::p10_gate::cancel_prepared_on_preinsert_failure(
                state, meta, ledger, request, owner_turn, true,
            )
            .await;
            Err(replay::admit_error(
                state,
                ledger,
                &error_detail.to_string(),
                (submitted, preset),
                request,
                deadline,
            )
            .await)
        }
    }
}

pub(super) async fn authorize(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    action: &Action,
) -> Result<(), Value> {
    let op = operation(action)?;
    match Box::pin(crate::server::agents::policy::current(state, &meta.id)).await {
        Ok(None) => Ok(()),
        Ok(Some(p)) if p.permits_tool(op) => Ok(()),
        Ok(Some(_)) => Err(error("mandatory_policy_denied", "not_submitted")),
        Err(_) => Err(error("policy_unavailable", "not_submitted")),
    }
}

fn operation(action: &Action) -> Result<&'static str, Value> {
    let op = match action {
        Action::Start { .. } => "calls.start",
        Action::Capabilities {} => "calls.capabilities",
        Action::Inspect { .. } => "calls.inspect",
        Action::Observe { .. } => "calls.observe",
        Action::Wait { .. } => "calls.wait",
        Action::Result { .. } => "calls.result",
        Action::Cancel { .. } => "calls.cancel",
        _ => return Err(error("invalid_contract", "not_submitted")),
    };
    Ok(op)
}

#[test]
fn policy_profiles_gateway_actions_use_the_matrix_tool_names() {
    let start=serde_json::from_value(json!({
        "kind":"start","provider":"codex","wait_ms":0,
        "request":{"schema":1,"request_id":"op","purpose":"analysis","instruction":"Check","context":{"scope":"current-worktree"},"access":"read-only","conversation":{"mode":"fresh"}}
    })).unwrap();
    let p = crate::store::policy_profiles::EffectivePolicy {
        tools: Some(["calls.capabilities".into()].into()),
        ..Default::default()
    };
    assert!(p.permits_tool(operation(&Action::Capabilities {}).unwrap()));
    assert_eq!(operation(&start).unwrap(), "calls.start");
    assert!(!p.permits_tool(operation(&start).unwrap()));
}
