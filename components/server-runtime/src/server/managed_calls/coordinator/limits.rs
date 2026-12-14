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
pub(super) async fn reserve<'a>(
    state: &'a Arc<AppState>,
    meta: &crate::core::SessionMeta,
    ledger: &Ledger,
    retry: Retry<'_>,
    target: &str,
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
    if mandatory
        && (!latest.enabled
            || !latest.targets.iter().any(|v| v.agent == target)
            || request.purpose.is_image()
                && agent_tools::image_refusal(&latest, &meta.provider, target).is_some())
    {
        return Err(error("mandatory_policy_denied", "not_submitted"));
    }
    let actual = turn_budget::admit(&state.hub, state.store.as_ref(), &meta.id, &latest).await?;
    if actual != owner_turn {
        return Err(error("owner_turn_changed", "not_submitted"));
    }
    Ok(serial)
}
