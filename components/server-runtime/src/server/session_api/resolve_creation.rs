use super::*;

/// Applies the request's directory defaults and resolves its Provider
/// account and the runtime Machine a directory session should execute on.
#[expect(
    clippy::result_large_err,
    reason = "HTTP rejection is an owned Axum response returned directly by its handler"
)]
pub(super) async fn resolve_new_session_defaults(
    state: &Arc<AppState>,
    principal: &ProductPrincipal,
    req: &mut NewSessionRequest,
    parent_runtime: Option<&str>,
) -> Result<(crate::provider_account::ProviderAccountId, Option<String>), Response> {
    if let Err(error) = session_context::validate_sources(state, principal, &req.context_sources) {
        return Err((StatusCode::BAD_REQUEST, error).into_response());
    }
    use crate::session_folders::defaults::DefaultKey;
    let defaults = match folder_defaults::resolve(state, principal, req.folder_id.as_deref()) {
        Ok(value) => value,
        Err(error) => return Err((StatusCode::BAD_REQUEST, error).into_response()),
    };
    let provider_overridden = !req.provider.is_empty();
    if req.provider.is_empty() {
        req.provider = folder_defaults::value(&defaults, DefaultKey::Provider)
            .unwrap_or_else(|| "claude-code".into());
    }
    let provider_account_id = match provider_accounts::resolve_for_create(
        &state.accounts,
        &principal.user_id,
        &req.provider,
        req.provider_account_id.as_ref(),
    )
    .await
    {
        Ok(id) => id,
        Err(code) => {
            return Err((
                StatusCode::CONFLICT,
                Json(serde_json::json!({"error":{"code":code}})),
            )
                .into_response());
        }
    };
    if req.machine_id == "local" {
        req.machine_id = folder_defaults::value(&defaults, DefaultKey::Machine)
            .unwrap_or(std::mem::take(&mut req.machine_id));
    }
    if req.cwd.is_none() {
        req.cwd = folder_defaults::value(&defaults, DefaultKey::Project);
    }
    if req.folder_id.is_some() && (req.machine_id == "local" || req.cwd.is_none()) {
        if req.cwd.is_none() && defaults.values.get(&DefaultKey::Project) == Some(&None) {
            return Err((
                StatusCode::BAD_REQUEST,
                "This directory has no project binding; select a project explicitly",
            )
                .into_response());
        }
        match folder_defaults::default_workspace(
            state,
            (req.machine_id != "local").then_some(req.machine_id.as_str()),
            req.cwd.as_deref(),
        )
        .await
        {
            Ok((machine, project)) => {
                req.machine_id = machine;
                req.cwd = Some(project);
            }
            Err(error) => return Err((StatusCode::BAD_REQUEST, error).into_response()),
        }
    }
    if req.preset.is_none() && req.binding.is_none() {
        req.preset =
            folder_defaults::inherited_preset(&req.provider, &defaults, provider_overridden);
    }
    let runtime = creation_defaults::runtime(state, req, &defaults, parent_runtime).await;
    Ok((provider_account_id, runtime))
}
