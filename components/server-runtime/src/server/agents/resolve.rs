use super::*;
use crate::provider_account::ProviderAccountId;
use serde_json::Value;

#[derive(Debug, Clone)]
pub struct Binding {
    pub alias: Option<String>,
    pub route: Option<Value>,
    pub id: String,
    pub revision: i64,
    pub provider: String,
    pub account: ProviderAccountId,
    pub preset: Option<String>,
    pub pin: Option<String>,
}

fn effort_rank(s: &str) -> Option<usize> {
    [
        "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
    ]
    .iter()
    .position(|v| *v == s)
}

pub(super) fn narrow(
    state: &AppState,
    d: &AgentRevision,
    o: &Value,
    person: bool,
) -> Result<Option<String>, &'static str> {
    if o.is_null() || o == &json!({}) {
        return Ok(catalog::preset(d).map(str::to_owned));
    }
    let map = o.as_object().ok_or("invalid_override")?;
    if map
        .iter()
        .any(|(k, v)| !matches!(k.as_str(), "model" | "effort") || !v.is_string())
    {
        return Err("invalid_override");
    }
    let model = map.get("model").unwrap_or(&d.model);
    // A model-only preset (e.g. Antigravity orchestrator) has no effort.
    // Clear the previous effort only when the catalog declares exactly that pair.
    let effort = if person
        && model != &d.model
        && !map.contains_key("effort")
        && catalog::provider(&state.accounts, &d.backend_id)
            .and_then(|p| catalog::manifest(state, &p))
            .is_ok_and(|m| {
                m.configuration
                    .presets
                    .iter()
                    .any(|p| catalog::pair(p) == (model.clone(), Value::Null))
            }) {
        &Value::Null
    } else {
        map.get("effort").unwrap_or(&d.effort)
    };
    if model == &d.model && effort == &d.effort {
        return Ok(catalog::preset(d).map(str::to_owned));
    }
    if person {
        if d.override_policy.get("allow_session_override") != Some(&Value::Bool(true)) {
            return Err("override_denied");
        }
    } else if model != &d.model
        || !effort
            .as_str()
            .and_then(effort_rank)
            .zip(d.effort.as_str().and_then(effort_rank))
            .is_some_and(|(new, old)| new <= old)
    {
        return Err("override_denied");
    }
    let fields = Fields {
        name: String::new(),
        runtime: d.runtime.clone(),
        backend: d.backend_id.clone(),
        account_id: d.account_id.clone(),
        model: model.clone(),
        effort: effort.clone(),
        allow_session_override: false,
    };
    let resolved =
        catalog::definition(state, &fields, None).map_err(refusal("invalid_override"))?;
    Ok(catalog::preset(&resolved).map(str::to_owned))
}

pub async fn resolve(
    state: &AppState,
    owner: &str,
    id: &str,
    overrides: &Value,
    person: bool,
) -> Result<Binding, &'static str> {
    let db = state.store.as_ref().ok_or("unavailable")?;
    let (key, mut a) = match db.agent(owner, id).await.map_err(refusal("unavailable"))? {
        Some(a) => (id.to_owned(), a),
        None => {
            let mut found = db
                .agents(owner)
                .await
                .map_err(refusal("unavailable"))?
                .into_iter()
                .filter(|(_, a)| a.name == id || a.slug.as_deref() == Some(id));
            let row = found.next().ok_or("agent_not_found")?;
            if found.next().is_some() {
                return Err("ambiguous_legacy_target");
            }
            row
        }
    };
    let mut alias = None;
    let mut selected = key;
    if let Some(target) = a.alias_of.clone() {
        let live = db
            .agent(owner, &target)
            .await
            .map_err(refusal("unavailable"))?
            .filter(|v| !v.archived && v.alias_of.is_none())
            .ok_or("agent_not_found")?;
        if !a.archived
            || a.definition.backend_id != live.definition.backend_id
            || a.definition.account_id != live.definition.account_id
        {
            return Err("agent_conflict");
        }
        catalog::admit(&state.accounts, owner, &live.definition).await?;
        let prior = a.definition;
        a = live;
        a.definition.model = prior.model;
        a.definition.effort = prior.effort;
        a.definition.override_policy.remove("preset");
        if let Some(preset) = prior.override_policy.get("preset") {
            a.definition
                .override_policy
                .insert("preset".into(), preset.clone());
        }
        alias = Some(selected);
        selected = target;
    }
    if a.archived {
        return Err("agent_not_found");
    }
    let id = selected.as_str();
    let provider = catalog::admit(&state.accounts, owner, &a.definition).await?;
    if person
        && a.current_revision == 1
        && !a
            .definition
            .override_policy
            .contains_key("allow_session_override")
        && overrides.as_object().is_some_and(|map| !map.is_empty())
    {
        let d = &a.definition;
        let key = json!([provider, d.account_id, catalog::preset(d)]).to_string();
        if db
            .generated_agent_id(owner, &key)
            .await
            .map_err(refusal("unavailable"))?
            .as_deref()
            == Some(id)
        {
            defaults::interactive(&mut a);
        }
    }
    let d = &a.definition;
    let pin = state
        .supervisor
        .single_allowed_runtime_machine(&provider)
        .map(str::to_owned);
    let account = d.account_id.parse()?;
    Ok(Binding {
        route: None,
        alias,
        id: id.into(),
        revision: a.current_revision,
        provider,
        account,
        preset: narrow(state, d, overrides, person)?,
        pin,
    })
}

