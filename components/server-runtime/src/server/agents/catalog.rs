use super::*;
use cowboy_provider_sdk::backend::{BackendMethod, CredentialKind, Custody};

pub(super) fn manifest(state: &AppState, provider: &str) -> Result<ProviderManifest> {
    account_manifest(&state.accounts, provider)
}

pub(super) fn account_manifest(state: &AccountsState, provider: &str) -> Result<ProviderManifest> {
    let (_, _, package) = state
        .provider_catalog
        .latest_package(provider)
        .context("provider_unavailable")?;
    let manifest = package.manifest;
    ensure!(manifest.id == provider, "invalid_provider");
    if manifest.backends.is_some() {
        manifest.backend(legacy_backend(provider).context("unknown_backend")?)?;
    }
    Ok(manifest)
}

pub(super) fn pinned_subscription(method: &BackendMethod) -> bool {
    method.kind == CredentialKind::Subscription
        && method.custody == Custody::MachineNative
        && method.requires_host_placement_pin
}

pub(super) fn method(m: &ProviderManifest) -> Result<BackendMethod> {
    let auth = &m.authentication;
    let key = crate::provider_catalog::portable_account_contract(auth);
    let mut methods = auth.methods.iter().filter(|v| {
        if key {
            v.flow == cowboy_provider_sdk::AuthFlow::SecretInput
        } else {
            v.native_identity.is_some()
        }
    });
    let v = methods.next().context("missing_account_method")?;
    ensure!(methods.next().is_none(), "ambiguous_account_method");
    if m.backends.is_some() {
        let b = m.backend(legacy_backend(&m.id).context("unknown_backend")?)?;
        let mut method = b
            .methods
            .iter()
            .find(|a| a.id == v.id)
            .cloned()
            .context("missing_account_method")?;
        if method.kind == CredentialKind::Subscription
            && (method.requires_host_placement_pin || crate::provider_account::native_only(&m.id))
        {
            ensure!(v.native_identity.is_some(), "missing_native_identity");
            method.custody = Custody::MachineNative;
            method.requires_host_placement_pin = true;
        }
        return Ok(method);
    }
    // A vendor request allowlist (e.g. Antigravity) is not a native
    // credential pin. Legacy native-only subscriptions keep their Machine
    // home even when the same manifest also advertises a vault twin.
    let native_subscription = !key && crate::provider_account::native_only(&m.id);
    Ok(BackendMethod {
        id: v.id.clone(),
        kind: if key {
            CredentialKind::ApiKey
        } else {
            CredentialKind::Subscription
        },
        custody: if !native_subscription && crate::provider_catalog::account_vault_contract(auth) {
            Custody::Portable
        } else {
            Custody::MachineNative
        },
        credential_schema: auth.portable_schema.clone(),
        requires_host_placement_pin: native_subscription
            || crate::provider_account::MACHINE_PINNED_CUSTODY_PROVIDERS.contains(&m.id.as_str()),
        service_admission_required: crate::provider_account::named_only(&m.id),
        network_constraints: vec![],
        identity_extractor: String::new(),
    })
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
    let provider = provider(state, &d.backend_id).map_err(refusal("unknown_backend"))?;
    let m = account_manifest(state, &provider).map_err(refusal("provider_unavailable"))?;
    let expected = method(&m).map_err(refusal("missing_account_method"))?;
    let account = crate::provider_account::ProviderAccountId::try_from(d.account_id.clone())?;
    if account.is_default() {
        return Err("named_account_required");
    }
    let db = state.store.as_ref().ok_or("unavailable")?;
    let registry = db
        .provider_accounts(owner)
        .await
        .map_err(refusal("unavailable"))?;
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
    provider_accounts::resolve_for_create(state, owner, &provider, Some(&account)).await?;
    if matches!(provider.as_str(), "claude-code" | "matrix-pi-anthropic")
        && state
            .supervisor
            .single_allowed_runtime_machine(&provider)
            .is_none()
    {
        return Err("runtime_policy");
    }
    if let Some(id) = preset(d) {
        if !m.configuration.presets.iter().any(|p| {
            format!("{provider}/{}", p.id) == id && pair(p) == (d.model.clone(), d.effort.clone())
        }) {
            return Err("preset_unavailable");
        }
    } else if !d.model.is_null() || !d.effort.is_null() {
        return Err("preset_unavailable");
    }
    Ok(provider)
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
