use super::*;
pub(super) use provider_accounts::metadata::{account_manifest, method, pinned_subscription};

pub(super) fn manifest(state: &AppState, provider: &str) -> Result<ProviderManifest> {
    account_manifest(&state.accounts, provider)
}

pub(super) fn provider(state: &AccountsState, backend: &str) -> Result<String> {
    state
        .provider_catalog
        .entries()
        .into_iter()
        .map(|e| e.provider_id)
        .find(|p| legacy_backend(p) == Some(backend))
        .context("unknown_backend")
}

pub(super) fn pair(p: &ConfigurationPreset) -> (Value, Value) {
    (
        json!(p.values.get("model")),
        json!(
            ["reasoning_effort", "effort", "thought_level"]
                .iter()
                .find_map(|k| p.values.get(*k))
        ),
    )
}

pub(super) fn preset(d: &AgentRevision) -> Option<&str> {
    d.override_policy.get("preset").and_then(Value::as_str)
}

pub(super) fn definition(
    state: &AppState,
    f: &Fields,
    original: Option<&str>,
) -> Result<AgentRevision> {
    account_definition(&state.accounts, f, original)
}

pub(super) fn account_definition(
    state: &AccountsState,
    f: &Fields,
    original: Option<&str>,
) -> Result<AgentRevision> {
    let provider = provider(state, &f.backend)?;
    ensure!(
        f.backend
            .split_once('.')
            .is_some_and(|(runtime, _)| runtime == f.runtime),
        "runtime_mismatch"
    );
    let m = account_manifest(state, &provider)?;
    let mut policy = serde_json::Map::new();
    if original.is_some() || !f.model.is_null() || !f.effort.is_null() {
        let mut matches = m.configuration.presets.iter().filter(|p| {
            let (model, effort) = pair(p);
            model == f.model
                && effort == f.effort
                && original.is_none_or(|v| v == format!("{provider}/{}", p.id))
        });
        let selected = matches.next().context("unsupported_model_effort")?;
        ensure!(
            matches.all(|p| p.values == selected.values),
            "ambiguous_preset"
        );
        policy.insert(
            "preset".into(),
            json!(format!("{provider}/{}", selected.id)),
        );
    }
    if f.allow_session_override {
        policy.insert("allow_session_override".into(), Value::Bool(true));
    }
    Ok(AgentRevision {
        required_policy_schema: None,
        explicit_empty_tools: false,
        runtime: f.runtime.clone(),
        backend_id: f.backend.clone(),
        account_id: f.account_id.clone(),
        model: f.model.clone(),
        effort: f.effort.clone(),
        unattended_eligible: true,
        override_policy: policy,
        placement: Default::default(),
        tools: vec![],
        mcp_bindings: vec![],
        skills: vec![],
        budgets: Default::default(),
        concurrency: 1,
        roles: vec![],
    })
}

pub(super) async fn admit(
    state: &AccountsState,
    owner: &str,
    d: &AgentRevision,
) -> Result<String, &'static str> {
    let db = state.store.as_ref().ok_or("unavailable")?;
    let registry = db
        .provider_accounts(owner)
        .await
        .map_err(refusal("unavailable"))?;
    admit_pinned(state, &registry, d).await
}

