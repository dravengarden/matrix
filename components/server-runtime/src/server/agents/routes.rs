//! Role intent is evaluated in the caller's managed-call context, never at recovery.
use super::*;
use crate::core::SessionMeta;
use crate::managed_calls::service::Ledger;

fn role(id: &str) -> Result<&'static str, &'static str> {
    match id {
        "@reviewer" => Ok("reviewer"),
        "@triage" => Ok("analyst"),
        "@coder" => Ok("implementer"),
        _ => Err("route_not_found"),
    }
}

pub async fn select(
    state: &AppState,
    meta: &SessionMeta,
    owner: &str,
    id: &str,
    overrides: &Value,
    args: &Value,
) -> Result<Binding, &'static str> {
    let role = role(id)?;
    if crate::server::model_catalog::topic_help(&format!("models.agents.{role}")).is_none() {
        return Err("role_card_unavailable");
    }
    let db = state.store.as_ref().ok_or("unavailable")?;
    let route = db
        .agent_route(owner, &id[1..])
        .await
        .map_err(refusal("invalid_route"))?
        .ok_or("route_not_found")?;
    if route.role != role
        || route.agent_ids.len() > 16
        || !matches!(route.class.as_str(), "routine" | "elevated" | "critical")
    {
        return Err("invalid_route");
    }
    if !overrides.is_null()
        && !overrides.as_object().is_some_and(|m| {
            m.iter()
                .all(|(k, v)| matches!(k.as_str(), "model" | "effort") && v.is_string())
        })
    {
        return Err("invalid_override");
    }
    if args.get("role").is_some_and(|v| v != role) {
        return Err("invalid_route");
    }
    let workspace = workspace_defaults(state, meta, owner, args)?;
    let intent = intent(role, &route.class, args);
    let ledger =
        Ledger::for_parent(db.clone(), &state.service_id, meta).map_err(refusal("unavailable"))?;
    let mut choices = vec![];
    for (order, key) in route.agent_ids.iter().enumerate() {
        let pin = route.pins.as_ref().and_then(|p| p.get(key).copied());
        let Some(a) = db
            .agent_at_revision(owner, key, pin)
            .await
            .map_err(refusal("invalid_route"))?
        else {
            continue;
        };
        let Some(mut b) = candidate(state, owner, role, key, &a).await else {
            continue;
        };
        let d = &a.definition;
        let batch = calls::TARGET
            .scope(
                b.clone(),
                managed_calls::resolve_route_models(
                    state,
                    meta,
                    &ledger,
                    json!({"intents":[intent]}),
                    Some((&b.provider, overrides)),
                ),
            )
            .await
            .map_err(refusal("route_resolution_failed"))?;
        let resolution = &batch["resolutions"][0];
        if route.class == "critical" && resolution["class"] != "critical"
            || route.class == "elevated" && resolution["class"] == "routine"
        {
            continue;
        }
        let Some(rows) = resolution["eligible_bindings"].as_array() else {
            continue;
        };
        if rows.is_empty() {
            continue;
        }
        let presets: Vec<ConfigurationPreset> =
            serde_json::from_value(resolution["runtime_presets"].clone())
                .map_err(refusal("provider_unavailable"))?;
        if let Some((row, preset)) = select_pair(
            &route,
            d,
            overrides,
            &workspace,
            &b.provider,
            &presets,
            rows,
        ) {
            let (model, effort) = catalog::pair(preset);
            b.pair = Some((model.clone(), effort.clone()));
            b.preset = Some(format!("{}/{}", b.provider, preset.id));
            b.route = Some(
                json!({"generation":row["generation"],"model":model,"effort":effort,"id":id,"revision":route.revision,"agent_id":key,"agent_revision":a.current_revision,"why":resolution["why"],"chosen":{"provider_rank":row["index"],"route_rank":order,"priority":row["priority"]},"role":role,"class":resolution["class"],"preset":b.preset}),
            );
            choices.push((rank(row, order).ok_or("invalid_route")?, b));
        }
    }
    if db
        .route_revision(owner, &id[1..])
        .await
        .map_err(refusal("agent_conflict"))?
        != route.revision
    {
        return Err("agent_conflict");
    }
    choices
        .into_iter()
        .min_by_key(|(k, _)| *k)
        .map(|(_, b)| b)
        .ok_or(if overrides.as_object().is_some_and(|m| !m.is_empty()) {
            "override_denied"
        } else {
            "route_exhausted"
        })
}

