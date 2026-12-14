//! Registry metadata is owner-scoped. A revision alone authorizes no execution.
use super::*;
use crate::store::policy_profiles::registry::Resource;
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    definition: Resource,
    expected: Option<Head>,
    #[serde(default)]
    archive: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Head {
    id: String,
    revision: i64,
}

pub async fn cards(State(state): Server, Extension(auth): Auth) -> Response {
    if auth.principal.role != crate::admin::AdminRole::Owner {
        return StatusCode::FORBIDDEN.into_response();
    }
    response(async{
  let owner=&auth.principal.user_id;
  let db=store(&state)?;
  let mut bindings=BTreeMap::new();
  for (id,a) in db.agents(owner).await?{
    if a.archived {continue;}
    let rows=db.agent_resources(owner,&id,a.current_revision).await?;
    bindings.insert(id,json!({"revision":a.current_revision,"resources":rows.into_iter().map(|b|b.selection).collect::<Vec<_>>()}));
  }
  Ok(json!({"resources":db.resource_heads(owner).await?,"bindings":bindings}))
 }.await)
}
pub async fn append(
    State(state): Server,
    Extension(auth): Auth,
    Json(edit): Json<Edit>,
) -> Response {
    if auth.principal.role != crate::admin::AdminRole::Owner {
        return StatusCode::FORBIDDEN.into_response();
    }
    response(
        async {
            match &edit.definition {
                Resource::Skill(s) => {
                    ensure!(
                        crate::store::preferences::skills::catalog::by_id(&s.catalog_id).is_some(),
                        "unknown_skill"
                    );
                }
                Resource::Mcp(_) => {}
                _ => anyhow::bail!("unsupported_resource"),
            }
            let head = edit.expected.as_ref().map(|h| (h.id.as_str(), h.revision));
            let (id, revision) = store(&state)?
                .append_resource_revision(
                    &auth.principal.user_id,
                    &edit.definition,
                    head,
                    edit.archive,
                )
                .await?;
            Ok(json!({"id":id,"revision":revision}))
        }
        .await,
    )
}

pub async fn skills(
    state: &AppState,
    owner: &str,
    meta: &crate::core::SessionMeta,
) -> Result<Option<BTreeMap<String, Value>>, String> {
    let Some(db) = &state.store else {
        return Ok(None);
    };
    let Some(snapshot) = db
        .frozen_policy(&meta.id)
        .await
        .map_err(refusal("invalid_policy"))?
    else {
        return Ok(None);
    };
    let scope = snapshot.scope();
    if scope.owner != owner {
        return Err("permission_denied".into());
    }
    let current = Box::pin(policy::current(state, &meta.id))
        .await
        .map_err(refusal("invalid_policy"))?
        .ok_or("missing_policy")?;
    let mut pins = BTreeMap::new();
    for row in db
        .agent_resources(owner, &scope.agent, scope.revision)
        .await
        .map_err(refusal("invalid_policy"))?
    {
        if let Resource::Skill(skill) = row.definition {
            if !snapshot.has_pin(&row.selection.id, row.selection.revision)
                || !skill
                    .requires
                    .is_subset(&current.tools.clone().unwrap_or_default())
            {
                return Err("invalid_skill".into());
            }
            pins.insert(skill.catalog_id,json!({"id":row.selection.id,"revision":row.selection.revision,"summary":skill.summary,"triggers":skill.triggers}));
        }
    }
    if pins.len() != snapshot.skill_count() {
        return Err("missing_skill".into());
    }
    Ok(Some(pins))
}

pub(in crate::server) async fn preview(
    state: &AppState,
    owner: &str,
    id: &str,
    a: &Agent,
) -> Result<u32> {
    let d = &a.definition;
    let provider = catalog::provider(&state.accounts, &d.backend_id)?;
    let db = store(state)?;
    let profiles = db.pinned_profiles(owner, id, a.current_revision).await?;
    let bounds = policy::compatible_profile(&profiles, d)?;
    let global = db
        .global_floor(
            owner,
            &provider,
            policy::tool_policy(&agent_tools::agent_defaults(state, &provider).0),
        )
        .await?;
    use crate::store::policy_profiles::{EffectivePolicy, Floor, Input};
    let mut inputs = profiles;
    inputs.extend([
        global,
        Floor {
            kind: Input::Agent,
            id: id.to_owned(),
            revision: a.current_revision.try_into()?,
            policy: bounds,
        },
    ]);
    EffectivePolicy::preview_concurrency(&inputs)
        .map_err(|reason| anyhow::anyhow!("invalid_preview: {reason:?}"))
}
