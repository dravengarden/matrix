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
                allow_session_override: false,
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
    for a in db.list_automations(owner, false).await? {
        if a.state != crate::store::automations::AutomationState::Active {
            continue;
        }
        if let Some(id) = a.active_revision_id
            && let Some(r) = db.get_automation_revision(&id).await?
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
    for e in state.provider_catalog.entries() {
        let (tools, stored) = agent_tools::agent_defaults(state, &e.provider_id);
        if stored {
            targets(&mut refs, &e.provider_id, tools.calls.targets);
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
    fn target(d: &AgentRevision) -> (String, String, Option<String>) {
        (
            d.backend_id.clone(),
            d.account_id.clone(),
            catalog::preset(d).map(str::to_owned),
        )
    }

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
        let targets = self.targets.entry(Self::target(&d)).or_default();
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

async fn migrate(state: &AppState, owner: &str, write: bool) -> Result<Vec<Value>> {
    let db = store(state)?;
    let registry = db.provider_accounts(owner).await?;
    let mut issues = vec![];
    for a in registry.accounts.iter().filter(|a| !a.id.is_default()) {
        let result: Result<()> = async {
            let existing = db.account_metadata(owner, a.id.as_str()).await?;
            if existing
                .as_ref()
                .is_some_and(|row| row.kind != "subscription" || row.custody != "portable")
            {
                return Ok(());
            }
            let m = catalog::manifest(state, &a.provider_id)?;
            let method = catalog::method(&m)?;
            if existing.is_some() && !catalog::pinned_subscription(&method) {
                return Ok(());
            }
            ensure!(write, "missing_metadata");
            let (_, vendor) = legacy_backend(&m.id)
                .and_then(|b| b.split_once('.'))
                .context("unknown_backend")?;
            db.backfill_account_metadata(owner, a, registry.revision, &method, vendor)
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
    for (id, a) in db.agents(owner).await? {
        translation.names.insert(a.name);
        if !a.archived {
            translation
                .targets
                .entry(Translation::target(&a.definition))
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
    if write {
        defaults::generate(&state.accounts, owner).await?;
    }
    Ok(issues)
}

pub async fn startup(state: &AppState) {
    let Some(db) = state.store.as_ref() else {
        return;
    };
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
    match db.load_session_folders().await {
        Ok(folders) => state.hub.restore_session_folders(folders),
        Err(error) => tracing::warn!(%error,"Agent folder refresh failed"),
    }
}

pub(super) async fn report(state: &AppState, owner: &str) -> Result<Value> {
    let unresolved = migrate(state, owner, false)
        .await
        .unwrap_or_else(|_| vec![json!({"kind":"migration","reason":"scan_failed"})]);
    Ok(json!({"unresolved":unresolved}))
}
