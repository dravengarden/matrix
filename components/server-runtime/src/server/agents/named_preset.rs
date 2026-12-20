//! Agents for signed presets a caller names before any session used them.
//! Startup translation registers one for every preset already in use; a
//! preset named for the first time gets the same generated Agent here.
use super::{migration::Reference, *};
use crate::server::codex_models;

/// Resolve `provider` and `preset`, registering the signed preset's generated
/// Agent when none covers it yet.
pub async fn named_preset(
    state: &AppState,
    owner: &str,
    provider: &str,
    account: Option<&str>,
    preset: Option<&str>,
) -> Result<Binding, &'static str> {
    match (
        legacy(state, owner, provider, account, preset).await,
        preset,
    ) {
        (Err("agent_not_found"), Some(preset)) => {
            register(state, owner, provider, account, preset).await?;
            legacy(state, owner, provider, account, Some(preset)).await
        }
        (result, _) => result,
    }
}

async fn register(
    state: &AppState,
    owner: &str,
    provider: &str,
    account: Option<&str>,
    preset: &str,
) -> Result<(), &'static str> {
    const MISSING: &str = "agent_not_found";
    let db = state.store.as_ref().ok_or("unavailable")?;
    let explicit = account.map(str::parse).transpose()?;
    let account =
        provider_accounts::resolve_for_create(&state.accounts, owner, provider, explicit.as_ref())
            .await?;
    let reference = Reference::new(
        "preset",
        preset,
        provider,
        Some(account.as_str().to_owned()),
        Some(preset.to_owned()),
    );
    let registry = db
        .provider_accounts(owner)
        .await
        .map_err(refusal("unavailable"))?;
    // Only a signed preset of the current Provider release resolves.
    let (key, fields) = reference
        .resolve(state, &registry)
        .map_err(refusal(MISSING))?;
    if provider == "codex"
        && (codex_models::retired_preset_id(preset)
            || fields
                .model
                .as_str()
                .is_some_and(codex_models::retired_model))
    {
        return Err(codex_models::RETIRED_CODE);
    }
    let full = reference.preset.as_deref();
    let definition =
        catalog::definition(state, &fields, full).map_err(refusal("preset_unavailable"))?;
    // An archived Agent keeps its selector: archiving it was intentional. The
    // caller's second lookup refuses it and finds a concurrent registration.
    let selector = catalog::legacy_selector(&definition);
    let rows = db
        .legacy_agents(owner)
        .await
        .map_err(refusal("unavailable"))?;
    if rows
        .iter()
        .any(|(_, a)| catalog::legacy_selector(&a.definition) == selector)
        || db
            .generated_agent_id(owner, &key)
            .await
            .map_err(refusal("unavailable"))?
            .is_some()
    {
        return Ok(());
    }
    agent_initiated_allowed(
        &state.accounts,
        owner,
        provider,
        &account,
        CallerKind::AgentInitiated,
    )
    .await
    .map_err(|denied| denied.code)?;
    // A generated Agent carries no restrictions, so it may only stand beside a
    // default the owner left untouched. A customized default keeps its limits.
    let base = policy::implicit_selector(state, owner, provider, account.as_str(), None)
        .await
        .map_err(refusal(MISSING))?;
    if !untouched(db, owner, &base.id, base.revision).await? {
        return Err("override_denied");
    }
    let mut names = db
        .agents(owner)
        .await
        .map_err(refusal("unavailable"))?
        .into_iter()
        .map(|(_, a)| a.name)
        .collect();
    if let Err(error) =
        migration::insert_generated(db, owner, &key, &definition, &mut names, provider, full).await
    {
        // Either a concurrent caller registered the same key or the write
        // failed; the second lookup decides.
        tracing::debug!(%error, "preset Agent registration lost a race or failed");
    }
    Ok(())
}

/// Whether this is a generated Agent nobody has edited.
pub async fn untouched(
    db: &Store,
    owner: &str,
    id: &str,
    revision: i64,
) -> Result<bool, &'static str> {
    Ok(revision == 1
        && db
            .generated_agent_ids(owner)
            .await
            .map_err(refusal("unavailable"))?
            .iter()
            .any(|generated| generated == id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{capability_exposure::test_support::OWNER_ID, peer_notices};

    fn variant(state: &AppState) -> ConfigurationPreset {
        catalog::manifest(state, "codex")
            .unwrap()
            .configuration
            .presets
            .into_iter()
            .find(|p| p.id == "astra-6-3-max")
            .unwrap()
    }

    #[tokio::test]
    async fn a_signed_preset_named_first_time_gets_one_generated_agent() -> Result<()> {
        let fixture = peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let (base, account) = tests_support::seed(state, "codex").await?;
        let preset = variant(state);
        let db = store(state)?;
        let before = db.agents(OWNER_ID).await?.len();
        let name =
            |p: &'static str| named_preset(state, OWNER_ID, "codex", Some(&account), Some(p));
        let (one, two) = tokio::join!(name("astra-6-3-max"), name("codex/astra-6-3-max"));
        let (one, two) = (one.unwrap(), two.unwrap());
        assert_ne!(one.id, base);
        assert_eq!(one.id, two.id);
        assert_eq!(one.preset.as_deref(), Some("codex/astra-6-3-max"));
        assert_eq!(one.pair, Some(catalog::pair(&preset)));
        assert_eq!(db.agents(OWNER_ID).await?.len(), before + 1);
        for (refused, code) in [
            ("sol-6-2-max", "agent_not_found"),
            ("no-such-preset", "agent_not_found"),
            ("custom:model=gpt-6.3-astra", "agent_not_found"),
        ] {
            assert_eq!(name(refused).await.unwrap_err(), code, "{refused}");
        }
        assert_eq!(db.agents(OWNER_ID).await?.len(), before + 1);
        Ok(())
    }

    #[tokio::test]
    async fn an_archived_preset_or_customized_default_is_not_bypassed() -> Result<()> {
        let fixture = peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let (base, account) = tests_support::seed(state, "codex").await?;
        let db = store(state)?;
        let max = || {
            named_preset(
                state,
                OWNER_ID,
                "codex",
                Some(&account),
                Some("astra-6-3-max"),
            )
        };
        let made = max().await.unwrap();
        let head = db.agent(OWNER_ID, &made.id).await?.unwrap();
        db.revise_agent(OWNER_ID, &made.id, 1, &head.name, &head.definition, true)
            .await?;
        assert_eq!(max().await.unwrap_err(), "agent_not_found");

        let mut head = db.agent(OWNER_ID, &base).await?.unwrap();
        head.definition
            .override_policy
            .insert("allow_session_override".into(), Value::Bool(false));
        db.revise_agent(OWNER_ID, &base, 1, &head.name, &head.definition, false)
            .await?;
        let other = named_preset(
            state,
            OWNER_ID,
            "codex",
            Some(&account),
            Some("astra-6-3-ultra"),
        );
        assert_eq!(other.await.unwrap_err(), "override_denied");
        Ok(())
    }
}
