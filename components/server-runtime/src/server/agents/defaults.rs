//! Fill gaps after legacy translation and on account registry changes.
use super::*;
use tokio::sync::broadcast::error::RecvError;

fn name(provider: &str) -> &str {
    match provider {
        "claude-deepseek" => "deepseek",
        p => p.strip_prefix("matrix-").unwrap_or(p),
    }
}

pub(super) async fn generate(state: &AccountsState, owner: &str) -> Result<()> {
    let db = state.store.as_ref().context("unavailable")?;
    let registry = db.provider_accounts(owner).await?;
    let mut names = BTreeSet::new();
    let mut targets = BTreeSet::new();
    let mut covered = BTreeSet::new();
    for (id, agent) in db.agents(owner).await? {
        names.insert(agent.name);
        // Archiving an Agent is intentional. Never recreate it on an account edit.
        let d = &agent.definition;
        if let Ok(provider) = catalog::provider(state, &d.backend_id) {
            targets.insert((provider, d.account_id.clone()));
        }
        covered.insert(catalog::legacy_selector(d));
        // A user-authored head has no generation key. Its immutable original
        // selector remains occupied even after a default edit or archival.
        if agent.current_revision > 1 {
            let original = db
                .agent_revision(owner, &id, 1)
                .await?
                .context("missing_revision")?;
            covered.insert(catalog::legacy_selector(&original));
        }
    }
    for account in &registry.accounts {
        if !account.id.is_default() && account.available() {
            targets.insert((account.provider_id.clone(), account.id.as_str().to_owned()));
        }
    }
    for (provider, account_id) in &targets {
        let provider = provider.as_str();
        let Some(backend) = legacy_backend(provider) else {
            continue;
        };
        let Ok(manifest) = catalog::account_manifest(state, provider) else {
            continue;
        };
        let preset = manifest.configuration.presets.iter().find(|p| p.is_default);
        let (model, effort) = preset.map(catalog::pair).unwrap_or_default();
        let preset = preset.map(|p| format!("{provider}/{}", p.id));
        if covered.contains(&(backend.into(), account_id.clone(), preset.clone())) {
            continue;
        }
        let fields = Fields {
            name: name(provider).into(),
            runtime: backend.split_once('.').context("unknown_backend")?.0.into(),
            backend: backend.into(),
            account_id: account_id.clone(),
            model,
            effort,
            allow_session_override: true,
        };
        let Ok(d) = catalog::account_definition(state, &fields, preset.as_deref()) else {
            continue;
        };
        if catalog::admit(state, owner, &d).await.is_err() {
            continue;
        }
        let key = serde_json::to_string(&(provider, account_id, &preset))?;
        if db.generated_agent_id(owner, &key).await?.is_some() {
            continue;
        }
        if let Err(error) =
            migration::insert_generated(db, owner, &key, &d, &mut names, &fields.name, None).await
        {
            tracing::warn!(%owner,%error,"default Agent generation failed");
        }
    }
    stable::reconcile(state, owner, true).await?;
    Ok(())
}

// Before the picker exposed session overrides, generation omitted the flag.
// Apply the new default only to untouched generated heads. User-authored
// policies and immutable revisions used by existing bindings stay intact.
pub(super) fn interactive(a: &mut Agent) {
    if a.current_revision == 1 {
        interactive_policy(&mut a.definition);
    }
}

pub(super) fn interactive_policy(d: &mut AgentRevision) {
    d.override_policy
        .entry("allow_session_override")
        .or_insert(Value::Bool(true));
}

pub(super) fn default_preset(state: &AppState, d: &AgentRevision) -> Option<String> {
    let provider = catalog::provider(&state.accounts, &d.backend_id).ok()?;
    let p = catalog::manifest(state, &provider)
        .ok()?
        .configuration
        .presets
        .into_iter()
        .find(|p| p.is_default)?;
    Some(format!("{provider}/{}", p.id))
}

