//! Resolve native authentication without consulting default-account replicas.
use crate::machine_protocol::PluginInventory;
use crate::provider_account::NativeProfileReceipt;
use cowboy_provider_sdk::{AuthExecutor, ProviderManifest};

pub fn resolve(
    profile: &NativeProfileReceipt,
    installed: &PluginInventory,
    manifest: &ProviderManifest,
    signed_in: Option<&ProviderManifest>,
) -> Result<u64, String> {
    if profile.account_id.is_default()
        || !manifest.authentication.native_accounts()
        || profile.generation == 0
    {
        return Err("native_account_required".into());
    }
    if profile.provider_id != installed.plugin_id
        || profile.provider_id != manifest.id
        || installed.plugin_version != manifest.version
    {
        return Err("native_provider_generation_mismatch".into());
    }
    let exact = profile.provider_version == installed.plugin_version
        && profile.generation_digest == installed.generation_digest;
    let source = if exact {
        manifest
    } else {
        signed_in
            .filter(|m| m.version == profile.provider_version && m.id == profile.provider_id)
            .ok_or("native_provider_generation_mismatch")?
    };
    if profile.auth_contract_fingerprint != source.compatibility.auth_contract_fingerprint {
        return Err("authentication_contract_mismatch".into());
    }
    let method = crate::provider_account::lineage::native_method(
        source,
        manifest,
        &profile.auth_contract_fingerprint,
        &profile.method,
    )
    .map_err(|error| {
        tracing::warn!(%error,"native credential lineage refused");
        "native_provider_generation_mismatch"
    })?;
    if method.native_identity.is_none()
        || !matches!(method.executor, AuthExecutor::CommandV1 { .. })
    {
        return Err("native_identity_verification_required".into());
    }
    super::validate_native_evidence(
        &profile.provider_id,
        &profile.account_id,
        method.native_identity.as_ref(),
        Some(&profile.identity),
    )
    .map_err(str::to_owned)?;
    Ok(profile.generation)
}
