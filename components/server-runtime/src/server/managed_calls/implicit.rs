//! Managed choices carry a signed preset id or serialized option values.
//! Resolve those against the selected generation separately from Agent identity.
use crate::server::{AppState, agent_tools, agents};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) fn values(
    state: &AppState,
    provider: &str,
    preset: &str,
    (version, digest): (&str, &str),
    review: bool,
) -> Result<BTreeMap<String, Value>, &'static str> {
    // Reviews run only signed presets: a custom value map never passed the
    // reviewer selection, even when each key appears in some signed preset.
    if review && agent_tools::custom_values(preset).is_some() {
        return Err("review_model_not_allowed");
    }
    let presets = state
        .provider_catalog
        .package(provider, version, digest)
        .map(|package| package.manifest.configuration.presets)
        .ok_or("preset_unavailable")?;
    let values: std::collections::BTreeMap<String, serde_json::Value> =
        if let Some(custom) = agent_tools::custom_values(preset) {
            // A custom choice may set only the options this generation's
            // presets set; the managed worker refuses any other.
            if custom.len() != preset.split(';').count()
                || !custom.keys().all(|id| {
                    presets
                        .iter()
                        .any(|candidate| candidate.values.contains_key(id))
                })
            {
                return Err("preset_unavailable");
            }
            custom
                .into_iter()
                .map(|(id, value)| (id, json!(value)))
                .collect()
        } else {
            presets
                .into_iter()
                .find(|candidate| candidate.id == *preset)
                .ok_or("preset_unavailable")?
                .values
                .into_iter()
                .map(|(id, value)| (id, json!(value)))
                .collect()
        };
    let model = values.get("model").and_then(Value::as_str);
    if !super::selection::managed_call_model_allowed(provider, model) {
        return Err("preset_unavailable");
    }
    Ok(values)
}

pub(super) async fn binding(
    state: &AppState,
    owner: &str,
    provider: &str,
    account: &str,
    preset: &str,
    generation: (&str, &str),
    review: bool,
) -> Result<agents::Binding, &'static str> {
    let options = values(state, provider, preset, generation, review)?;
    if !preset.starts_with("custom:") {
        match agents::legacy(state, owner, provider, Some(account), Some(preset)).await {
            Ok(b) => return Ok(b),
            Err("agent_not_found") => {}
            Err(e) => return Err(e),
        }
    }
    // Only a missing selector permits fallback. Never recover from conflicts,
    // account refusal or an ambiguous legacy selector by trying another Agent.
    let mut base = agents::policy::implicit_selector(state, owner, provider, account, None)
        .await
        .map_err(|e| match e.as_str() {
            "ambiguous_legacy_target" => "ambiguous_legacy_target",
            _ => "agent_not_found",
        })?;
    let db = state.store.as_ref().ok_or("unavailable")?;
    let d = db
        .agent_revision(owner, &base.id, base.revision)
        .await
        .map_err(agents::refusal("unavailable"))?
        .ok_or("agent_not_found")?;
    // Generated heads from before overrides were exposed carry no flag; like
    // the session picker, read an untouched one as allowing them.
    let allowed = match d.override_policy.get("allow_session_override") {
        Some(flag) => flag == &Value::Bool(true),
        None => agents::untouched(db, owner, &base.id, base.revision).await?,
    };
    if !allowed || d.account_id != account {
        return Err("override_denied");
    }
    base.preset = Some(preset.to_owned());
    base.pair = Some((
        options.get("model").cloned().unwrap_or(d.model),
        options.get("reasoning_effort").cloned().unwrap_or(d.effort),
    ));
    Ok(base)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{capability_exposure::test_support::OWNER_ID, peer_notices};
    #[tokio::test]
    async fn policy_profiles_default_only_account_admits_managed_overlays() -> anyhow::Result<()> {
        let fixture = peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let (id, account) = agents::tests_support::seed(state, "codex").await?;
        let (version, digest, package) = state.provider_catalog.latest_package("codex").unwrap();
        let generation = (version.as_str(), digest.as_str());
        let signed = package
            .manifest
            .configuration
            .presets
            .iter()
            .find(|p| !p.is_default)
            .unwrap();
        let custom = format!(
            "custom:model={};reasoning_effort=high",
            signed.values["model"]
        );
        for preset in [&signed.id, &custom] {
            let b = binding(
                state, OWNER_ID, "codex", &account, preset, generation, false,
            )
            .await
            .unwrap();
            assert_eq!(b.id, id);
            assert_eq!(b.preset.as_ref(), Some(preset));
            assert_eq!(b.pair.unwrap().0, json!(signed.values["model"]));
        }
        for invalid in [
            "custom:unsupported=1",
            "custom:model=a;model=b",
            "unknown-signed-preset",
        ] {
            assert!(
                binding(
                    state, OWNER_ID, "codex", &account, invalid, generation, false
                )
                .await
                .is_err()
            );
        }
        assert!(
            binding(
                state, OWNER_ID, "codex", &account, &custom, generation, true
            )
            .await
            .is_err()
        );
        let db = state.store.as_ref().unwrap();
        let mut head = db.agent(OWNER_ID, &id).await?.unwrap();
        head.definition
            .override_policy
            .remove("allow_session_override");
        db.revise_agent(OWNER_ID, &id, 1, &head.name, &head.definition, false)
            .await?;
        for preset in [&signed.id, &custom] {
            assert_eq!(
                binding(
                    state, OWNER_ID, "codex", &account, preset, generation, false
                )
                .await
                .unwrap_err(),
                "override_denied"
            );
        }
        Ok(())
    }
}
