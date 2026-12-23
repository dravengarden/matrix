//! Compare the legacy selectors with persisted, independently loaded revisions.
//! The operator check uses a private copy and the supplied Service policy.
use super::migration::Reference;
use super::*;
use crate::provider_account::ProviderAccountId;
use crate::server::capability_exposure::test_support::{Fixture, OWNER_ID};

async fn compare(state: &AppState, owner: &str, r: &Reference) -> Result<()> {
    let db = store(state)?;
    let explicit = r
        .account
        .as_deref()
        .map(str::parse::<ProviderAccountId>)
        .transpose()
        .map_err(|_| anyhow::anyhow!("invalid_account"))?;
    let expected = provider_accounts::resolve_for_create(
        &state.accounts,
        owner,
        &r.provider,
        explicit.as_ref(),
    )
    .await;
    // MCP accepts short preset IDs, while persisted selectors are qualified.
    let selector = r.preset.as_deref().map(|p| {
        if r.kind == "mcp" {
            p.strip_prefix(&format!("{}/", r.provider)).unwrap_or(p)
        } else {
            p
        }
    });
    let actual = legacy(state, owner, &r.provider, r.account.as_deref(), selector).await;
    // Account admission alone does not admit a retired selector. Require
    // retirement by identity AND absence from the installed signed package.
    if expected.is_ok()
        && r.provider == "codex"
        && let Some(id) = r
            .preset
            .as_deref()
            .filter(|id| codex_models::retired_preset_id(id))
        && !catalog::manifest(state, &r.provider)?
            .configuration
            .presets
            .iter()
            .any(|p| format!("codex/{}", p.id) == id)
    {
        ensure!(
            matches!(actual, Err("agent_not_found")),
            "retired preset admission mismatch"
        );
        return Ok(());
    }
    let (account, b) = match (expected, actual) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(a), Err(b)) if a == b => return Ok(()),
        (Ok(_), Err("runtime_policy"))
            if matches!(r.provider.as_str(), "claude-code" | "matrix-pi-anthropic")
                && state
                    .supervisor
                    .single_allowed_runtime_machine(&r.provider)
                    .is_none() =>
        {
            return Ok(());
        }
        (left, right) => anyhow::bail!(
            "admission mismatch: legacy {:?}, Agent {:?}",
            left.err(),
            right.err()
        ),
    };
    let d = db
        .agent_revision(owner, &b.id, b.revision)
        .await?
        .context("missing_revision")?;
    let backend = legacy_backend(&r.provider).context("unknown_backend")?;
    let (runtime, _) = backend.split_once('.').context("invalid_backend")?;
    ensure!(b.provider == r.provider, "provider mismatch");
    ensure!(
        b.account == account && d.account_id == account.as_str(),
        "account mismatch"
    );
    ensure!(b.preset == r.preset, "preset mismatch");
    ensure!(d.runtime == runtime, "runtime mismatch");
    ensure!(d.backend_id == backend, "backend mismatch");
    let package = state
        .provider_catalog
        .latest_package(&r.provider)
        .context("missing_package")?
        .2;
    let (model, effort) = if let Some(p) = &r.preset {
        let preset = package
            .manifest
            .configuration
            .presets
            .iter()
            .find(|entry| format!("{}/{}", r.provider, entry.id) == *p)
            .context("missing_preset")?;
        (
            json!(preset.values.get("model")),
            json!(
                preset
                    .values
                    .get("reasoning_effort")
                    .or_else(|| preset.values.get("effort"))
                    .or_else(|| preset.values.get("thought_level"))
            ),
        )
    } else {
        (Value::Null, Value::Null)
    };
    let original = if let Some(alias) = &b.alias {
        let archived = db.agent(owner, alias).await?.context("missing_alias")?;
        ensure!(
            archived.archived && archived.alias_of.as_deref() == Some(b.id.as_str()),
            "alias mismatch"
        );
        ensure!(
            archived.definition.account_id == d.account_id
                && archived.definition.backend_id == d.backend_id,
            "alias identity mismatch"
        );
        db.agent_revision(owner, alias, 1)
            .await?
            .context("missing_alias")?
    } else {
        db.agent_revision(owner, &b.id, 1)
            .await?
            .context("missing_revision")?
    };
    ensure!(model == original.model, "model mismatch");
    ensure!(effort == original.effort, "effort mismatch");
    let pin = state.supervisor.single_allowed_runtime_machine(&r.provider);
    ensure!(pin == b.pin.as_deref(), "pin mismatch");
    for machine in db.list_machines().await? {
        let expected = state.supervisor.runtime_allowed(&r.provider, &machine.id);
        let actual = state.supervisor.runtime_allowed(&b.provider, &machine.id)
            && b.pin.as_deref().is_none_or(|id| id == machine.id);
        ensure!(expected == actual, "placement mismatch");
    }
    Ok(())
}