pub(super) async fn admit_pinned(
    state: &AccountsState,
    registry: &Registry,
    d: &AgentRevision,
) -> Result<String, &'static str> {
    let (provider, m) = admit_account(state, registry, &d.backend_id, &d.account_id).await?;
    check_preset(&provider, &m, preset(d), &d.model, &d.effort)?;
    Ok(provider)
}
pub(super) async fn admit_account(
    state: &AccountsState,
    registry: &Registry,
    backend: &str,
    account_id: &str,
) -> Result<(String, ProviderManifest), &'static str> {
    let provider = provider(state, backend).map_err(refusal("unknown_backend"))?;
    let m = account_manifest(state, &provider).map_err(refusal("provider_unavailable"))?;
    let expected = method(&m).map_err(refusal("missing_account_method"))?;
    let account = crate::provider_account::ProviderAccountId::try_from(account_id.to_owned())?;
    if account.is_default() {
        return Err("named_account_required");
    }
    let member = registry
        .accounts
        .iter()
        .find(|a| a.id == account)
        .ok_or("account_unavailable")?;
    let source = account_manifest(state, &member.provider_id)
        .and_then(|s| method(&s))
        .map_err(refusal("missing_account_method"))?;
    if source.credential_schema != expected.credential_schema
        || source.kind != expected.kind
        || source.custody != expected.custody
    {
        return Err("incompatible_account");
    }
    provider_accounts::resolve_in_registry(state, registry, &provider, Some(&account)).await?;
    if matches!(provider.as_str(), "claude-code" | "matrix-pi-anthropic")
        && state
            .supervisor
            .single_allowed_runtime_machine(&provider)
            .is_none()
    {
        return Err("runtime_policy");
    }
    Ok((provider, m))
}
pub(super) fn check_preset(
    provider: &str,
    m: &ProviderManifest,
    preset: Option<&str>,
    model: &Value,
    effort: &Value,
) -> Result<(), &'static str> {
    if let Some(id) = preset {
        if !m.configuration.presets.iter().any(|p| {
            format!("{provider}/{}", p.id) == id && pair(p) == (model.clone(), effort.clone())
        }) {
            return Err("preset_unavailable");
        }
    } else if !model.is_null() || !effort.is_null() {
        return Err("preset_unavailable");
    }
    Ok(())
}

pub(super) async fn options(state: &AppState, owner: &str) -> Result<Value> {
    let registry = store(state)?.provider_accounts(owner).await?;
    let mut runtimes: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let providers: BTreeSet<_> = state
        .provider_catalog
        .entries()
        .into_iter()
        .map(|e| e.provider_id)
        .collect();
    for provider in providers {
        let Some(backend) = legacy_backend(&provider) else {
            continue;
        };
        let Some((runtime, _)) = backend.split_once('.') else {
            continue;
        };
        let Ok(m) = manifest(state, &provider) else {
            continue;
        };
        let Ok(expected) = method(&m) else { continue };
        let mut accounts = vec![];
        for a in &registry.accounts {
            if !a.available() || a.id.is_default() {
                continue;
            }
            let Ok(source) = manifest(state, &a.provider_id).and_then(|s| method(&s)) else {
                continue;
            };
            if source.credential_schema == expected.credential_schema
                && source.kind == expected.kind
                && source.custody == expected.custody
                && provider_accounts::resolve_for_create(
                    &state.accounts,
                    owner,
                    &provider,
                    Some(&a.id),
                )
                .await
                .is_ok()
            {
                accounts.push(json!({"id":a.id,"label":a.label}));
            }
        }
        let mut models: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut choices = vec![];
        for p in &m.configuration.presets {
            let (model, effort) = pair(p);
            choices.push(json!({"model":model,"effort":effort}));
            if let Some(id) = model.as_str() {
                let efforts = models.entry(id.to_owned()).or_default();
                if let Some(v) = effort.as_str() {
                    efforts.insert(v.to_owned());
                }
            }
        }
        let models: Vec<_> = models
            .into_iter()
            .map(|(id, efforts)| json!({"id":id,"efforts":efforts}))
            .collect();
        runtimes
            .entry(runtime.to_owned())
            .or_default()
            .push(json!({"id":backend,"accounts":accounts,"models":models,"choices":choices}));
    }
    let runtimes: Vec<_> = runtimes
        .into_iter()
        .map(|(id, backends)| json!({"id":id,"backends":backends}))
        .collect();
    Ok(json!({"runtimes":runtimes,"automation_model_note":AUTOMATION_MODEL_NOTE}))
}

pub(super) fn legacy_selector(d: &AgentRevision) -> (String, String, Option<String>) {
    (
        d.backend_id.clone(),
        d.account_id.clone(),
        catalog::preset(d).map(str::to_owned),
    )
}
