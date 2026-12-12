//! Local credential custody is independent of Controller delivery policy.
use super::*;
use crate::provider_account::MACHINE_PINNED_CUSTODY_PROVIDERS;
use std::sync::Arc;

impl MachinePluginStore {
    fn custody_allowed(&self, provider: &str) -> bool {
        !MACHINE_PINNED_CUSTODY_PROVIDERS.contains(&provider)
            || self.device_config.get().is_some_and(|config| {
                config
                    .get(&crate::config::schema::AUTH_PINNED_CUSTODY_ALLOWED)
                    .iter()
                    .any(|id| id == provider)
            })
    }

    pub(super) fn check_custody(&self, envelope: &SealedProviderAuth) -> Result<()> {
        ensure!(
            envelope.action == ProviderAuthAction::Wipe
                || self.custody_allowed(&envelope.provider_id),
            "pinned_custody_refused"
        );
        Ok(())
    }

    // Lifecycle excludes replica publication and auth_candidates excludes launch
    // reservations. Remove the whole provider tree, including historical copies.
    fn wipe_disallowed(&self) -> Result<()> {
        let _auth = self.auth_candidates.lock();
        for provider in MACHINE_PINNED_CUSTODY_PROVIDERS {
            if self.custody_allowed(provider) {
                continue;
            }
            for scope in self.existing_auth_scopes()? {
                remove_projection::remove(&scope.auth_provider_root(provider))?;
                sync_directories(&[&scope.auth_watch_root()])?;
            }
        }
        Ok(())
    }

    pub fn use_device_config(self: &Arc<Self>, config: crate::config::Handle) -> Result<()> {
        let mut changes = config.subscribe_live_changes();
        let _lifecycle = self
            .lifecycle
            .try_lock()
            .context("Device configuration must precede plugin work")?;
        ensure!(
            self.device_config.set(config).is_ok(),
            "Device configuration already attached"
        );
        self.wipe_disallowed()?;
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            while changes.changed().await.is_ok() {
                loop {
                    let Some(store) = weak.upgrade() else { return };
                    let lifecycle = store.lock_lifecycle_owned().await;
                    match tokio::task::spawn_blocking(move || {
                        let _lifecycle = lifecycle;
                        store.wipe_disallowed()
                    })
                    .await
                    {
                        Ok(Ok(())) => break,
                        result => {
                            tracing::error!(?result, "Credential custody cleanup failed; retrying");
                        }
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                }
            }
        });
        Ok(())
    }
}