pub async fn legacy(
    state: &AppState,
    owner: &str,
    provider: &str,
    account: Option<&str>,
    preset: Option<&str>,
) -> Result<Binding, &'static str> {
    let db = state.store.as_ref().ok_or("unavailable")?;
    if account.is_none() && preset.is_none() && legacy_backend(provider).is_none() {
        return resolve(state, owner, provider, &Value::Null, false).await;
    }
    let explicit = account.map(str::parse).transpose()?;
    let account =
        provider_accounts::resolve_for_create(&state.accounts, owner, provider, explicit.as_ref())
            .await?;
    let backend = legacy_backend(provider).ok_or("agent_not_found")?;
    let preset = preset.map(|p| {
        if p.starts_with(&format!("{provider}/")) {
            p.to_owned()
        } else {
            format!("{provider}/{p}")
        }
    });
    let mut found = db
        .agents(owner)
        .await
        .map_err(refusal("unavailable"))?
        .into_iter()
        .filter(|(_, a)| {
            (!a.archived || a.alias_of.is_some())
                && a.definition.backend_id == backend
                && a.definition.account_id == account.as_str()
                && catalog::preset(&a.definition) == preset.as_deref()
        });
    let (id, a) = found.next().ok_or("agent_not_found")?;
    if found.next().is_some() {
        return Err("ambiguous_legacy_target");
    }
    let binding = resolve(state, owner, &id, &Value::Null, false).await?;
    if a.alias_of.is_none() && binding.revision != a.current_revision {
        return Err("agent_conflict");
    }
    Ok(binding)
}

pub(in crate::server) async fn prepare_session(
    state: &AppState,
    auth: &AuthenticatedProductRequest,
    req: &mut NewSessionRequest,
) -> Result<(), &'static str> {
    if req.agent_id.is_none()
        && req.provider.is_empty()
        && req.preset.is_none()
        && req.provider_account_id.is_none()
        && req.folder_id.is_some()
    {
        let defaults = folder_defaults::resolve(state, &auth.principal, req.folder_id.as_deref())
            .map_err(refusal("invalid_folder"))?;
        req.agent_id = folder_defaults::value(
            &defaults,
            crate::session_folders::defaults::DefaultKey::DefaultAgentId,
        );
    }
    let Some(id) = &req.agent_id else {
        return Ok(());
    };
    let b = if let Some(binding) = routes::selected() {
        if binding.id != *id || req.agent_revision != Some(binding.revision) {
            return Err("agent_conflict");
        }
        let d = store(state)
            .map_err(refusal("unavailable"))?
            .agent_revision(&auth.principal.user_id, id, binding.revision)
            .await
            .map_err(refusal("unavailable"))?
            .ok_or("agent_not_found")?;
        if catalog::admit(&state.accounts, &auth.principal.user_id, &d).await? != binding.provider
            || d.account_id != binding.account.as_str()
        {
            return Err("agent_conflict");
        }
        binding
    } else {
        resolve(
            state,
            &auth.principal.user_id,
            id,
            &req.overrides,
            auth.is_person(),
        )
        .await?
    };
    if (req.agent_revision.is_some() && b.alias.is_some())
        || (!req.provider.is_empty() && req.provider != b.provider)
        || req
            .provider_account_id
            .as_ref()
            .is_some_and(|a| a != &b.account)
        || (req.preset.is_some() && req.preset != b.preset)
        || req
            .agent_revision
            .is_some_and(|r| b.alias.is_some() || r != b.revision)
    {
        return Err("agent_conflict");
    }
    if let Some(pin) = &b.pin {
        if req.runtime_machine_id.as_ref().is_some_and(|v| v != pin) {
            return Err("runtime_policy");
        }
        req.runtime_machine_id = Some(pin.clone());
    }
    if req
        .runtime_machine_id
        .as_deref()
        .is_some_and(|m| !state.supervisor.runtime_allowed(&b.provider, m))
    {
        return Err("runtime_policy");
    }
    req.provider = b.provider.clone();
    req.provider_account_id = Some(b.account.clone());
    req.preset = b.preset.clone();
    req.binding = Some(b);
    Ok(())
}