async fn run(state: &AppState) -> Result<usize> {
    let db = store(state)?;
    let mut checked = 0;
    let mut mismatches = 0;
    let mut counts = BTreeMap::new();
    for owner in db.agent_owners().await? {
        let registry = db.provider_accounts(&owner).await?;
        let refs = migration::references(state, &owner, &registry).await?;
        // Probe new calls once per distinct live selector. Completed calls
        // are immutable receipts, not a source of new delegation requests.
        let probes = refs
            .iter()
            .map(|r| {
                Reference::new(
                    "mcp",
                    "new",
                    &r.provider,
                    r.account.clone(),
                    r.preset.clone(),
                )
            })
            .collect::<BTreeSet<_>>();
        for r in refs.into_iter().chain(probes) {
            *counts.entry(r.kind).or_insert(0usize) += 1;
            checked += 1;
            if let Err(error) = compare(state, &owner, &r).await {
                mismatches += 1;
                eprintln!("{} {} {error}", r.kind, r.provider);
            }
        }
    }
    eprintln!("Reference kinds: {counts:?}");
    eprintln!("Agent conformance checked {checked} references, {mismatches} mismatches");
    ensure!(checked > 0 && mismatches == 0, "Agent conformance failed");
    Ok(checked)
}

#[tokio::test]
async fn legacy_and_agent_resolution_match_for_every_reference_kind() -> Result<()> {
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let (id, account) = super::tests::seed(state, "codex").await?;
    assert_eq!(run(state).await?, 3);
    let p = catalog::manifest(state, "codex")?
        .configuration
        .presets
        .remove(0);
    let (model, effort) = catalog::pair(&p);
    let f = Fields {
        name: "named".into(),
        runtime: "codex".into(),
        backend: "codex.openai".into(),
        account_id: account.clone(),
        model,
        effort,
        allow_session_override: false,
    };
    let preset = format!("codex/{}", p.id);
    let definition = catalog::definition(state, &f, Some(&preset))?;
    let db = store(state)?;
    db.create_agent(OWNER_ID, &f.name, &definition, None)
        .await?;
    for kind in [
        "session",
        "folder",
        "automation",
        "cron",
        "skill",
        "tools",
        "mcp",
        "image",
        "continuation",
    ] {
        let explicit = matches!(
            kind,
            "session" | "automation" | "cron" | "image" | "continuation"
        )
        .then(|| account.clone());
        compare(
            state,
            OWNER_ID,
            &Reference::new(kind, kind, "codex", explicit, Some(preset.clone())),
        )
        .await?;
    }
    db.revise_agent(OWNER_ID, &id, 1, "changed", &definition, false)
        .await?;
    run(state).await?;
    Ok(())
}