pub(in crate::server) fn admits_call(
    state: &AppState,
    b: &Binding,
    target: &agent_tools::CallTarget,
    generation: Option<&(String, String)>,
) -> bool {
    target.agent == b.provider
        && target.recorded_preset().as_deref()
            == b.preset
                .as_deref()
                .and_then(|p| p.split_once('/').map(|v| v.1))
        && (b.route.is_none()
            || admits_generation(
                b,
                generation.map(|g| g.1.as_str()),
                &agent_tools::presets_on(
                    state,
                    &b.provider,
                    generation.map(|g| (g.0.as_str(), g.1.as_str())),
                ),
            ))
}

pub(in crate::server) fn admits_generation(
    b: &Binding,
    digest: Option<&str>,
    presets: &Value,
) -> bool {
    let Some(pair) = &b.pair else {
        return b.route.is_none();
    };
    b.route
        .as_ref()
        .is_none_or(|r| r["generation"] == json!(digest))
        && presets.as_array().is_some_and(|ps| {
            ps.iter().any(|v| {
                let Ok(p) = serde_json::from_value::<ConfigurationPreset>(v.clone()) else {
                    return false;
                };
                b.preset.as_deref() == Some(format!("{}/{}", b.provider, p.id).as_str())
                    && &catalog::pair(&p) == pair
            })
        })
}

fn rank(row: &Value, order: usize) -> Option<(u64, u64, usize)> {
    Some((row["priority"].as_u64()?, row["index"].as_u64()?, order))
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Edit {
    #[serde(skip_serializing)]
    step_up: preferences::step_up::StepUp,
    expected_revision: i64,
    class: String,
    agent_ids: Vec<String>,
    pins: Option<BTreeMap<String, i64>>,
    overlay: Option<crate::store::reader_floor::RouteOverlay>,
}
pub(super) async fn save(
    State(s): Server,
    Extension(a): Auth,
    Path(id): Path<String>,
    Extension(challenges): Extension<Arc<preferences::Challenges>>,
    peer: Option<Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
    Json(change): Json<Edit>,
) -> Response {
    let digest = crate::managed_calls::canonical_digest(&json!(["route", id, change]));
    let approval = match replace::approval(
        &s,
        &a,
        &challenges,
        peer,
        &digest,
        &change.step_up,
        preferences::step_up::V4Operation::AgentPatch { agent: &id },
    )
    .await
    {
        Ok(r) => r,
        Err(response) => return *response,
    };
    response(
        crate::store::portolan::authorization::authorized(approval, async {
            let role = role(&id).map_err(anyhow::Error::msg)?;
            let route = crate::store::reader_floor::Route {
                role: role.into(),
                class: change.class,
                revision: change.expected_revision,
                agent_ids: change.agent_ids,
                pins: change.pins,
                overlay: change.overlay,
            };
            let next = store(&s)?
                .save_agent_route(&a.principal.user_id, &id[1..], &route)
                .await?;
            Ok(json!({"id":id,"revision":next}))
        })
        .await,
    )
}
fn intent(role: &str, class: &str, args: &Value) -> Value {
    let mut intent = json!({"role":role});
    for field in [
        "risk",
        "category",
        "reason",
        "root",
        "workspace",
        "escalated_from",
        "escalation_trigger",
        "paths",
        "traits",
        "complexity",
    ] {
        if let Some(value) = args.get(field) {
            intent[field] = value.clone();
        }
    }
    // Delegation accepts a branch/commit object. The resolver takes the ref.
    let base = &args["base"];
    if let Some(base) = base
        .as_str()
        .or_else(|| base["branch"].as_str())
        .or_else(|| base["commit"].as_str())
    {
        intent["base"] = json!(base);
    }
    if let Some(files) = args["files"].as_array() {
        let mut paths = intent["paths"].as_array().cloned().unwrap_or_default();
        paths.extend_from_slice(files);
        intent["paths"] = json!(paths);
    }
    if intent["risk"].is_null() && class != "critical" {
        intent["risk"] = json!(class);
    }
    intent
}
use crate::session_folders::{FolderActor, defaults::ResolvedDefaults};

fn workspace_defaults(
    state: &AppState,
    meta: &SessionMeta,
    owner: &str,
    args: &Value,
) -> Result<ResolvedDefaults, &'static str> {
    let folder = args
        .get("folder_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| state.hub.session_folder_placement(&meta.id));
    let Some(folder) = folder else {
        return Ok(ResolvedDefaults::default());
    };
    let actor = FolderActor {
        user_id: Some(owner.to_owned()),
        sees_all: false,
    };
    state
        .hub
        .folder_defaults(&actor, &folder)
        .map_err(refusal("invalid_folder"))
}

fn inherit(
    explicit: &Value,
    tier: &Value,
    workspace: &Value,
    agent: &Value,
    backend: &Value,
) -> Value {
    [explicit, tier, workspace, agent, backend]
        .into_iter()
        .find(|v| !v.is_null())
        .cloned()
        .unwrap_or_default()
}

/// Every final pair must itself be in the resolver's eligible tier. A partial
/// preset cannot pull an excluded model back in via a lower-priority default.
fn select_pair<'a>(
    route: &crate::store::reader_floor::Route,
    d: &AgentRevision,
    overrides: &Value,
    workspace: &ResolvedDefaults,
    provider: &str,
    presets: &'a [ConfigurationPreset],
    rows: &'a [Value],
) -> Option<(&'a Value, &'a ConfigurationPreset)> {
    let inherited = folder_defaults::inherited_preset(provider, workspace, true);
    let workspace = presets
        .iter()
        .find(|p| inherited.as_deref() == Some(format!("{provider}/{}", p.id).as_str()))
        .map(catalog::pair)
        .unwrap_or_default();
    let backend = presets
        .iter()
        .find(|p| p.is_default)
        .map(catalog::pair)
        .unwrap_or_default();
    let approved: Vec<_> = rows
        .iter()
        .filter(|row| row["provider"] == provider)
        .filter_map(|row| Some((row, presets.iter().find(|p| row["preset"] == p.id)?)))
        .collect();
    let mut tiers = approved
        .iter()
        .filter(|(row, _)| row["explicit_only"] != true)
        .map(|(_, p)| catalog::pair(p))
        .collect::<Vec<_>>();
    if tiers.is_empty() {
        tiers.push(Default::default())
    }
    for (model, effort) in tiers {
        let pair = (
            inherit(
                &overrides["model"],
                &model,
                &workspace.0,
                &d.model,
                &backend.0,
            ),
            inherit(
                &overrides["effort"],
                &effort,
                &workspace.1,
                &d.effort,
                &backend.1,
            ),
        );
        if let Some(found) = approved
            .iter()
            .find(|(_, p)| catalog::pair(p) == pair && eligible(route, d, p, overrides))
        {
            return Some(*found);
        }
    }
    None
}

