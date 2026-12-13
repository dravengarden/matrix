//! Signed account method selection shared by Agent admission and registry writes.
use super::*;
use crate::provider_account::ProviderAccountId;
use anyhow::ensure;
use cowboy_provider_sdk::{
    ProviderManifest,
    backend::{BackendMethod, CredentialKind, Custody, legacy_backend},
};

pub fn account_manifest(state: &AccountsState, provider: &str) -> Result<ProviderManifest> {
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

pub fn pinned_subscription(method: &BackendMethod) -> bool {
    method.kind == CredentialKind::Subscription
        && method.custody == Custody::MachineNative
        && method.requires_host_placement_pin
}

pub fn method(m: &ProviderManifest) -> Result<BackendMethod> {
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

pub async fn persist(
    state: &AccountsState,
    owner: &str,
    id: &ProviderAccountId,
    provider: &str,
    method: &BackendMethod,
) -> Result<()> {
    let (_, vendor) = legacy_backend(provider)
        .and_then(|b| b.split_once('.'))
        .context("unknown_backend")?;
    state
        .store
        .as_ref()
        .context("unavailable")?
        .backfill_account_metadata(owner, id, provider, method, vendor)
        .await
}

// A failed projection must not turn a committed operation into a retry of
// the underlying effect. Startup reconciles from the durable registry.
pub(super) async fn refresh(
    state: &AccountsState,
    owner: &str,
    id: &ProviderAccountId,
    provider: &str,
) {
    let result: Result<()> = async {
        let manifest = account_manifest(state, provider)?;
        persist(state, owner, id, provider, &method(&manifest)?).await
    }
    .await;
    if let Err(error) = result {
        tracing::warn!(%owner, account = id.as_str(), %error, "account metadata refresh failed");
    }
}
