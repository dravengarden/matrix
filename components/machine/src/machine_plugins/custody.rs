//! Local credential custody is independent of Controller delivery policy.
use super::*;
use crate::provider_account::{MACHINE_PINNED_CUSTODY_PROVIDERS, ProviderAccountId};
use std::sync::Arc;

/// A removed replica retains only its transition identity, never its payload.
#[derive(serde::Serialize, serde::Deserialize, PartialEq)]
struct Fence {
    generation: u64,
    action: ProviderAuthAction,
    fingerprint: String,
    projection: String,
}

impl From<&SealedProviderAuth> for Fence {
    fn from(value: &SealedProviderAuth) -> Self {
        Self {
            generation: value.auth_generation,
            action: value.action.clone(),
            fingerprint: value.auth_contract_fingerprint.clone(),
            projection: value.projection_schema.clone(),
        }
    }
}

impl MachinePluginStore {
    fn device_permits(&self, provider: &str) -> bool {
        self.device_config.get().is_some_and(|config| {
            config
                .get(&crate::config::schema::AUTH_PINNED_CUSTODY_ALLOWED)
                .iter()
                .any(|id| id == provider)
        })
    }

    pub(crate) fn require_custody(&self, provider: &str) -> Result<()> {
        ensure!(
            !MACHINE_PINNED_CUSTODY_PROVIDERS.contains(&provider)
                || (self.device_permits(provider) && !self.revoking.lock().contains(provider)),
            "pinned_custody_refused"
        );
        Ok(())
    }

    pub(crate) fn check_custody(&self, envelope: &SealedProviderAuth) -> Result<()> {
        if envelope.action == ProviderAuthAction::Wipe {
            return Ok(());
        }
        self.require_custody(&envelope.provider_id)
    }

    fn fence_path(&self, provider: &str) -> PathBuf {
        self.auth_root.join(format!("custody-{provider}.json"))
    }

    fn custody_fence(&self, provider: &str) -> Result<Option<Fence>> {
        match fs::read(self.fence_path(provider)) {
            Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub(super) fn check_removed_generation(&self, incoming: &SealedProviderAuth) -> Result<()> {
        if MACHINE_PINNED_CUSTODY_PROVIDERS.contains(&incoming.provider_id.as_str())
            && let Some(previous) = self.custody_fence(&incoming.provider_id)?
        {
            ensure!(
                incoming.auth_generation >= previous.generation,
                "stale Service auth generation"
            );
            ensure!(
                incoming.auth_generation > previous.generation || previous == Fence::from(incoming),
                "conflicting Service auth envelope for the current generation"
            );
        }
        Ok(())
    }

    pub(super) fn observe_custody(
        &self,
        observations: &mut ProviderAuthRefreshObservations,
    ) -> Result<()> {
        for &provider in MACHINE_PINNED_CUSTODY_PROVIDERS {
            if let Some(fence) = self.custody_fence(provider)?
                && fence.action == ProviderAuthAction::Apply
                && self.latest_auth_envelope(provider)?.is_none()
            {
                observations.removals.push((
                    self.account_id.clone(),
                    provider.into(),
                    fence.generation,
                    self.require_custody(provider).is_ok(),
                ));
            }
        }
        Ok(())
    }

    fn remove_custody(&self, provider: &str) -> Result<()> {
        let _auth = self.auth_candidates.lock();
        if let Some(current) = self.latest_auth_envelope(provider)? {
            self.check_removed_generation(&current)?;
            atomic_write(
                &self.fence_path(provider),
                &serde_json::to_vec(&Fence::from(&current))?,
                0o600,
            )?;
            sync_directories(&[&self.auth_root])?;
        }
        remove_projection::remove(&self.auth_provider_root(provider))?;
        sync_directories(&[&self.auth_watch_root()])
    }

    pub fn use_device_config(&self, config: crate::config::Handle) -> Result<()> {
        ensure!(
            self.device_config.set(config).is_ok(),
            "Device configuration already attached"
        );
        Ok(())
    }

    // Fence first, including across stop retries and a concurrent re-enable.
    // Never wait for workers while holding a replica or launch lock.
    async fn enforce_custody<F, Fut>(&self, drain: &F) -> Result<()>
    where
        F: Fn(&'static str, ProviderAccountId) -> Fut,
        Fut: std::future::Future<Output = Result<()>>,
    {
        for &provider in MACHINE_PINNED_CUSTODY_PROVIDERS {
            if self.device_permits(provider) && !self.revoking.lock().contains(provider) {
                continue;
            }
            self.revoking.lock().insert(provider);
            let scopes = {
                let _lifecycle = self.lock_lifecycle_owned().await;
                self.existing_auth_scopes()?
            };
            let mut failures = Vec::new();
            for scope in scopes {
                if !scope.auth_provider_root(provider).try_exists()? {
                    continue;
                }
                if let Err(error) = scope.drain_and_remove(provider, drain).await {
                    failures.push(error);
                }
            }
            ensure!(
                failures.is_empty(),
                "custody cleanup incomplete: {failures:?}"
            );
            self.revoking.lock().remove(provider);
        }
        Ok(())
    }

    async fn drain_and_remove<F, Fut>(&self, provider: &'static str, drain: &F) -> Result<()>
    where
        F: Fn(&'static str, ProviderAccountId) -> Fut,
        Fut: std::future::Future<Output = Result<()>>,
    {
        let mut guards = None;
        if !self.account_id.is_default() {
            let account = self.lock_account_fence_gate(&self.account_id).await;
            drain(provider, self.account_id.clone()).await?;
            guards = Some((
                account,
                self.cancel_and_drain_translation(&self.account_id).await?,
                self.native_observation_guard().await,
            ));
        }
        let lifecycle = self.lock_lifecycle_owned().await;
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            let _guards = guards;
            let _lifecycle = lifecycle;
            store.remove_custody(provider)
        })
        .await?
    }

    pub(crate) async fn watch_custody<F, Fut>(self: &Arc<Self>, drain: F) -> Result<()>
    where
        F: Fn(&'static str, ProviderAccountId) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Result<()>> + Send,
    {
        let Some(config) = self.device_config.get() else {
            return Ok(());
        };
        let mut changes = config.subscribe_live_changes();
        self.enforce_custody(&drain).await?;
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            while changes.changed().await.is_ok() {
                loop {
                    let Some(store) = weak.upgrade() else { return };
                    match store.enforce_custody(&drain).await {
                        Ok(()) => {
                            store.custody_changes.send_replace(());
                            break;
                        }
                        Err(error) => {
                            tracing::error!(%error, "Credential custody cleanup failed; retrying");
                        }
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                }
            }
        });
        Ok(())
    }
}
