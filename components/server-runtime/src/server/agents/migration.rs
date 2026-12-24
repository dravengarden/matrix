use super::*;
use crate::provider_account::ProviderAccountId;
use crate::session_folders::defaults::DefaultKey;
use crate::store::preferences::{SKILLS_SCOPE, skills::Candidate};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Reference {
    pub provider: String,
    pub account: Option<String>,
    pub preset: Option<String>,
    pub kind: &'static str,
    pub id: String,
}
impl Reference {
    pub(super) fn new(
        kind: &'static str,
        id: &str,
        provider: &str,
        account: Option<String>,
        preset: Option<String>,
    ) -> Self {
        Self {
            provider: provider.into(),
            account,
            preset: preset.map(|p| {
                if p.starts_with(&format!("{provider}/")) {
                    p
                } else {
                    format!("{provider}/{p}")
                }
            }),
            kind,
            id: id.into(),
        }
    }

    pub(crate) fn resolve(
        &self,
        state: &AppState,
        registry: &Registry,
    ) -> Result<(String, Fields)> {
        let p = &self.provider;
        let explicit = self
            .account
            .clone()
            .map(ProviderAccountId::try_from)
            .transpose()
            .map_err(anyhow::Error::msg)?;
        let scope = state.provider_catalog.portable_account_scope(p);
        let account = registry
            .resolve_in_scope(p, &scope, explicit.as_ref())
            .map_err(anyhow::Error::msg)?;
        ensure!(!account.is_default(), "named_account_required");
        let backend = legacy_backend(p).context("unknown_backend")?;
        let (runtime, _) = backend.split_once('.').context("unknown_runtime")?;
        let m = catalog::manifest(state, p)?;
        let (model, effort) = if let Some(id) = &self.preset {
            let choice = m
                .configuration
                .presets
                .iter()
                .find(|v| format!("{p}/{}", v.id) == *id)
                .context("preset_unavailable")?;
            catalog::pair(choice)
        } else {
            (Value::Null, Value::Null)
        };
        let key = serde_json::to_string(&(p, &account, &self.preset))?;
        Ok((
            key,
            Fields {
                name: p.clone(),
                runtime: runtime.into(),
                backend: backend.into(),
                account_id: account.as_str().into(),
                model,
                effort,
                allow_session_override: true,
            },
        ))
    }
}

fn skill_refs(state: &AppState, v: &Value, refs: &mut Vec<Reference>) {
    if let Ok(c) = serde_json::from_value::<Candidate>(v.clone()) {
        let mut found = false;
        if let Ok(m) = catalog::manifest(state, &c.provider) {
            for p in m.configuration.presets {
                if managed_calls::preset_matches(&c, &c.provider, &json!(p)) {
                    refs.push(Reference::new(
                        "skill",
                        &c.family,
                        &c.provider,
                        None,
                        Some(p.id),
                    ));
                    found = true;
                }
            }
        }
        if !found {
            refs.push(Reference::new(
                "skill",
                &c.family,
                &c.provider,
                None,
                Some(format!("unresolved:{}:{}", c.family, c.effort)),
            ));
        }
    } else {
        match v {
            Value::Object(o) => o.values().for_each(|item| skill_refs(state, item, refs)),
            Value::Array(a) => a.iter().for_each(|item| skill_refs(state, item, refs)),
            _ => {}
        }
    }
}

fn targets(refs: &mut Vec<Reference>, source: &str, targets: Vec<agent_tools::CallTarget>) {
    for t in targets {
        refs.push(Reference::new(
            "tools",
            source,
            &t.agent,
            None,
            t.recorded_preset(),
        ));
    }
}