#[tokio::test]
async fn conformance_checks_live_sessions_and_retired_folder_refusals() -> Result<()> {
    use crate::session_folders::defaults::DefaultKey;
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let (_, account) = super::tests::seed(state, "codex").await?;
    let db = store(state)?;
    for id in ["live", "closed", "deleted", "trashed", "removed", "retired"] {
        fixture.add(id, "codex", false).await;
    }
    db.execute_for_test(&format!(
        "UPDATE sessions SET status='running',provider_account_id='{account}'"
    ))
    .await?;
    for sql in [
        "UPDATE sessions SET status='exited' WHERE id='closed'",
        "UPDATE sessions SET deleted_at_ms=1 WHERE id='deleted'",
        "UPDATE sessions SET trashed_at_ms=1 WHERE id='trashed'",
        "UPDATE sessions SET provider_account_id='removed' WHERE id='removed'",
        "UPDATE sessions SET provider_account_id='default' WHERE id='retired'",
    ] {
        db.execute_for_test(sql).await?;
    }
    let mut folders = db.load_session_folders().await?;
    folders[0].defaults.remove(&DefaultKey::DefaultAgentId);
    folders[0]
        .defaults
        .insert(DefaultKey::Preset, Some("codex/astra-medium".into()));
    db.replace_session_folders(Some(OWNER_ID), &folders).await?;
    state.hub.restore_session_folders(folders);
    startup(state).await;
    let registry = db.provider_accounts(OWNER_ID).await?;
    let refs = migration::references(state, OWNER_ID, &registry).await?;
    assert_eq!(
        refs.iter()
            .filter(|r| r.kind == "session")
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        ["live"]
    );
    assert!(
        refs.iter()
            .any(|r| r.kind == "folder" && r.preset.as_deref() == Some("codex/astra-medium"))
    );
    assert_eq!(run(state).await?, 6);
    let missing = Reference::new("mcp", "new", "codex", None, Some("unknown".into()));
    assert!(compare(state, OWNER_ID, &missing).await.is_err());
    Ok(())
}

#[tokio::test]
async fn stored_targets_are_read_once_for_each_provider() -> Result<()> {
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    super::tests::seed(state, "codex").await?;
    let (_, _, mut package) = state.provider_catalog.latest_package("codex").unwrap();
    for version in ["97.0.0", "98.0.0"] {
        package.manifest.version = version.into();
        state
            .provider_catalog
            .install_fixture_package(package.clone());
    }
    let entries = state.provider_catalog.entries();
    let mut ids: Vec<_> = entries.into_iter().map(|e| e.provider_id).collect();
    assert!(ids.iter().filter(|id| *id == "codex").count() >= 3);
    ids.dedup();
    assert!(state.provider_catalog.provider_ids().into_iter().eq(ids));

    let tools = agent_tools::AgentTools::builtin("codex");
    state.hub.with_settings_mut(|settings| {
        settings.insert("agent_tools:codex".into(), json!(tools));
    });
    let registry = store(state)?.provider_accounts(OWNER_ID).await?;
    let before = state.hub.full_snapshot_read_counts().0;
    let refs = migration::references(state, OWNER_ID, &registry).await?;
    assert_eq!(state.hub.full_snapshot_read_counts().0, before);
    let tools: Vec<_> = refs
        .iter()
        .filter(|r| r.kind == "tools")
        .map(|r| (r.id.as_str(), r.provider.as_str()))
        .collect();
    assert_eq!(tools, [("codex", "claude-code"), ("codex", "codex")]);
    Ok(())
}

#[tokio::test]
#[ignore = "requires a private SQLite snapshot and matching Controller catalog"]
async fn copied_store_agents_conformance() -> Result<()> {
    let inputs = std::path::PathBuf::from(
        std::env::var_os("MATRIX_CONFORMANCE_INPUTS").context("missing snapshot")?,
    );
    let url = format!("sqlite://{}?mode=rw", inputs.join("store.sqlite").display());
    let pins = std::fs::read_to_string(inputs.join("pins"))?
        .lines()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let fixture = Fixture::build_fixture(
        Arc::new(peer_notices::tests::UnusedAgentApi),
        Hub::new(),
        "agents-conformance",
        Some(&url),
        None,
        &pins,
        Some(&inputs.join("catalog")),
    )
    .await;
    let state = &fixture.state;
    let report =
        crate::config::check_file(crate::config::Scope::Service, &inputs.join("service.toml"));
    state
        .service_config
        .reload(&report)
        .context("invalid Service configuration")?;
    let db = store(state)?;
    state.hub.load_settings(db.load_settings().await?);
    state
        .hub
        .restore_session_folders(db.load_session_folders().await?);
    startup(state).await;
    run(state).await?;
    Ok(())
}