fn eligible(
    route: &crate::store::reader_floor::Route,
    d: &AgentRevision,
    preset: &ConfigurationPreset,
    overrides: &Value,
) -> bool {
    if overrides.as_object().is_some_and(|m| !m.is_empty())
        && d.override_policy.get("allow_session_override") != Some(&Value::Bool(true))
    {
        return false;
    }
    let (model, effort) = catalog::pair(preset);
    if route
        .overlay
        .as_ref()
        .is_some_and(|o| !o.allowed_models.iter().any(|m| model == *m))
    {
        return false;
    }
    if overrides.get("model").is_some_and(|v| v != &model)
        || overrides.get("effort").is_some_and(|v| v != &effort)
    {
        return false;
    }
    let changed =
        (!d.model.is_null() && d.model != model) || (!d.effort.is_null() && d.effort != effort);
    !(changed && d.override_policy.get("allow_session_override") != Some(&Value::Bool(true)))
}

// Internal transport only. A JSON caller cannot manufacture a pre-admitted pin.
tokio::task_local! {static SELECTED:Binding;}
pub async fn with_selection<T>(binding: Option<&Binding>, work: impl Future<Output = T>) -> T {
    if let Some(b) = binding.filter(|b| b.alias.is_none()) {
        SELECTED.scope(b.clone(), work).await
    } else {
        work.await
    }
}
pub(super) fn selected() -> Option<Binding> {
    SELECTED.try_with(Clone::clone).ok()
}

