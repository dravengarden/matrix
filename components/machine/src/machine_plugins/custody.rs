//! Local credential custody is independent of Controller delivery policy.
use super::*;
use crate::provider_account::{MACHINE_PINNED_CUSTODY_PROVIDERS, ProviderAccountId};
use crate::provider_account::{PROVIDER_CUSTODY_REMOVED, SessionAgentKey};
use std::sync::Arc;

#[derive(Debug)]
struct CustodyRemoved;

impl std::fmt::Display for CustodyRemoved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(PROVIDER_CUSTODY_REMOVED)
    }
}

impl std::error::Error for CustodyRemoved {}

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
    // A credential generation can be restored. Its deleted session homes
    // cannot. Keep those identities outside the tree even across later wipes.
    fn ended_session_path(
        &self,
        provider: &str,
        account: &ProviderAccountId,
        key: &SessionAgentKey,
    ) -> PathBuf {
        let hash = Sha256::digest(key.session_id().as_bytes());
        self.auth_base
            .join("accounts")
            .join(account.as_str())
            .join(format!("ended-{provider}-{hash:x}-{}", key.agent_no()))
    }

    pub(crate) fn check_custody_session(
        &self,
        provider: &str,
        account: &ProviderAccountId,
        key: &SessionAgentKey,
    ) -> Result<()> {
        if MACHINE_PINNED_CUSTODY_PROVIDERS.contains(&provider)
            && !account.is_default()
            && self
                .ended_session_path(provider, account, key)
                .try_exists()?
        {
            return Err(CustodyRemoved.into());
        }
        Ok(())
    }

    pub(crate) fn retire_custody_sessions(
        &self,
        provider: &str,
        account: &ProviderAccountId,
        mut sessions: std::collections::HashSet<SessionAgentKey>,
    ) -> Result<std::collections::HashSet<SessionAgentKey>> {
        ensure!(
            MACHINE_PINNED_CUSTODY_PROVIDERS.contains(&provider) && !account.is_default(),
            "invalid custody scope"
        );
        let _guard = self.auth_candidates.lock();
        // Include dormant workers even when the resident broker restarted
        // before it could recover any Controller declarations.
        let scan = self.account_worker_exits_scan_locked(account, provider)?;
        ensure!(scan.errors.is_empty(), "worker exit scan incomplete");
        for exit in scan.exits {
            if exit.binding.is_some() && !exit.unlaunched {
                ensure!(exit.tree_exited, "worker exit unconfirmed");
                sessions.insert(exit.key());
            }
        }
        for key in &sessions {
            let path = self.ended_session_path(provider, account, key);
            let notice = crate::runtime_wire::Frame::ProviderCustodyRemoved {
                session_id: key.session_id().into(),
                agent_no: key.agent_no(),
                provider: provider.into(),
                account: account.clone(),
            };
            atomic_write(&path, &serde_json::to_vec(&notice)?, 0o600)?;
        }
        sync_directories(&[&self.auth_base.join("accounts").join(account.as_str())])?;
        Ok(sessions)
    }

    /// Replay only secret-free markers that match their account directory
    /// and hashed agent identity. No launch or credential tree is needed.
    pub(crate) fn custody_notices(&self) -> Result<Vec<crate::runtime_wire::Frame>> {
        use crate::runtime_wire::Frame;
        let mut notices = Vec::new();
        for scope in self.existing_auth_scopes()? {
            if scope.account_id.is_default() {
                continue;
            }
            for entry in fs::read_dir(&scope.auth_root)? {
                let entry = entry?;
                if !entry.file_name().to_string_lossy().starts_with("ended-")
                    || !entry.file_type()?.is_file()
                {
                    continue;
                }
                let Ok(notice @ Frame::ProviderCustodyRemoved { .. }) =
                    serde_json::from_slice(&fs::read(entry.path())?)
                else {
                    continue;
                };
                if let Frame::ProviderCustodyRemoved {
                    session_id,
                    agent_no,
                    provider,
                    account,
                } = &notice
                    && *agent_no > 0
                    && account == &scope.account_id
                    && MACHINE_PINNED_CUSTODY_PROVIDERS.contains(&provider.as_str())
                    && crate::managed_calls::valid_id(session_id)
                    && entry.path()
                        == self.ended_session_path(
                            provider,
                            account,
                            &SessionAgentKey::new(session_id, *agent_no),
                        )
                {
                    notices.push(notice);
                }
            }
        }
        Ok(notices)
    }

    // Validate both trees before either can receive plaintext. Reconciliation
    // may also rewrite older generations, including a canonical runtime home.
    pub(super) fn prepare_custody_projections(&self, provider: &str) -> Result<()> {
        use crate::provider_account::prepare_private_directory;
        if !MACHINE_PINNED_CUSTODY_PROVIDERS.contains(&provider) {
            return Ok(());
        }
        ensure!(!self.account_id.is_default(), "named_account_required");
        let root = self.prepare_provider_root(provider)?;
        for tree in ["runtime", "materialized"] {
            let directory = root.join(tree);
            prepare_private_directory(&directory)?;
            let generations = directory.join("generations");
            prepare_private_directory(&generations)?;
            for entry in fs::read_dir(generations)? {
                let entry = entry?;
                if entry.file_name().to_string_lossy().parse::<u64>().is_err() {
                    continue;
                }
                ensure!(entry.file_type()?.is_dir(), "invalid projection generation");
                let generation = entry.path();
                prepare_private_directory(&generation)?;
                prepare_private_directory(&generation.join("home"))?;
                for file in ["environment.json", "metadata.json"] {
                    match generation.join(file).symlink_metadata() {
                        Ok(meta) => ensure!(meta.is_file(), "invalid projection file"),
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => return Err(error.into()),
                    }
                }
            }
        }
        Ok(())
    }

    /// The signed manifest clears Pi and XDG overrides. The adapter then
    /// derives its state directory from this generation's HOME. Never follow
    /// an old runtime symlink into another account or a shared state tree.
    pub(super) fn prepare_pi_state(&self, home: &Path) -> Result<()> {
        let root = self.auth_provider_root("matrix-pi-anthropic");
        ensure!(!self.account_id.is_default(), "named_account_required");
        ensure_within(&root, home)?;
        let mut directory = root.clone();
        for part in home.strip_prefix(&root)?.components() {
            directory.push(part);
            ensure!(
                directory.symlink_metadata()?.is_dir(),
                "invalid Pi runtime home"
            );
        }
        for name in [".local", "state", "matrix-pi"] {
            directory.push(name);
            crate::provider_account::prepare_private_directory(&directory)?;
        }
        Ok(())
    }

    fn device_permits(&self, provider: &str) -> bool {
        self.device_config.get().is_some_and(|config| {
            config
                .get(&crate::config::schema::AUTH_PINNED_CUSTODY_ALLOWED)
                .iter()
                .any(|id| id == provider)
        })
    }

    pub(crate) fn verify_worker_contract(
        &self,
        launch: &crate::runtime_wire::StartSession,
    ) -> Result<()> {
        let (package, _) =
            self.package_for_generation(&launch.provider, &launch.provider_generation_digest)?;
        crate::machine_floor::worker_contract(&package.manifest, launch)?;
        ensure!(
            self.account_worker_binding_matches(launch)?,
            "machine_floor_worker_binding"
        );
        Ok(())
    }

    pub(super) fn floor_network(
        &self,
        package: &ProviderPackage,
    ) -> Result<Option<cowboy_provider_sdk::RuntimeNetworkPolicy>> {
        if crate::machine_floor::configured() {
            self.require_custody(&package.manifest.id)?;
        }
        crate::machine_floor::network(&package.manifest)
    }
    pub(crate) fn require_custody(&self, provider: &str) -> Result<()> {
        crate::machine_floor::check(provider)?;
        crate::machine_floor::p10_runtime::check_custody_operation(
            provider,
            &self.account_id,
            false,
        )?;
        ensure!(
            !MACHINE_PINNED_CUSTODY_PROVIDERS.contains(&provider)
                || (self.device_permits(provider) && !self.revoking.lock().contains(provider)),
            "pinned_custody_refused"
        );
        Ok(())
    }

    pub(crate) fn check_custody(&self, envelope: &SealedProviderAuth) -> Result<()> {
        if envelope.action == ProviderAuthAction::Wipe {
            return crate::machine_floor::p10_runtime::check_custody_operation(
                &envelope.provider_id,
                &self.account_id,
                true,
            );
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
            if self.device_permits(provider)
                && !crate::machine_floor::custody_denied(provider)
                && !self.revoking.lock().contains(provider)
            {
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
            let mut denied = false;
            loop {
                tokio::select! {
                    result = changes.changed() => if result.is_err(){return},
                    () = tokio::time::sleep(std::time::Duration::from_secs(1)), if crate::machine_floor::configured() => {
                        let current = MACHINE_PINNED_CUSTODY_PROVIDERS.iter().any(|id|crate::machine_floor::custody_denied(id));
                        if current == denied {if weak.strong_count()==0{return;} continue;}
                        denied=current;
                    }
                }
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

#[cfg(test)]
impl MachinePluginStore {
    pub(crate) fn install_floor_worker_fixture(
        &self,
        launch: &mut crate::runtime_wire::StartSession,
    ) {
        let source: cowboy_provider_sdk::StandardProviderSource = serde_json::from_str(
            include_str!("../../../../plugins/antigravity/provider.json"),
        )
        .unwrap();
        let package = cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap();
        launch.provider_generation_digest =
            super::native_profile::tests::install_test_antigravity_generation(self, &package, true);
        launch.provider = package.manifest.id;
        launch.provider_version = package.manifest.version;
        launch.provider_behavior = Some(package.manifest.runtime.behavior);
    }
}
