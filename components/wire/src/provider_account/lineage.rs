//! Compare credentials without changing the signed source or its generation.
use super::NativeIdentity;
use anyhow::{Context as _, Result, ensure};
use cowboy_provider_sdk::{
    AuthMethod, AuthenticationContract, NativeIdentityRecipe, ProviderManifest, RuntimeContract,
    backend::{Custody, legacy_backend},
    fingerprint_json,
};
use sha2::{Digest as _, Sha256};

impl NativeIdentity {
    pub fn fingerprint_at(
        &self,
        version: i64,
        scope: &str,
        recipe: &NativeIdentityRecipe,
    ) -> Result<String> {
        ensure!(!scope.is_empty(), "identity scope is missing");
        let legacy = self.fingerprint(scope).map_err(anyhow::Error::msg)?;
        match version {
            1 => Ok(legacy),
            2 => {
                let NativeIdentityRecipe::FreshLoginJsonV1 { authority, .. } = recipe else {
                    anyhow::bail!("unverified identity")
                };
                ensure!(authority == &self.authority, "identity authority mismatch");
                let encoded = serde_json::to_vec(&(
                    "cowboy-native-account-v2",
                    scope,
                    &self.authority,
                    &self.subject,
                    &self.tenant,
                ))?;
                Ok(format!("{:x}", Sha256::digest(encoded)))
            }
            _ => anyhow::bail!("unknown identity version"),
        }
    }
}

fn layout(
    auth: &AuthenticationContract,
    runtime: &RuntimeContract,
    method: &AuthMethod,
) -> Result<String> {
    fingerprint_json(&(
        &auth.credential_files,
        &auth.environment_projection,
        &auth.projection_schema,
        &method.executor,
        &method.required_bundle_keys,
        &method.native_identity,
        &method.native_logout,
        &runtime.entrypoint,
        &runtime.environment,
        &runtime.remove_environment,
        &runtime.remove_environment_prefixes,
        &runtime.isolation,
        &runtime.network,
    ))
}

fn signed_auth(manifest: &ProviderManifest) -> Result<()> {
    let digest = Sha256::digest(serde_json::to_vec(&manifest.authentication)?);
    ensure!(
        format!("sha256:{digest:x}") == manifest.compatibility.auth_contract_fingerprint,
        "signed authentication fingerprint mismatch"
    );
    Ok(())
}

/// The caller authenticates the retained release by digest before this comparison.
pub fn native_method<'a>(
    source: &'a ProviderManifest,
    target: &'a ProviderManifest,
    receipt: &str,
    id: &str,
) -> Result<&'a AuthMethod> {
    ensure!(
        source.id == target.id && source.compatibility.auth_contract_fingerprint == receipt,
        "native source fingerprint mismatch"
    );
    let original = source
        .authentication
        .methods
        .iter()
        .find(|m| m.id == id)
        .context("native source method missing")?;
    ensure!(original.native_identity.is_some(), "native recipe missing");
    if source.authentication.schema_version == target.authentication.schema_version {
        ensure!(
            super::native_release_compatible(source, target),
            "native authentication changed"
        );
        return target
            .authentication
            .methods
            .iter()
            .find(|m| m.id == id)
            .context("native target method missing");
    }
    signed_auth(source)?;
    signed_auth(target)?;
    ensure!(
        source.authentication.schema_version == 1 && target.authentication.schema_version == 2,
        "unsupported native carry"
    );
    let backend = target.backend(legacy_backend(&source.id).context("no legacy backend")?)?;
    let digest = layout(&source.authentication, &source.runtime, original)?;
    let mut selected = None;
    for candidate in &backend.projection.methods {
        if !backend.methods.iter().any(|m| {
            m.id == candidate.id
                && m.credential_schema == source.authentication.portable_schema
                && (m.custody == Custody::MachineNative
                    || source.id == "antigravity" && m.custody == Custody::Portable)
        }) {
            continue;
        }
        if layout(&backend.projection, &backend.runtime, candidate)? == digest {
            ensure!(
                selected.replace(candidate).is_none(),
                "ambiguous native method alias"
            );
        }
    }
    selected.context("incompatible native layout")
}