async fn candidate(
    state: &AppState,
    owner: &str,
    role: &str,
    key: &str,
    a: &Agent,
) -> Option<Binding> {
    let d = &a.definition;
    if a.archived
        || a.alias_of.is_some()
        || (!d.roles.is_empty() && !d.roles.iter().any(|s| s == role))
    {
        return None;
    }
    let Ok(provider) = catalog::admit(&state.accounts, owner, d).await else {
        return None;
    };
    let account = d.account_id.parse().ok()?;
    if agent_initiated_allowed(
        &state.accounts,
        owner,
        &provider,
        &account,
        CallerKind::AgentInitiated,
    )
    .await
    .is_err()
    {
        return None;
    }
    Some(Binding {
        pair: None,
        id: key.to_owned(),
        revision: a.current_revision,
        account,
        preset: None,
        alias: None,
        route: None,
        pin: state
            .supervisor
            .single_allowed_runtime_machine(&provider)
            .map(str::to_owned),
        provider,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::capability_exposure::test_support::OWNER_ID;
    use crate::store::reader_floor::{Route, RouteOverlay};

    #[test]
    fn resolver_order_precedes_route_order_and_malformed_rows_fail_closed() {
        let first = json!({"priority":0,"index":0,"provider":"claude-code"});
        let second = json!({"priority":0,"index":1,"provider":"codex"});
        let third = json!({"priority":1,"index":0,"provider":"antigravity"});
        let ranked = [(&second, 0), (&first, 1), (&first, 2), (&third, 3)];
        let winner = |rows: &[(&Value, usize)]| {
            rows.iter()
                .filter_map(|(row, i)| rank(row, *i))
                .min()
                .map(|key| key.2)
        };
        assert_eq!(winner(&ranked[..1]), Some(0));
        assert_eq!(winner(&ranked), Some(1));
        assert_eq!(winner(&[(&second, 0), (&third, 3)]), Some(0));
        assert_eq!(winner(&[(&json!({}), 0)]), None);
        assert_eq!(winner(&[]), None);
    }

    #[test]
    fn fields_inherit_independently_and_delegation_base_is_a_ref() {
        let mut fields = [
            json!("explicit"),
            json!("tier"),
            json!("workspace"),
            json!("agent"),
            json!("backend"),
        ];
        for index in 0..5 {
            assert_eq!(
                inherit(&fields[0], &fields[1], &fields[2], &fields[3], &fields[4]),
                fields[index]
            );
            fields[index] = Value::Null;
        }
        assert_eq!(
            intent("implementer", "routine", &json!({"base":{"branch":"main"}}))["base"],
            "main"
        );
    }

    #[tokio::test]
    async fn intent_requires_a_card_and_intersects_overrides_with_the_overlay() -> Result<()> {
        for (selector, card) in [
            ("@triage", "analyst"),
            ("@coder", "implementer"),
            ("@reviewer", "reviewer"),
        ] {
            assert_eq!(role(selector), Ok(card));
            assert!(
                crate::server::model_catalog::topic_help(&format!("models.agents.{card}"))
                    .is_some()
            );
        }
        assert!(role("@unknown").is_err());
        let fixture = peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let (id, _) = super::super::tests::seed(state, "codex").await?;
        let mut d = store(state)?
            .agent(OWNER_ID, &id)
            .await?
            .unwrap()
            .definition;
        let mut r = Route {
            role: "analyst".into(),
            class: "routine".into(),
            agent_ids: vec![id],
            pins: None,
            revision: 1,
            overlay: None,
        };
        let preset = catalog::manifest(state, "codex")?
            .configuration
            .presets
            .into_iter()
            .find(|p| p.is_default)
            .unwrap();
        let (model, effort) = catalog::pair(&preset);
        let request = json!({"model":model,"effort":effort});
        assert!(eligible(&r, &d, &preset, &request));
        let m = catalog::manifest(state, "codex")?;
        let rows = [
            json!({"provider":"claude-code","preset":preset.id}),
            json!({"provider":"codex","preset":preset.id}),
        ];
        let select = |route: &Route, overrides: &Value, approved: &[Value]| {
            select_pair(
                route,
                &d,
                overrides,
                &ResolvedDefaults::default(),
                &m.id,
                &m.configuration.presets,
                approved,
            )
            .map(|(_, p)| p.id.clone())
        };
        assert_eq!(select(&r, &Value::Null, &rows), Some(preset.id.clone()));
        assert_eq!(select(&r, &request, &rows[1..]), Some(preset.id.clone()));
        assert_eq!(select(&r, &request, &rows[..1]), None);
        assert_eq!(select(&r, &json!({"effort":"forbidden"}), &rows), None);
        r.overlay = Some(RouteOverlay {
            version: 1,
            allowed_models: vec!["other".into()],
        });
        assert!(!eligible(&r, &d, &preset, &request));
        assert_eq!(select(&r, &Value::Null, &rows), None);
        let mut retained = preset.clone();
        retained.values.insert("model".into(), "other".into());
        assert_eq!(
            select_pair(
                &r,
                &d,
                &Value::Null,
                &ResolvedDefaults::default(),
                "codex",
                std::slice::from_ref(&retained),
                &rows
            )
            .unwrap()
            .1,
            &retained
        );
        let mut binding = resolve(state, OWNER_ID, &r.agent_ids[0], &Value::Null, false)
            .await
            .unwrap();
        binding.pair = Some(catalog::pair(&retained));
        binding.preset = Some(format!("codex/{}", preset.id));
        binding.route = Some(json!({"generation":"old","model":"other","effort":effort}));
        assert!(admits_generation(&binding, Some("old"), &json!([retained])));
        assert!(!admits_generation(&binding, Some("old"), &json!([preset])));
        assert!(!admits_generation(
            &binding,
            Some("new"),
            &json!([retained])
        ));
        r.overlay = None;
        d.override_policy.clear();
        assert!(!eligible(&r, &d, &preset, &request));
        Ok(())
    }
}