pub(in crate::server) async fn persist(
    state: &AppState,
    owner: &str,
    session: &str,
    binding: Option<&Binding>,
) -> Result<(), String> {
    let Some(b) = binding else { return Ok(()) };
    let db = state.store.as_ref().ok_or("unavailable")?;
    if state.hub.has_store_writer() {
        let barrier = state
            .hub
            .session_store_barrier(session)
            .ok_or("unavailable")?;
        if !matches!(
            tokio::time::timeout(std::time::Duration::from_secs(5), barrier).await,
            Ok(Ok(Ok(true)))
        ) {
            return Err("session_write_failed".into());
        }
    }
    db.bind_session_agent(owner, session, &b.id, b.revision, &b.provider)
        .await
        .map_err(|e| e.to_string())
}

impl Binding {
    pub fn staged(&self, overrides: Value) -> crate::session_context::StagedAgent {
        crate::session_context::StagedAgent {
            id: self.id.clone(),
            revision: self.revision,
            overrides,
            preset: self.preset.clone(),
        }
    }
}

pub(in crate::server) async fn stage_target(
    state: &AppState,
    auth: &AuthenticatedProductRequest,
    target: Option<Value>,
) -> Result<
    (
        Option<crate::session_context::NextAgent>,
        Option<crate::session_context::StagedAgent>,
    ),
    String,
> {
    let Some(mut v) = target else {
        return Ok((None, None));
    };
    let fields = v.as_object_mut().ok_or("invalid_target")?;
    let mut staged = None;
    if let Some(id) = fields.remove("agent_id") {
        let overrides = fields.remove("overrides").unwrap_or_default();
        let b = resolve(
            state,
            &auth.principal.user_id,
            id.as_str().ok_or("invalid_agent")?,
            &overrides,
            auth.is_person(),
        )
        .await
        .map_err(str::to_owned)?;
        if fields.get("config").is_some_and(|c| c != &json!({})) {
            return Err("invalid_override".into());
        }
        if fields
            .remove("agent_revision")
            .is_some_and(|r| b.alias.is_some() || r != b.revision)
        {
            return Err("agent_conflict".into());
        }
        if let Some(pin) = &b.pin
            && fields
                .get("runtime_machine_id")
                .is_some_and(|v| !v.is_null() && v != pin)
        {
            return Err("runtime_policy".into());
        }
        if fields
            .get("runtime_machine_id")
            .and_then(Value::as_str)
            .is_some_and(|m| !state.supervisor.runtime_allowed(&b.provider, m))
        {
            return Err("runtime_policy".into());
        }
        staged = Some(b.staged(overrides));
        fields.insert("provider".into(), json!(b.provider));
        fields.insert("provider_account_id".into(), json!(b.account));
        fields.insert("preset".into(), json!(b.preset));
        if let Some(pin) = b.pin {
            fields.insert("runtime_machine_id".into(), json!(pin));
        }
    }
    Ok((
        Some(serde_json::from_value(v).map_err(|e| e.to_string())?),
        staged,
    ))
}