pub(crate) async fn references(
    state: &AppState,
    owner: &str,
    registry: &Registry,
) -> Result<Vec<Reference>> {
    let db = store(state)?;
    let mut refs = vec![];

    for session in db.legacy_agent_sessions(owner).await? {
        let p = &session.provider;
        if let Some(items) = agent_tools::session_override(state, &session.id)
            .calls
            .targets
        {
            targets(&mut refs, &session.id, items);
        }
        if session.bound {
            continue;
        }
        if session.provider_account_id == "default" {
            if provider_accounts::creatable_default(p).is_err() {
                continue;
            }
        } else if !registry
            .accounts
            .iter()
            .any(|a| a.id.as_str() == session.provider_account_id)
        {
            // A removed account is historical. Never substitute today's default.
            continue;
        }
        let config: Value = serde_json::from_str(&session.config)?;
        let preset = if ["model", "reasoning_effort", "effort", "thought_level"]
            .iter()
            .any(|k| config.get(k).is_some())
        {
            let mut choices = catalog::manifest(state, p)
                .ok()
                .into_iter()
                .flat_map(|m| m.configuration.presets)
                .filter(|v| !v.values.is_empty() && v.values.iter().all(|(k, s)| config[k] == *s));
            let first = choices.next();
            Some(match (first, choices.next()) {
                (Some(one), None) => one.id,
                _ => "unresolved:configuration".to_owned(),
            })
        } else {
            None
        };
        refs.push(Reference::new(
            "session",
            &session.id,
            p,
            Some(session.provider_account_id),
            preset,
        ));
    }
    let actor = FolderActor {
        user_id: Some(owner.into()),
        sees_all: false,
    };
    for f in db
        .load_session_folders()
        .await?
        .into_iter()
        .filter(|f| f.owner_user_id.as_deref() == Some(owner) && f.trashed_at_ms.is_none())
    {
        if ![DefaultKey::Provider, DefaultKey::Preset]
            .iter()
            .any(|k| f.defaults.contains_key(k))
        {
            continue;
        }
        let d = state
            .hub
            .folder_defaults(&actor, &f.id)
            .map_err(anyhow::Error::msg)?;
        let provider = folder_defaults::value(&d, DefaultKey::Provider)
            .unwrap_or_else(|| "claude-code".into());
        let preset = folder_defaults::inherited_preset(&provider, &d, false);
        refs.push(Reference::new("folder", &f.id, &provider, None, preset));
    }
    let ledger = state.automations.ledger_or_none()?;
    let automations = match ledger {
        Some(ledger) => ledger.list_automations(owner, false).await?,
        None => vec![],
    };
    for a in automations {
        if a.state != crate::store::automations::AutomationState::Active {
            continue;
        }
        if let Some(id) = a.active_revision_id
            && let Some(ledger) = ledger
            && let Some(r) = ledger.get_automation_revision(&id).await?
        {
            // The null preset of a bound automation is the R2 launch
            // projection, not a second legacy selector to generate.
            if r.definition_digest.starts_with("v2:sha256:") {
                continue;
            }
            let spec: Value = serde_json::from_str(&r.canonical_config_json)?;
            let kind = if spec["trigger"]["kind"] == "cron" {
                "cron"
            } else {
                "automation"
            };
            refs.push(Reference::new(
                kind,
                &id,
                &r.provider_id,
                r.provider_account_id,
                spec["agent"]["preset"].as_str().map(str::to_owned),
            ));
        }
    }
    if let Some(prefs) = db.preferences(owner, SKILLS_SCOPE).await? {
        skill_refs(state, &prefs.values, &mut refs);
    }
    for provider in state.provider_catalog.provider_ids() {
        let (tools, stored) = agent_tools::agent_defaults(state, &provider);
        if stored {
            targets(&mut refs, &provider, tools.calls.targets);
        }
    }
    refs.sort();
    refs.dedup();
    Ok(refs)
}

pub(super) async fn insert_generated(
    db: &Store,
    owner: &str,
    key: &str,
    d: &AgentRevision,
    names: &mut BTreeSet<String>,
    preferred: &str,
    alternate: Option<&str>,
) -> Result<String> {
    let name = available_name(names, preferred, alternate);
    let id = db.create_agent(owner, &name, d, Some(key)).await?;
    names.insert(name);
    Ok(id)
}

fn available_name(names: &BTreeSet<String>, preferred: &str, alternate: Option<&str>) -> String {
    if !names.contains(preferred) {
        return preferred.into();
    }
    let base = alternate.map_or_else(|| preferred.to_owned(), |p| p.replace('/', "-"));
    if !names.contains(&base) {
        return base;
    }
    let mut suffix = 2;
    while names.contains(&format!("{base}-{suffix}")) {
        suffix += 1;
    }
    format!("{base}-{suffix}")
}

#[derive(Default)]
struct Translation {
    names: BTreeSet<String>,
    targets: BTreeMap<(String, String, Option<String>), Vec<String>>,
}

impl Translation {
    async fn translate(
        &mut self,
        state: &AppState,
        owner: &str,
        registry: &Registry,
        r: &Reference,
        write: bool,
    ) -> Result<()> {
        let db = store(state)?;
        let (key, f) = r.resolve(state, registry)?;
        let d = catalog::definition(state, &f, r.preset.as_deref())?;
        let targets = self
            .targets
            .entry(catalog::legacy_selector(&d))
            .or_default();
        if targets.is_empty() {
            ensure!(
                write && db.generated_agent_id(owner, &key).await?.is_none(),
                "agent_not_found"
            );
            targets.push(
                insert_generated(
                    db,
                    owner,
                    &key,
                    &d,
                    &mut self.names,
                    &r.provider,
                    r.preset.as_deref(),
                )
                .await?,
            );
        }
        let [id] = targets.as_slice() else {
            anyhow::bail!("ambiguous_legacy_target")
        };
        if write && r.kind == "folder" {
            db.translate_agent_folder(owner, &r.id, id).await?;
        }
        Ok(())
    }
}

