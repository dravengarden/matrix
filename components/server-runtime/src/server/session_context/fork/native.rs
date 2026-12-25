//! What a native fork keeps from its source.
use super::*;

pub(super) fn native_selection(
    source: &SessionMeta,
    machine_id: &str,
    runtime_machine_id: Option<&str>,
    project: &str,
) -> NextAgent {
    NextAgent {
        provider: source.provider.clone(),
        provider_account_id: source.provider_account_id.clone(),
        machine_id: machine_id.to_owned(),
        cwd: project.to_owned(),
        runtime_machine_id: runtime_machine_id.map(str::to_owned),
        preset: None,
        inherit_settings: true,
        config: serde_json::Map::new(),
    }
}

pub(super) fn destination_matches_native_source(
    created: &SessionMeta,
    source: &SessionMeta,
) -> bool {
    created.provider == source.provider
        && created.provider_account_id == source.provider_account_id
        && created.machine_id == source.machine_id
        && created.provider_auth_generation == source.provider_auth_generation
}

/// What the actor of a native fork begins with.
pub(super) fn native_seed(
    state: &AppState,
    auth: &AuthenticatedProductRequest,
    source: &SessionMeta,
    selection: &NextAgent,
    config: &serde_json::Map<String, serde_json::Value>,
) -> Result<Seed, String> {
    Ok(Seed {
        title: Some(marked_title(&source.title, FORK)),
        inherit: Some(Box::new((source.clone(), selection.clone()))),
        preferences: config.clone(),
        by_owner: auth.caller.is_person(),
        drafts: state.hub.drafts_for_fork(&source.id, &auth.caller)?,
        place: Place::Switch,
    })
}
