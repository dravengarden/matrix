//! Side-effect free auth validation, under the same guard as publication.
use super::*;

impl MachinePluginStore {
    fn offline_contract(&self, envelope: &SealedProviderAuth) -> Result<ProviderPackage> {
        let id = &envelope.provider_id;
        let matches = |p: &ProviderPackage| -> Result<bool> {
            Ok(p.package_schema == 2
                && p.manifest.id == *id
                && p.manifest.authentication.projection_schema == envelope.projection_schema
                && portable_contract::fingerprint(p)? == envelope.auth_contract_fingerprint)
        };
        // Retained generations are verified by the same path as normal launches.
        let generations = self.plugin_root(id).join("generations");
        if generations.try_exists()? {
            ensure!(
                generations.symlink_metadata()?.is_dir(),
                "invalid generation root"
            );
            for entry in fs::read_dir(generations)? {
                let entry = entry?;
                let name = entry.file_name().to_string_lossy().into_owned();
                if !is_generation_name(&name) {
                    continue;
                }
                ensure!(entry.file_type()?.is_dir(), "invalid retained generation");
                let (package, _) = self.package_for_generation(id, &format!("sha256:{name}"))?;
                if matches(&package)? {
                    return Ok(package);
                }
            }
        }
        // A legacy first-party contract can also be pinned by the running
        // Machine artifact. Never use the envelope itself as a contract.
        for (provider, source) in cowboy::first_party_sources::PROVIDER_SOURCES {
            if *provider != id {
                continue;
            }
            let author: cowboy_provider_sdk::StandardProviderSource = serde_json::from_str(source)?;
            let package = cowboy_provider_sdk::build_package(author.compile()?)?;
            if matches(&package)? {
                return Ok(package);
            }
        }
        anyhow::bail!("no verified legacy credential contract")
    }

    pub(super) fn preflight_auth(
        &self,
        envelope: &SealedProviderAuth,
        active: Option<&ProviderPackage>,
    ) -> Result<PreparedProviderAuth> {
        let pin = self.auth_base.join("service.pub");
        let signer = crate::machine_auth::validate_public_key(&envelope.service_public_key)?;
        if pin.try_exists()? {
            ensure!(
                pin.symlink_metadata()?.is_file()
                    && crate::machine_auth::validate_public_key(&fs::read_to_string(pin)?)?
                        == signer,
                "trusted signing key rotation requires re-enrollment"
            );
        }
        let provider = &envelope.provider_id;
        crate::provider_account::portable_credentials_allowed(&self.account_id, provider)
            .map_err(anyhow::Error::msg)?;
        ensure!(
            envelope.auth_generation > 0 && provider != "claude-code",
            "native_owned_credentials_required"
        );
        let offline;
        let package = if let Some(active) = active {
            active
        } else {
            offline = self.offline_contract(envelope)?;
            &offline
        };
        ensure!(
            package.package_schema == 2
                && package.manifest.id == *provider
                && package.manifest.authentication.projection_schema == envelope.projection_schema
                && portable_contract::fingerprint(package)? == envelope.auth_contract_fingerprint
                && !portable_contract::contract(package).methods.is_empty(),
            "portable authentication contract mismatch"
        );
        let native = self.native_profile_root(provider);
        if native.try_exists()? {
            ensure!(
                native.symlink_metadata()?.is_dir(),
                "invalid native credential evidence"
            );
            let generations = native.join("generations");
            let empty = generations.try_exists()?
                && generations.symlink_metadata()?.is_dir()
                && fs::read_dir(&generations)?.next().is_none()
                && !native.join("identity.json").try_exists()?;
            ensure!(
                empty || portable_contract::subscription_accounts(&package.manifest.authentication),
                "conflicting native credential lineage"
            );
        }
        let prepared = self.prepare_auth_inner(envelope, Some(package))?;
        Ok(
            if active.is_none() && matches!(prepared, PreparedProviderAuth::Apply(_)) {
                PreparedProviderAuth::NotInstalled
            } else {
                prepared
            },
        )
    }
}
