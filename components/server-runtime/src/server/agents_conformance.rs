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
    let actual = legacy(
        state,
        owner,
        &r.provider,
        r.account.as_deref(),
        r.preset.as_deref(),
    )
    .await;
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
        _ => anyhow::bail!("admission or lookup mismatch"),
    };
    let d = db
        .agent_revision(owner, &b.id, b.revision)
        .await?
        .context("missing_revision")?;
    let backend = legacy_backend(&r.provider).context("unknown_backend")?;
    let (runtime, _) = backend.split_once('.').context("invalid_backend")?;
    ensure!(
        b.provider == r.provider
            && b.account == account
            && b.preset == r.preset
            && d.runtime == runtime
            && d.backend_id == backend
            && d.account_id == account.as_str(),
        "binding mismatch"
    );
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
    ensure!(
        model == d.model && effort == d.effort,
        "model or effort mismatch"
    );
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
    for owner in db.agent_owners().await? {
        let mut refs = migration::references(state, &owner).await?;
        for session in db.legacy_agent_sessions(&owner).await? {
            let mut before = None;
            loop {
                let page = db.managed_calls(&session.id, before.as_deref()).await?;
                for call in &page {
                    let kind = if call.purpose.is_image() {
                        "image"
                    } else if let Some(input) =
                        db.managed_call_input(&session.id, &call.call_id).await?
                        && matches!(
                            input.conversation,
                            crate::managed_calls::Conversation::Continue { .. }
                        )
                    {
                        "continuation"
                    } else {
                        "mcp"
                    };
                    if let Some(account) = &call.provider_account_id {
                        refs.push(Reference::new(
                            kind,
                            &call.call_id,
                            &call.provider,
                            Some(account.as_str().to_owned()),
                            call.preset.clone(),
                        ));
                    }
                }
                if page.len() < 100 {
                    break;
                }
                before = page.last().map(|c| c.call_id.clone());
            }
        }
        for r in refs {
            checked += 1;
            if let Err(error) = compare(state, &owner, &r).await {
                mismatches += 1;
                eprintln!("{} {} {error}", r.kind, r.id);
            }
        }
    }
    eprintln!("Agent conformance checked {checked} references, {mismatches} mismatches");
    ensure!(checked > 0 && mismatches == 0, "Agent conformance failed");
    Ok(checked)
}

#[tokio::test]
async fn legacy_and_agent_resolution_match_for_every_reference_kind() -> Result<()> {
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let (id, account) = super::tests::seed(state, "codex").await?;
    assert_eq!(run(state).await?, 2);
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
    assert!(run(state).await.is_err());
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
