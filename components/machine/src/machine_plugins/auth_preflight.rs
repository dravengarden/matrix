//! Side-effect free auth validation, under the same guard as publication.
use super::*;

impl MachinePluginStore {
    pub(super) fn retired_replica(envelope: &SealedProviderAuth) -> bool {
        envelope.action == ProviderAuthAction::Apply
            && crate::provider_account::portable_credentials_allowed(
                &envelope.account_id,
                &envelope.provider_id,
            )
            .is_err()
    }

    /// A retained portable Apply can outlive its custody policy. Keep the
    /// original bytes and generation for wipe ordering, never rematerialize it.
    pub(super) fn installation_replica(
        &self,
        provider: &str,
    ) -> Result<Option<SealedProviderAuth>> {
        let replica = self.latest_auth_envelope(provider)?;
        if replica.as_ref().is_some_and(Self::retired_replica) {
            tracing::warn!(
                provider,
                account = self.account_id.as_str(),
                "ignoring retired portable replica during Plugin activation"
            );
            return Ok(None);
        }
        Ok(replica)
    }

    pub(super) fn prepared_identity(
        package: &ProviderPackage,
        envelope: &SealedProviderAuth,
    ) -> Result<[u8; 32]> {
        Ok(Sha256::digest(serde_json::to_vec(&(package, envelope))?).into())
    }

    pub(super) fn prepare_auth_inner(
        &self,
        envelope: &SealedProviderAuth,
        package: Option<&ProviderPackage>,
    ) -> Result<PreparedProviderAuth> {
        ensure!(
            !matches!(envelope.provider_id.as_str(), "matrix-pi" | "pi"),
            "missing signed supply_v1"
        );
        if envelope.action == ProviderAuthAction::Wipe {
            return Ok(PreparedProviderAuth::Wipe);
        }
        // Install and reactivation read retained replicas without live preflight.
        ensure!(
            !crate::supply::requires_supply_evidence(&envelope.provider_id),
            "missing runtime confinement evidence"
        );
        self.check_custody(envelope)?;
        crate::provider_account::portable_credentials_allowed(
            &self.account_id,
            &envelope.provider_id,
        )
        .map_err(anyhow::Error::msg)?;
        let Some(package) = package else {
            ensure!(
                !crate::machine_floor::required(&envelope.provider_id),
                "machine_floor_missing_generation"
            );
            return Ok(PreparedProviderAuth::NotInstalled);
        };
        let floor = crate::supply::signed_package(
            &package.manifest.id,
            &package.manifest.authentication.portable_schema,
        )?;
        ensure!(
            package.manifest.id == envelope.provider_id,
            "Provider authentication envelope targets a different Provider"
        );
        ensure!(
            portable_contract::fingerprint(package)? == envelope.auth_contract_fingerprint,
            "installed Provider authentication contract does not match the Service generation"
        );
        ensure!(
            package.manifest.authentication.projection_schema == envelope.projection_schema,
            "installed Provider projection schema does not match the Service generation"
        );
        let network = self.floor_network(package)?;
        if floor == Some(crate::supply::Floor::Ultra) {
            ensure!(
                crate::machine_floor::is_ipv4_only(network),
                "missing Ultra confinement evidence"
            );
        }
        let plaintext = self.encryption.open(envelope)?;
        let bundle: PortableCredentialBundle =
            serde_json::from_slice(&plaintext).context("decoding portable credential bundle")?;
        verify_replica(package, envelope, &bundle)?;
        Ok(PreparedProviderAuth::Apply(
            bundle,
            Self::prepared_identity(package, envelope)?,
        ))
    }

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
        ensure!(
            envelope.auth_generation > 0,
            "invalid Provider auth generation"
        );
        let provider = &envelope.provider_id;
        if let Err(reason) =
            crate::provider_account::portable_credentials_allowed(&self.account_id, provider)
        {
            // A retired portable wipe has no authority to roll an unrelated
            // native profile. Require portable evidence on native accounts.
            ensure!(
                envelope.action == ProviderAuthAction::Wipe
                    && (self.account_id.is_default()
                        || self.latest_auth_envelope(provider)?.is_some()),
                "{reason}"
            );
            return Ok(PreparedProviderAuth::Wipe);
        }
        ensure!(
            active.is_some()
                || envelope.action == ProviderAuthAction::Wipe
                || !crate::machine_floor::required(provider),
            "machine_floor_missing_generation"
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
            if active.is_none() && matches!(prepared, PreparedProviderAuth::Apply(..)) {
                PreparedProviderAuth::NotInstalled
            } else {
                prepared
            },
        )
    }
}