// Use the same post-commit announcements for HTTP and MCP account writes.
// A missed announcement reconciles from durable registries, as on startup.
pub(super) fn observe(state: &Arc<AccountsState>) {
    let mut events = state.hub.subscribe();
    let weak = Arc::downgrade(state);
    tokio::spawn(async move {
        loop {
            let event = events.recv().await;
            let Some(state) = weak.upgrade() else { return };
            let owners: Vec<String> = match event {
                Ok(frame) => {
                    let Outbound::SyncPatch {
                        state: scope,
                        value,
                        ..
                    } = frame.outbound()
                    else {
                        continue;
                    };
                    if scope != "preferences" {
                        continue;
                    }
                    value
                        .as_object()
                        .into_iter()
                        .flatten()
                        .filter(|(_, v)| v.get("provider_accounts").is_some())
                        .map(|(id, _)| id.clone())
                        .collect()
                }
                Err(RecvError::Closed) => return,
                Err(RecvError::Lagged(_)) => {
                    let Some(db) = &state.store else { return };
                    match db.agent_owners().await {
                        Ok(owners) => owners,
                        Err(error) => {
                            tracing::warn!(%error,"Agent owner scan failed");
                            continue;
                        }
                    }
                }
            };
            for owner in owners {
                if let Err(error) = generate(&state, &owner).await {
                    tracing::warn!(%owner,%error,"default Agent reconciliation failed");
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::capability_exposure::test_support::OWNER_ID;
    use crate::store::provider_accounts::{Change, Mutation, MutationResult};

    async fn edit(
        state: &AppState,
        change: Change,
    ) -> Result<crate::provider_account::ProviderAccountId> {
        let db = store(state)?;
        let expected_revision = db.provider_accounts(OWNER_ID).await?.revision;
        let MutationResult::Applied(receipt) = db
            .mutate_provider_accounts(
                OWNER_ID,
                &format!("edit-{expected_revision}"),
                &Mutation {
                    expected_revision,
                    change,
                },
            )
            .await?
        else {
            anyhow::bail!("edit refused")
        };
        Ok(receipt.account_id)
    }

    fn create(provider: &str, label: &str) -> Change {
        Change::Create {
            provider_id: provider.into(),
            label: label.into(),
        }
    }

    #[tokio::test]
    async fn edited_user_canonical_keeps_the_original_selector_across_startups() -> Result<()> {
        let fixture = peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let (account, alias, _) = tests_support::legacy_variant(state).await?;
        let db = store(state)?;
        let d = tests_support::signed_default(state, &account, true)?;
        let id = db.create_agent(OWNER_ID, "Manual", &d, None).await?;
        startup(state).await;
        let current = db.agent(OWNER_ID, &id).await?.unwrap();
        assert!(current.slug.is_some() && !current.archived);
        let count = db.agents(OWNER_ID).await?.len();
        let edited = db.agent_revision(OWNER_ID, &alias, 1).await?.unwrap();
        assert_ne!(catalog::preset(&edited), catalog::preset(&d));
        db.revise_agent(
            OWNER_ID,
            &id,
            current.current_revision,
            "Manual",
            &edited,
            false,
        )
        .await?;
        for _ in 0..2 {
            startup(state).await;
            assert_eq!(db.agents(OWNER_ID).await?.len(), count);
            let binding = legacy(
                state,
                OWNER_ID,
                "codex",
                Some(&account),
                catalog::preset(&d),
            )
            .await
            .unwrap();
            assert_eq!(binding.id, id);
            assert_eq!(binding.preset.as_deref(), catalog::preset(&d));
        }
        Ok(())
    }

    #[tokio::test]
    async fn uncovered_accounts_get_one_default_and_later_edits_reconcile() -> Result<()> {
        let fixture = peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let db = store(state)?;
        let config = crate::config::check_text(
            crate::config::Scope::Service,
            "schema = 1\n[accounts]\nnative_claude_sessions = true\n",
            None,
        );
        state.service_config.reload(&config).unwrap();
        for raw in [
            include_str!("../../../../../plugins/grok/provider.json"),
            include_str!("../../../../../plugins/claude-deepseek/provider.json"),
            include_str!("../../../../../plugins/matrix-pi-openai/provider.json"),
            include_str!("../../../../../plugins/matrix-pi-gemini/provider.json"),
        ] {
            let src: cowboy_provider_sdk::StandardProviderSource = serde_json::from_str(raw)?;
            let m = src.compile()?;
            edit(state, create(&m.id, &m.id)).await?;
            state
                .provider_catalog
                .install_fixture_package(cowboy_provider_sdk::build_package(m)?);
        }
        let disabled = edit(state, create("grok", "Disabled")).await?;
        edit(
            state,
            Change::SetEnabled {
                id: disabled.clone(),
                enabled: false,
            },
        )
        .await?;
        let revoking = edit(state, create("grok", "Revoking")).await?;
        edit(state, Change::BeginRevocation { id: revoking }).await?;
        let before = db.provider_accounts(OWNER_ID).await?;
        startup(state).await;
        generate(&state.accounts, OWNER_ID).await?;
        assert_eq!(db.provider_accounts(OWNER_ID).await?, before);
        let agents = db.agents(OWNER_ID).await?;
        let names: BTreeSet<_> = agents.iter().map(|(_, a)| a.name.as_str()).collect();
        assert_eq!(
            names,
            BTreeSet::from(["grok", "deepseek", "pi-openai", "pi-gemini"])
        );
        assert_eq!(agents.len(), 4);
        for (_, a) in agents {
            let d = a.definition;
            let provider = catalog::admit(&state.accounts, OWNER_ID, &d)
                .await
                .map_err(anyhow::Error::msg)?;
            let manifest = catalog::manifest(state, &provider)?;
            let default = manifest
                .configuration
                .presets
                .iter()
                .find(|p| p.is_default)
                .unwrap();
            assert_eq!(
                catalog::preset(&d).unwrap(),
                format!("{provider}/{}", default.id)
            );
            assert_eq!((d.model, d.effort), catalog::pair(default));
        }
        for (index, change) in [
            Change::SetEnabled {
                id: disabled,
                enabled: true,
            },
            create("grok", "Later"),
        ]
        .into_iter()
        .enumerate()
        {
            provider_accounts::update_value(
                &state.accounts,
                OWNER_ID,
                &format!("live-{index}"),
                &Mutation {
                    expected_revision: db.provider_accounts(OWNER_ID).await?.revision,
                    change,
                },
            )
            .await
            .map_err(anyhow::Error::msg)?;
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while db.agents(OWNER_ID).await.unwrap().len() != 5 + index {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await?;
        }
        Ok(())
    }
}