pub(super) async fn translate_legacy(
    state: &AppState,
    owner: &str,
    write: bool,
) -> Result<Vec<Value>> {
    let db = store(state)?;
    let registry = db.provider_accounts(owner).await?;
    let mut issues = vec![];
    for a in registry.accounts.iter().filter(|a| !a.id.is_default()) {
        let result: Result<()> = async {
            let existing = db.account_metadata(owner, a.id.as_str()).await?;
            let stale = write
                && existing.as_ref().is_some_and(|row| {
                    row.identity_version == 1
                        && matches!(row.credential_lifecycle.as_str(), "unset" | "ready")
                        && (row.credential_lifecycle != a.metadata_lifecycle()
                            || (row.fingerprint.is_none() && a.identity_fingerprint.is_some()))
                });
            if !stale
                && existing
                    .as_ref()
                    .is_some_and(|row| row.kind != "subscription" || row.custody != "portable")
            {
                return Ok(());
            }
            let m = catalog::manifest(state, &a.provider_id)?;
            let method = catalog::method(&m)?;
            if !stale && existing.is_some() && !catalog::pinned_subscription(&method) {
                return Ok(());
            }
            ensure!(write, "missing_metadata");
            provider_accounts::metadata::persist(
                &state.accounts,
                owner,
                &a.id,
                &a.provider_id,
                &method,
            )
            .await?;
            Ok(())
        }
        .await;
        if let Err(error) = result {
            tracing::warn!(%owner,%error,"account metadata unavailable");
            issues.push(json!({"kind":"account","id":a.id,"reason":"missing_metadata"}));
        }
    }
    let mut translation = Translation::default();
    for (id, a) in db.legacy_agents(owner).await? {
        translation.names.insert(a.name);
        if a.alias_of.is_some()
            && let Err(code) = resolve(state, owner, &id, &Value::Null, false).await
        {
            issues
                .push(json!({"kind":"alias","id":id,"revision":a.current_revision,"reason":code}));
            continue;
        }
        if !a.archived || a.alias_of.is_some() {
            translation
                .targets
                .entry(catalog::legacy_selector(&a.definition))
                .or_default()
                .push(id);
        }
    }
    for r in references(state, owner, &registry).await? {
        if let Err(error) = translation
            .translate(state, owner, &registry, &r, write)
            .await
        {
            tracing::warn!(%owner,%error,kind=r.kind,"unresolved legacy Agent target");
            issues.push(json!({"kind":r.kind,"id":r.id,"provider":r.provider,"preset":r.preset,"reason":"unresolved_target"}));
        }
    }
    Ok(issues)
}

async fn migrate(state: &AppState, owner: &str, write: bool) -> Result<Vec<Value>> {
    let issues = translate_legacy(state, owner, write).await?;
    if write {
        defaults::generate(&state.accounts, owner).await?;
    }
    Ok(issues)
}

pub async fn startup(state: &AppState) {
    let Some(db) = state.store.as_ref() else {
        return;
    };
    startup_phases::done("home_actors");
    let sessions = state.hub.session_list();
    let ids: Vec<&str> = sessions.iter().map(|meta| meta.id.as_str()).collect();
    for (meta, policy) in sessions.iter().zip(db.frozen_policies(&ids).await) {
        match policy {
            Ok(Some(snapshot)) => {
                policy::cache_memory(state, &meta.id, meta.active_agent_no, &snapshot.maximum)
            }
            Err(_) => state
                .hub
                .set_memory_ceiling(&meta.id, meta.active_agent_no, false, false),
            Ok(None) => {}
        }
    }
    startup_phases::done("agent_policies");
    defaults::observe(&state.accounts);
    match db.agent_owners().await {
        Err(error) => tracing::warn!(%error,"Agent owner scan failed"),
        Ok(owners) => {
            for owner in owners {
                if let Err(error) = migrate(state, &owner, true).await {
                    tracing::warn!(%owner,%error,"Agent migration incomplete");
                }
            }
        }
    }
    startup_phases::done("agent_migration");
    match db.load_session_folders().await {
        Ok(folders) => state.hub.restore_session_folders(folders),
        Err(error) => tracing::warn!(%error,"Agent folder refresh failed"),
    }
}

