use super::*;

impl MachinePluginStore {
    pub fn new(state_dir: &Path, platform: Platform, architecture: String) -> Result<Self> {
        let root = crate::machine_state::canonical_root(state_dir)?;
        Self::from_state_root(&root, platform, architecture)
    }

    pub(crate) fn from_state_root(
        state_dir: &Path,
        platform: Platform,
        architecture: String,
    ) -> Result<Self> {
        let _ = rustls::crypto::ring::default_provider().install_default();
        // Validate writer policy and acquire the existing journal owner before
        // migrating Plugin directories or creating/touching Provider identity.
        let operations = operations::Journal::open(state_dir)?;
        let root = state_dir.join("plugins");
        let legacy_root = state_dir.join("providers");
        if legacy_root.is_dir() && !root.exists() {
            fs::rename(&legacy_root, &root).with_context(|| {
                format!(
                    "migrating legacy Provider generations into {}",
                    root.display()
                )
            })?;
        }
        let auth_root = state_dir.join("provider-auth");
        let auth_providers_root = auth_root.join("providers");
        for directory in [&root, &auth_root, &auth_providers_root] {
            crate::provider_account::prepare_private_directory(directory)?;
        }
        for directory in [&auth_providers_root, &auth_root, state_dir] {
            fs::File::open(directory)?.sync_all()?;
        }
        let encryption = MachineEncryptionIdentity::load_or_create(&auth_root.join("identity"))?;
        let store = Self {
            root,
            auth_base: auth_root.clone(),
            admissions: crate::account_admission::Admissions::new(&auth_root),
            account_id: crate::provider_account::ProviderAccountId::default(),
            auth_root,
            platform,
            architecture,
            encryption,
            lifecycle: std::sync::Arc::new(tokio::sync::Mutex::new(())),
            last_inventory: std::sync::Arc::new(parking_lot::Mutex::new(None)),
            native_observations: std::sync::Arc::default(),
            translation_slots: std::sync::Arc::default(),
            auth_candidates: std::sync::Arc::default(),
            refresh_probe_failures: std::sync::Arc::default(),
            antigravity_renewal_bypass: std::sync::Arc::default(),
            telemetry_export: std::sync::Arc::new(tokio::sync::Mutex::new(())),
            code_runtimes: std::sync::Arc::new(CodeRuntimeHost::default()),
            operations: std::sync::Arc::new(operations),
            runtime_proofs: std::sync::Arc::default(),
            runtime_checks: std::sync::Arc::default(),
            signed_contract_only: false,
            custody_changes: tokio::sync::watch::channel(()).0,
            revoking: std::sync::Arc::default(),
            device_config: std::sync::Arc::default(),
            browser_drain: std::sync::Arc::default(),
            worker_command: std::sync::Arc::default(),
            service_id: std::sync::Arc::default(),
            account_fence_gates: std::sync::Arc::default(),
            active_native_purges: std::sync::Arc::default(),
            native_purge_fences: std::sync::Arc::default(),
            legacy_sandbox: std::sync::Arc::new(account_sandbox::LegacySandboxEnv::default()),
            launch_portable_carry: std::sync::Arc::default(),
            launch_native_carry: std::sync::Arc::default(),
            #[cfg(test)]
            runtime_verifications: std::sync::Arc::new(AtomicU64::new(0)),
            #[cfg(test)]
            runtime_full_comparisons: std::sync::Arc::new(AtomicU64::new(0)),
            #[cfg(test)]
            last_translation: std::sync::Arc::default(),
        };
        // The journal owner is held and no login task has been admitted yet.
        store.recover_completed_auth_candidates()?;
        store.recover_native_retirements()?;
        // Private credential copies an interrupted read or reset left behind
        // go before the Machine accepts any work.
        store.remove_private_homes()?;
        Ok(store)
    }
}
