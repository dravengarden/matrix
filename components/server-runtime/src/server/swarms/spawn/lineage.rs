use super::*;
pub(in crate::server) fn policy_parent(
    state: &AppState,
    coordinator: &SessionMeta,
    spawner: &str,
) -> Result<SessionMeta, SwarmError> {
    let parent = state
        .hub
        .session_info(spawner)
        .ok_or_else(|| SwarmError::new("session_not_found", "spawning session not found"))?
        .meta;
    if parent.owner_user_id != coordinator.owner_user_id
        || parent.provider != coordinator.provider
        || parent.provider_account_id != coordinator.provider_account_id
        || parent.machine_id != coordinator.machine_id
    {
        return Err(SwarmError::new(
            "permission_denied",
            "spawning session no longer matches coordinator placement",
        ));
    }
    Ok(parent)
}
