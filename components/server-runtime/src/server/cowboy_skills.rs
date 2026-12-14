//! Live Skill configuration is always resolved from the current owner; static
//! catalog metadata carries no owner data. The same snapshot feeds routing,
//! the editor and the scoped Agent Read operations.
use super::*;
use crate::store::preferences::skills::{
    SKILLS_SCOPE, SkillsPreferences, catalog, choices, defaults,
};
use serde_json::{Value, json};

/// A caller cannot name another owner or fall back to the local namespace
/// when product authentication is enabled.
pub async fn resolve_skills_owner(
    state: &AppState,
    meta: &crate::core::SessionMeta,
) -> Result<String, &'static str> {
    let live = state
        .hub
        .session_info(&meta.id)
        .ok_or("permission_denied")?
        .meta;
    if meta.system || live.system || live.closing || live.owner_user_id != meta.owner_user_id {
        return Err("permission_denied");
    }
    let owner = owner_key(state.product_auth_enabled, meta.owner_user_id.as_deref())?;
    if owner == "local" {
        return Ok(owner.into());
    }
    active_owner(state, owner).await?;
    // Recheck the session after the awaited account read.
    if state.hub.session_info(&meta.id).is_none_or(|info| {
        info.meta.system || info.meta.closing || info.meta.owner_user_id != meta.owner_user_id
    }) {
        return Err("permission_denied");
    }
    Ok(owner.into())
}

fn owner_key(auth_enabled: bool, session_owner: Option<&str>) -> Result<&str, &'static str> {
    match session_owner {
        None | Some("local") if !auth_enabled => Ok("local"),
        None | Some("local") => Err("permission_denied"),
        Some(owner) => Ok(owner),
    }
}

/// The HTTP identity was authenticated at ingress. Recheck its active
/// account for live configuration access, too; only local mode admits local.
pub(super) async fn active_owner(state: &AppState, owner: &str) -> Result<(), &'static str> {
    if owner == "local" {
        return if state.product_auth_enabled {
            Err("permission_denied")
        } else {
            Ok(())
        };
    }
    let user = state
        .store
        .as_ref()
        .ok_or("preferences_unavailable")?
        .user_by_id(owner)
        .await
        .map_err(|_| "preferences_unavailable")?
        .ok_or("permission_denied")?;
    if user.disabled_at_ms.is_some() {
        return Err("permission_denied");
    }
    Ok(())
}

pub async fn read_owner(state: &AppState, owner: &str) -> Result<SkillsPreferences, &'static str> {
    let prefs = state
        .store
        .as_ref()
        .ok_or("preferences_unavailable")?
        .preferences(owner, SKILLS_SCOPE)
        .await
        .map_err(|_| "preferences_unavailable")?
        .ok_or("preferences_unavailable")?;
    SkillsPreferences::decode(&prefs).map_err(|_| "preferences_unavailable")
}

pub async fn read_session(
    state: &AppState,
    meta: &crate::core::SessionMeta,
) -> Result<SkillsPreferences, &'static str> {
    let owner = resolve_skills_owner(state, meta).await?;
    let prefs = read_owner(state, &owner).await?;
    // The database read may have awaited while the parent changed accounts.
    if resolve_skills_owner(state, meta).await? != owner {
        return Err("permission_denied");
    }
    Ok(prefs)
}

fn directory(prefs: &SkillsPreferences, dataset: Value) -> Value {
    json!({
        "dataset":dataset,
        "revision":prefs.revision,
        "migrated":{"review":prefs.review.is_some(),"delegation":prefs.delegation.is_some(),"perf":true,"upgrade":true},
        "routing_source":{"review":catalog::routing_source("review",prefs.review.is_some()),"perf":"skills","upgrade":"skills"},
        "skills":catalog::SKILLS.iter().map(catalog::Skill::directory_entry).collect::<Vec<_>>(),
        "configs":{"review":prefs.config("review"),"delegation":prefs.config("delegation"),"perf":prefs.config("perf"),"upgrade":prefs.config("upgrade")},
        "defaults":defaults(),
        "choices":choices(),
    })
}

pub async fn http_read(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
) -> Response {
    let owner = &auth.principal.user_id;
    let result =
        async {
            active_owner(&state, owner).await?;
            let prefs = read_owner(&state, owner).await?;
            active_owner(&state, owner).await?;
            let dataset = json!(sync_dataset::descriptor(&state.service_id, &auth.principal));
            let mut value = directory(&prefs, dataset["dataset_id"].clone());
            let agents = state
                .store
                .as_ref()
                .ok_or("preferences_unavailable")?
                .agents(owner)
                .await
                .map_err(|cause| {
                    tracing::warn!(depth = cause.chain().count(), "preferences_unavailable");
                    "preferences_unavailable"
                })?;
            for group in ["review", "delegation"] {
                let mut names: Vec<_> = agents
                    .iter()
                    .map(|(_, a)| a)
                    .filter(|a| {
                        !a.archived
                            && a.definition.skills.iter().any(|id| {
                                catalog::get(id).is_some_and(|def| def.config_group == group)
                            })
                    })
                    .map(|a| &a.name)
                    .collect();
                names.sort();
                value["affected_agents"][group] = json!(names);
                value["bound_agent_ids"][group] =
                    json!(
                        agents
                            .iter()
                            .filter(|(_, a)| !a.archived
                                && a.definition.skills.iter().any(|id| catalog::get(id)
                                    .is_some_and(|def| def.config_group == group)))
                            .map(|(id, _)| id)
                            .collect::<Vec<_>>()
                    );
            }
            active_owner(&state, owner).await?;
            Ok::<_, &'static str>(value)
        }
        .await;
    let (status, value) = match result {
        Ok(value) => (StatusCode::OK, value),
        Err(code) => (
            if code == "permission_denied" {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::SERVICE_UNAVAILABLE
            },
            json!({"error":{"code":code}}),
        ),
    };
    (status, [(header::CACHE_CONTROL, "no-store")], Json(value)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skills_local_namespace_requires_disabled_product_auth() {
        assert_eq!(owner_key(false, None), Ok("local"));
        assert_eq!(owner_key(false, Some("local")), Ok("local"));
        assert_eq!(owner_key(true, None), Err("permission_denied"));
        assert_eq!(owner_key(true, Some("local")), Err("permission_denied"));
        assert_eq!(owner_key(true, Some("owner-a")), Ok("owner-a"));
        assert_eq!(owner_key(false, Some("owner-b")), Ok("owner-b"));
    }
}
