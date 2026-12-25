use super::*;

/// What the new session runs with, and the generation of its account that is scheduled.
#[expect(
    clippy::result_large_err,
    reason = "HTTP rejection is returned directly by the creation handler"
)]
pub(super) async fn creation_generation(
    state: &AppState,
    principal: &ProductPrincipal,
    req: &NewSessionRequest,
    machine: &crate::store::MachineRecord,
    account: &crate::provider_account::ProviderAccountId,
) -> Result<(ResolvedProviderGeneration, Option<u64>), Response> {
    let providers = runtime_inventory(machine);
    let mut provider_generation = provider_accounts::registration::generation(
        &state.accounts,
        &providers,
        &req.provider,
        &principal.user_id,
        account,
        &req.machine_id,
    )
    .await
    .map_err(|error| (StatusCode::CONFLICT, error).into_response())?;
    if crate::server::colocated_preparation::requires_split(
        state,
        &req.provider,
        &req.machine_id,
        Some((&provider_generation.version, &provider_generation.digest)),
    ) {
        return Err((StatusCode::CONFLICT, "execution_target_required").into_response());
    }
    let scheduling_generation = provider_generation.auth_generation;
    if let Some(retained) = req.retained_auth_generation
        && let Err(error) = provider_accounts::registration::retain_auth_generation(
            &mut provider_generation,
            account,
            retained,
        )
    {
        return Err((StatusCode::CONFLICT, error).into_response());
    }
    Ok((provider_generation, scheduling_generation))
}
