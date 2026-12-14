//! Per-request read snapshot shared across `list_value` accounts and the
//! `Reset -> Usage` fallback in one advisory read. Mutation/refresh paths build
//! a fresh snapshot at each admission boundary.

use super::*;
use crate::provider_account::ProviderAccountId;
use crate::store::provider_accounts::logins::NativeCompletion;
use std::collections::HashMap;

type NativeLoginEntry = (Option<(String, NativeCompletion)>, bool);

fn store_unavailable(context: &'static str, error: anyhow::Error) -> &'static str {
    tracing::warn!(context, error = %error, "provider account usage snapshot read failed");
    "unavailable"
}

#[derive(Default)]
pub(super) struct UsageReadSnapshot {
    pub(super) registry: Option<crate::store::provider_accounts::Registry>,
    machines: Option<Vec<crate::store::MachineRecord>>,
    machine_keys: HashMap<String, Option<String>>,
    native_logins: HashMap<(String, String), NativeLoginEntry>,
    observed: HashMap<(String, String), bool>,
}

impl UsageReadSnapshot {
    pub(super) fn with_registry(registry: crate::store::provider_accounts::Registry) -> Self {
        Self {
            registry: Some(registry),
            ..Self::default()
        }
    }

    pub(super) async fn registry(
        &mut self,
        store: &crate::store::Store,
        owner: &str,
    ) -> Result<&crate::store::provider_accounts::Registry, &'static str> {
        if self.registry.is_none() {
            self.registry = Some(
                store
                    .provider_accounts(owner)
                    .await
                    .map_err(|error| store_unavailable("provider_accounts", error))?,
            );
        }
        Ok(self.registry.as_ref().expect("registry loaded"))
    }

    pub(super) async fn machines(
        &mut self,
        store: &crate::store::Store,
    ) -> Result<&[crate::store::MachineRecord], &'static str> {
        if self.machines.is_none() {
            self.machines = Some(
                store
                    .list_machines()
                    .await
                    .map_err(|error| store_unavailable("list_machines", error))?,
            );
        }
        Ok(self.machines.as_deref().expect("machines loaded"))
    }

    async fn machine_key(
        &mut self,
        store: &crate::store::Store,
        machine_id: &str,
    ) -> Result<Option<&str>, &'static str> {
        if !self.machine_keys.contains_key(machine_id) {
            let key = store
                .machine_encryption_public_key(machine_id)
                .await
                .map_err(|error| store_unavailable("machine_encryption_public_key", error))?;
            self.machine_keys.insert(machine_id.to_owned(), key);
        }
        Ok(self.machine_keys.get(machine_id).and_then(Option::as_deref))
    }

    pub(super) async fn native_login(
        &mut self,
        store: &crate::store::Store,
        owner: &str,
        id: &ProviderAccountId,
        machine_id: &str,
    ) -> Result<(Option<(String, NativeCompletion)>, bool), &'static str> {
        let key = (id.as_str().to_owned(), machine_id.to_owned());
        if let Some(entry) = self.native_logins.get(&key) {
            return Ok(entry.clone());
        }
        let login = store
            .native_login_for_session(owner, id, machine_id)
            .await
            .map_err(|error| store_unavailable("native_login_for_session", error))?;
        let pending = if login.is_none() {
            store
                .native_login_pending(owner, id, machine_id)
                .await
                .unwrap_or(false)
        } else {
            false
        };
        let entry = (login, pending);
        self.native_logins.insert(key, entry.clone());
        Ok(entry)
    }
}

/// Advisory projection only. The dispatch/commit paths recheck this scope in
/// their admission transaction; ordinary reads never acquire its write locks.
pub(super) async fn observes_binding(
    store: &crate::store::Store,
    snapshot: &mut UsageReadSnapshot,
    owner: &str,
    operation: &str,
    completion: &NativeCompletion,
    account: &crate::store::provider_accounts::Account,
    revision: i64,
) -> Result<bool, &'static str> {
    let cache_key = (account.id.as_str().to_owned(), operation.to_owned());
    if let Some(&cached) = snapshot.observed.get(&cache_key) {
        return Ok(cached);
    }
    let receipt = store
        .provider_login_receipt(owner, operation)
        .await
        .map_err(|error| store_unavailable("provider_login_receipt", error))?;
    let key = snapshot.machine_key(store, &completion.machine_id).await?;
    let ok = receipt.as_ref().is_some_and(|receipt| {
        !receipt.cancel_requested
            && receipt.dispatch_rejection.is_none()
            && receipt.native_logout.is_none()
            && receipt.native_completion.as_ref() == Some(completion)
            && receipt
                .native_binding_revision
                .is_some_and(|bound| account.admits_binding(bound, revision))
    }) && key.is_some_and(|key| {
        crate::admin::hex_sha256(key.as_bytes()) == completion.recipient_fingerprint
    }) && completion
        .profile
        .identity
        .fingerprint(&account.provider_id)
        .is_ok_and(|fingerprint| account.identity_fingerprint.as_ref() == Some(&fingerprint));
    snapshot.observed.insert(cache_key, ok);
    Ok(ok)
}
