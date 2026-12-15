//! Signed account method selection shared by Agent admission and registry writes.
use super::*;
use crate::provider_account::ProviderAccountId;
use crate::store::provider_accounts::agent_use::{
    AgentInitiatedUse, effective_agent_initiated_use,
};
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
    if manifest.backends.is_some() && provider != "matrix-pi" {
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

/// Pi is interactive-only even when the underlying subscription or stored
/// account policy allows agents. Keep the stored preference for other runtimes.
pub fn interactive_only(provider: &str) -> bool {
    provider == "matrix-pi" || provider.starts_with("matrix-pi-")
}

/// The effective agent-initiated-use policy of one concrete Account
/// (`req-ap7s01`): the owner's stored value, else the kind default. A stored
/// value that cannot be read fails closed.
pub async fn effective_agent_use(
    state: &AccountsState,
    owner: &str,
    provider: &str,
    account: &ProviderAccountId,
) -> AgentInitiatedUse {
    if interactive_only(provider) {
        return AgentInitiatedUse::Deny;
    }
    let manifest = account_manifest(state, provider).ok();
    let unified = provider == "matrix-pi";
    // Ambient native logins predate the named Account registry.
    if account.is_default() && !unified && !provider.starts_with("matrix-pi-") {
        return match manifest.as_ref().map(method) {
            None => AgentInitiatedUse::Allow,
            Some(Ok(m)) if m.kind == CredentialKind::Subscription => AgentInitiatedUse::Allow,
            _ => AgentInitiatedUse::Deny,
        };
    }
    let (Some(db), Some(manifest)) = (state.store.as_ref(), manifest) else {
        return AgentInitiatedUse::Deny;
    };
    match db.account_metadata(owner, account.as_str()).await {
        Ok(Some(row)) => {
            let methods: Vec<_> = if unified {
                manifest
                    .backends
                    .iter()
                    .flatten()
                    .filter(|b| b.available && b.vendor == row.vendor)
                    .flat_map(|b| b.methods.iter().cloned())
                    .collect()
            } else {
                if legacy_backend(provider)
                    .and_then(|b| b.split_once('.'))
                    .is_none_or(|(_, key)| key != row.vendor)
                {
                    return AgentInitiatedUse::Deny;
                }
                method(&manifest).into_iter().collect()
            };
            effective_agent_initiated_use(Some(&row), &methods)
        }
        Ok(None) => AgentInitiatedUse::Deny,
        Err(error) => {
            tracing::warn!(%error, "account metadata unreadable; agent-initiated use denied");
            AgentInitiatedUse::Deny
        }
    }
}

/// Make sure the Account's metadata row exists (projected from its signed
/// manifest) before a write that updates it.
pub async fn ensure(
    state: &AccountsState,
    owner: &str,
    id: &ProviderAccountId,
) -> Result<(), &'static str> {
    let unavailable = |error: anyhow::Error| {
        tracing::warn!(%error, account = id.as_str(), "account metadata unavailable");
        "unavailable"
    };
    let store = state.store.as_ref().ok_or("unavailable")?;
    let registry = store.provider_accounts(owner).await.map_err(unavailable)?;
    let account = registry
        .accounts
        .iter()
        .find(|a| &a.id == id)
        .ok_or("account_not_found")?;
    if store
        .account_metadata(owner, id.as_str())
        .await
        .map_err(unavailable)?
        .is_some()
    {
        return Ok(());
    }
    let manifest = account_manifest(state, &account.provider_id).map_err(unavailable)?;
    let method = method(&manifest).map_err(unavailable)?;
    persist(state, owner, id, &account.provider_id, &method)
        .await
        .map_err(unavailable)
}

pub fn group_method(
    state: &AccountsState,
    provider: &str,
) -> Option<crate::store::provider_accounts::identities::Method> {
    let manifest = account_manifest(state, provider).ok()?;
    let selected = method(&manifest).ok()?;
    Some(crate::store::provider_accounts::identities::Method {
        kind: selected.kind,
        schema: selected.credential_schema,
    })
}

pub(super) async fn reconcile_groups(state: &AccountsState, owner: &str) {
    let Some(store) = &state.store else { return };
    match store
        .backfill_account_groups(owner, |provider| group_method(state, provider))
        .await
    {
        Ok(report) if report.deferred + report.inconsistent > 0 => {
            tracing::warn!(?report, "account group reconciliation incomplete");
        }
        Ok(_) => {}
        Err(error) => {
            tracing::warn!(
                cause = group_failure(&error),
                "account group reconciliation failed"
            );
        }
    }
}

pub(super) async fn start_groups(state: &AccountsState) {
    let Some(store) = &state.store else { return };
    match store.agent_owners().await {
        Ok(owners) => {
            for owner in owners {
                reconcile_groups(state, &owner).await;
            }
        }
        Err(error) => {
            tracing::warn!(
                cause = group_failure(&error),
                "account group owner scan failed"
            );
        }
    }
}

// Do not put database diagnostics, registry JSON or credential content in logs.
pub(super) fn group_failure(error: &anyhow::Error) -> &'static str {
    if error.is::<serde_json::Error>() {
        "invalid_registry"
    } else {
        "store_failure"
    }
}