pub(super) async fn report(state: &AppState, owner: &str) -> Result<Value> {
    let mut unresolved = migrate(state, owner, false)
        .await
        .unwrap_or_else(|_| vec![json!({"kind":"migration","reason":"scan_failed"})]);
    let (issues, preview) = stable::reconcile(&state.accounts, owner, false).await?;
    unresolved.extend(issues);
    let mut report = json!({"unresolved":unresolved});
    if !preview.is_empty() {
        report["preview"] = json!(preview);
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::capability_exposure::test_support::OWNER_ID;
    use crate::store::provider_accounts::{Change, Mutation};

    #[tokio::test]
    async fn live_account_metadata_tracks_creation_credentials_and_enable() -> Result<()> {
        let fixture = peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let db = store(state)?;
        for raw in [
            include_str!("../../../../../plugins/matrix-pi-anthropic/provider.json"),
            include_str!("../../../../../plugins/claude-code/provider.json"),
        ] {
            let source: cowboy_provider_sdk::StandardProviderSource = serde_json::from_str(raw)?;
            let package = cowboy_provider_sdk::build_package(source.compile()?)?;
            let provider = package.manifest.id.clone();
            state.provider_catalog.install_fixture_package(package);
            let expected_revision = db.provider_accounts(OWNER_ID).await?.revision;
            let mutation = Mutation {
                expected_revision,
                change: Change::Create {
                    provider_id: provider.clone(),
                    label: provider.clone(),
                },
            };
            let operation = format!("create-{provider}");
            let result =
                provider_accounts::update_value(&state.accounts, OWNER_ID, &operation, &mutation)
                    .await
                    .map_err(anyhow::Error::msg)?;
            let id: ProviderAccountId = serde_json::from_value(result["account_id"].clone())?;
            let row = db.account_metadata(OWNER_ID, id.as_str()).await?.unwrap();
            assert_eq!(row.vendor, "anthropic");
            assert_eq!(row.credential_lifecycle, "unset");
            assert_eq!(report(state, OWNER_ID).await?, json!({"unresolved":[]}));
            if provider == "claude-code" {
                assert_eq!(row.kind, "subscription");
                assert_eq!(row.custody, "machine_native");
                continue;
            }
            assert_eq!(row.kind, "api_key");
            assert_eq!(row.custody, "portable");
            assert_eq!(row.credential_schema, "anthropic-api-key-v1");
            let credentials = serde_json::from_value(json!({
                "method":"api-key","secret":"sk-ant-api03-example_1-2"
            }))?;
            provider_accounts::portable::commit(&state.accounts, OWNER_ID, &id, &credentials)
                .await
                .map_err(anyhow::Error::msg)?;
            let ready = db.account_metadata(OWNER_ID, id.as_str()).await?.unwrap();
            assert_eq!(ready.credential_lifecycle, "ready");
            assert_eq!(ready.custody, "portable");
            assert_eq!(report(state, OWNER_ID).await?, json!({"unresolved":[]}));
            provider_accounts::update_value(&state.accounts, OWNER_ID, &operation, &mutation)
                .await
                .map_err(anyhow::Error::msg)?;
            assert_eq!(
                db.account_metadata(OWNER_ID, id.as_str()).await?.unwrap(),
                ready
            );
            for enabled in [false, true] {
                if enabled {
                    db.execute_for_test(
                        "DELETE FROM account_metadata WHERE identity_scope='matrix-pi-anthropic'",
                    )
                    .await?;
                }
                provider_accounts::update_value(
                    &state.accounts,
                    OWNER_ID,
                    &format!("enable-{enabled}"),
                    &Mutation {
                        expected_revision: db.provider_accounts(OWNER_ID).await?.revision,
                        change: Change::SetEnabled {
                            id: id.clone(),
                            enabled,
                        },
                    },
                )
                .await
                .map_err(anyhow::Error::msg)?;
            }
            let restored = db.account_metadata(OWNER_ID, id.as_str()).await?.unwrap();
            assert_eq!(restored.credential_lifecycle, "ready");
            assert_eq!(restored.custody, "portable");
            assert_eq!(report(state, OWNER_ID).await?, json!({"unresolved":[]}));

            // A crash between the credential and metadata commits leaves
            // an existing unset row for startup to repair.
            db.execute_for_test(
                "UPDATE account_metadata SET credential_lifecycle='unset' WHERE identity_scope='matrix-pi-anthropic'",
            )
            .await?;
            assert!(migrate(state, OWNER_ID, true).await?.is_empty());
            assert_eq!(
                db.account_metadata(OWNER_ID, id.as_str()).await?.unwrap(),
                restored
            );
        }
        Ok(())
    }
}
