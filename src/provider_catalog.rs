#[cfg(feature = "full")]
pub(crate) use cowboy_provider_sdk as sdk;
#[cfg(feature = "full")]
mod service_catalog {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use super::sdk::{
        PlatformTarget, ProviderPackage, ProviderUiManifest, StandardProviderSource, build_package,
    };
    use anyhow::{Context as _, Result, bail, ensure};
    use cowboy_plugin_sdk::PluginCompatibilityRequirements;
    use parking_lot::RwLock;
    use serde::Serialize;

    use crate::legacy_provider_release::LegacyProviderRelease;
    use crate::machine_auth::{LEGACY_PROVIDER_RELEASE_SIGNATURE_NAMESPACE, verify_namespaced};
    use crate::machine_protocol::DesiredPlugin;

    const EMBEDDED_SOURCES: &[(&str, &str)] = crate::first_party_sources::PROVIDER_SOURCES;

    #[derive(Debug, Clone, Serialize)]
    pub struct CatalogEntry {
        pub provider_id: String,
        pub provider_version: String,
        pub package_digest: String,
        pub artifact_digest: Option<String>,
        /// Public grouping key for credentials shared by multiple Providers.
        ///
        /// This is derived from the package's portable credential schema. It
        /// never exposes credential paths, environment names, or runtime
        /// transports, but lets Cowboy render and synchronize one Service
        /// credential for every compatible Provider surface.
        pub authentication_scope: String,
        pub release_state: AgentPluginReleaseState,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub release_detail: Option<String>,
        pub publisher: String,
        pub contract_fingerprint: String,
        pub supported_platforms: Vec<PlatformTarget>,
        pub manifest: ProviderUiManifest,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub compatibility_requirements: Option<PluginCompatibilityRequirements>,
    }

    #[derive(Debug, Clone, Copy, Serialize)]
    #[serde(rename_all = "snake_case")]
    pub enum AgentPluginReleaseState {
        Unbound,
        Ready,
    }

    #[derive(Clone)]
    struct CatalogArtifact {
        entry: CatalogEntry,
        package: ProviderPackage,
    }

    /// Extract the pinned `google-antigravity-cli` build identifier from a
    /// `ProviderPackage` manifest (preferring `<version>-<build>` from `source`,
    /// falling back to `version`). Returns `None` when absent.
    #[must_use]
    pub fn agy_build_from_package(package: &ProviderPackage) -> Option<String> {
        let dep = package
            .manifest
            .runtime
            .dependencies
            .iter()
            .find(|dep| dep.id == "google-antigravity-cli")?;
        let version = dep.version.trim();
        if version.is_empty() {
            return None;
        }
        let prefix = format!("{version}-");
        if let Some(segment) = dep
            .source
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .filter(|seg| seg.starts_with(&prefix) && seg.len() > prefix.len())
        {
            return Some(segment.to_owned());
        }
        Some(version.to_owned())
    }

    pub struct ProviderCatalog {
        embedded: BTreeMap<(String, String), CatalogEntry>,
        external: RwLock<BTreeMap<(String, String, String), CatalogArtifact>>,
        plugin_catalog: Arc<crate::plugin_catalog::PluginCatalog>,
        legacy_root: Option<PathBuf>,
    }

    impl ProviderCatalog {
        pub fn open(
            data_dir: &Path,
            plugin_catalog: Arc<crate::plugin_catalog::PluginCatalog>,
        ) -> Result<Self> {
            let mut embedded = BTreeMap::new();
            for &(expected_id, source) in EMBEDDED_SOURCES {
                if !plugin_catalog.plugin_enabled(expected_id) {
                    continue;
                }
                let source: StandardProviderSource = serde_json::from_str(source)
                    .with_context(|| format!("decoding embedded Provider {expected_id}"))?;
                let package = build_package(source.compile()?)?;
                ensure!(
                    package.manifest.id == expected_id,
                    "embedded Provider id mismatch"
                );
                let bytes = package.canonical_bytes()?;
                let digest = ProviderPackage::artifact_digest(&bytes);
                let key = (
                    package.manifest.id.clone(),
                    package.manifest.version.clone(),
                );
                let entry = CatalogEntry {
                    provider_id: package.manifest.id.clone(),
                    provider_version: package.manifest.version.clone(),
                    package_digest: digest,
                    artifact_digest: None,
                    authentication_scope: package.manifest.authentication.portable_schema.clone(),
                    release_state: AgentPluginReleaseState::Unbound,
                    release_detail: Some(
                        "No signed runtime release is published for this Provider version."
                            .to_owned(),
                    ),
                    publisher: package.manifest.publisher.clone(),
                    contract_fingerprint: package.contract_fingerprint.clone(),
                    supported_platforms: package
                        .manifest
                        .runtime
                        .platforms
                        .iter()
                        .map(|payload| PlatformTarget {
                            os: payload.os.clone(),
                            architecture: payload.architecture.clone(),
                        })
                        .collect(),
                    manifest: default_account_ui(&package),
                    compatibility_requirements: None,
                };
                ensure!(
                    embedded.insert(key, entry).is_none(),
                    "duplicate embedded Provider"
                );
            }
            // The generic Plugin Catalog is the only installable source. Read
            // the former Provider Catalog only when the default directory was
            // selected, so generations installed before the Plugin cutover
            // remain schedulable until Machines upgrade them.
            let catalog_root = plugin_catalog.catalog_root();
            let legacy_root = (catalog_root
                == crate::plugin_dir::PluginDir::open(data_dir)?.catalog_dir()
                || catalog_root == crate::plugin_dir::PluginDir::legacy_catalog_dir(data_dir))
            .then(|| data_dir.join("provider-catalog"));
            let catalog = Self {
                embedded,
                external: RwLock::new(BTreeMap::new()),
                plugin_catalog,
                legacy_root,
            };
            catalog.refresh_external()?;
            Ok(catalog)
        }

        pub fn catalog_root(&self) -> Option<PathBuf> {
            Some(self.plugin_catalog.catalog_root())
        }

        pub fn legacy_catalog_root(&self) -> Option<&Path> {
            self.legacy_root.as_deref()
        }

        pub fn refresh_external(&self) -> Result<usize> {
            let mut next = BTreeMap::new();
            for desired in self.plugin_catalog.released_plugins() {
                if desired.release.plugin_kind != cowboy_plugin_sdk::PluginKind::AgentProvider {
                    continue;
                }
                let artifact = catalog_artifact(desired)?;
                insert_unique(&mut next, artifact)?;
            }
            if let Some(root) = self.legacy_root.as_deref() {
                load_legacy_catalog(root, &mut next)?;
            }
            next.retain(|(id, _, _), _| self.plugin_catalog.plugin_enabled(id));
            let count = next.len();
            *self.external.write() = next;
            Ok(count)
        }

        pub fn entries(&self) -> Vec<CatalogEntry> {
            let external = self.external.read();
            let mut combined: Vec<_> = external
                .values()
                .map(|artifact| artifact.entry.clone())
                .collect();
            // Keep newer embedded manifests visible as presentation-only
            // entries while an older signed generation remains installed.
            // Catalog consumers prefer a ready release at equal SemVer, while
            // session chrome may safely adopt a newer compatible presentation.
            combined.extend(self.embedded.values().cloned());
            combined.sort_by(|left, right| {
                left.provider_id
                    .cmp(&right.provider_id)
                    .then(compare_versions(
                        &left.provider_version,
                        &right.provider_version,
                    ))
                    .then(left.artifact_digest.cmp(&right.artifact_digest))
            });
            combined
        }

        /// Each Provider of [`Self::entries`] once, in the same order.
        pub fn provider_ids(&self) -> std::collections::BTreeSet<String> {
            let external = self.external.read();
            external
                .values()
                .map(|artifact| &artifact.entry)
                .chain(self.embedded.values())
                .map(|entry| entry.provider_id.clone())
                .collect()
        }

        #[cfg(any(test, feature = "test-support"))]
        pub fn install_fixture_package(&self, package: ProviderPackage) -> (String, String) {
            let artifact = Self::fixture_artifact(package);
            let provider = artifact.entry.provider_id.clone();
            let version = artifact.entry.provider_version.clone();
            let digest = artifact.entry.artifact_digest.clone().unwrap();
            self.external
                .write()
                .insert((provider, version.clone(), digest.clone()), artifact);
            (version, digest)
        }

        #[cfg(any(test, feature = "test-support"))]
        fn fixture_artifact(package: ProviderPackage) -> CatalogArtifact {
            let provider = package.manifest.id.clone();
            let version = package.manifest.version.clone();
            let digest = ProviderPackage::artifact_digest(&package.canonical_bytes().unwrap());
            let entry = CatalogEntry {
                provider_id: provider,
                provider_version: version,
                package_digest: digest.clone(),
                artifact_digest: Some(digest),
                authentication_scope: package.manifest.authentication.portable_schema.clone(),
                release_state: AgentPluginReleaseState::Ready,
                release_detail: None,
                publisher: package.manifest.publisher.clone(),
                contract_fingerprint: package.contract_fingerprint.clone(),
                supported_platforms: package
                    .manifest
                    .runtime
                    .platforms
                    .iter()
                    .map(|payload| PlatformTarget {
                        os: payload.os.clone(),
                        architecture: payload.architecture.clone(),
                    })
                    .collect(),
                manifest: default_account_ui(&package),
                compatibility_requirements: None,
            };
            CatalogArtifact { entry, package }
        }

        pub fn package(
            &self,
            provider_id: &str,
            version: &str,
            digest: &str,
        ) -> Option<ProviderPackage> {
            let key = (
                provider_id.to_owned(),
                version.to_owned(),
                digest.to_owned(),
            );
            self.external
                .read()
                .get(&key)
                .map(|artifact| artifact.package.clone())
        }

        /// Statically derive the bundled `google-antigravity-cli` (`agy`) build
        /// identifier from the pinned Antigravity Provider package manifest
        /// (`docs/antigravity-d3-background-commands.md` §7).
        #[must_use]
        pub fn antigravity_agy_build(
            &self,
            provider_version: &str,
            generation_digest: &str,
        ) -> Option<String> {
            let package = self.package("antigravity", provider_version, generation_digest)?;
            agy_build_from_package(&package)
        }

        /// Statically derive the pinned `cowboy-antigravity-acp` adapter version
        /// from the signed Antigravity Provider package manifest.
        #[must_use]
        pub fn antigravity_acp_version(
            &self,
            provider_version: &str,
            generation_digest: &str,
        ) -> Option<String> {
            let package = self.package("antigravity", provider_version, generation_digest)?;
            package
                .manifest
                .runtime
                .dependencies
                .iter()
                .find(|dep| dep.id == "cowboy-antigravity-acp")
                .map(|dep| dep.version.trim().to_owned())
                .filter(|v| !v.is_empty())
        }

        /// Whether any signed packages are loaded for `provider_id`.
        #[must_use]
        pub fn has_provider_packages(&self, provider_id: &str) -> bool {
            self.external
                .read()
                .keys()
                .any(|(id, _, _)| id == provider_id)
        }

        pub fn latest_package(
            &self,
            provider_id: &str,
        ) -> Option<(String, String, ProviderPackage)> {
            let external = self.external.read();
            external
                .values()
                .filter(|artifact| artifact.entry.provider_id == provider_id)
                .max_by(|left, right| {
                    compare_versions(&left.entry.provider_version, &right.entry.provider_version)
                        .then(left.entry.artifact_digest.cmp(&right.entry.artifact_digest))
                })
                .and_then(|artifact| {
                    Some((
                        artifact.entry.provider_version.clone(),
                        artifact.entry.artifact_digest.clone()?,
                        artifact.package.clone(),
                    ))
                })
        }

        /// Whether any signed release of `provider_id` the Service holds
        /// declares the `ipv4_only_v1` runtime network policy; `None` when it
        /// holds none (unknown, never "unrestricted").
        pub fn declares_ipv4_only(&self, provider_id: &str) -> Option<bool> {
            let external = self.external.read();
            let mut releases = external
                .values()
                .filter(|artifact| artifact.entry.provider_id == provider_id)
                .peekable();
            releases.peek()?;
            Some(releases.any(|artifact| {
                artifact.package.manifest.runtime.network
                    == Some(cowboy_provider_sdk::RuntimeNetworkPolicy::Ipv4OnlyV1)
            }))
        }

        /// Providers whose newest signed release supports named native
        /// accounts. Session admission still checks the exact pinned release.
        pub fn native_account_providers(&self) -> std::collections::BTreeSet<String> {
            let ids: std::collections::BTreeSet<String> = self
                .external
                .read()
                .values()
                .map(|artifact| artifact.entry.provider_id.clone())
                .collect();
            ids.into_iter()
                .filter(|id| {
                    self.latest_package(id).is_some_and(|(_, _, package)| {
                        package.manifest.authentication.native_accounts()
                    })
                })
                .collect()
        }

        /// Providers whose newest signed release supports named portable
        /// accounts: a Service-held secret entered once at account scope.
        pub fn portable_account_providers(&self) -> std::collections::BTreeSet<String> {
            let ids: std::collections::BTreeSet<String> = self
                .external
                .read()
                .values()
                .map(|artifact| artifact.entry.provider_id.clone())
                .collect();
            ids.into_iter()
                .filter(|id| {
                    self.latest_package(id).is_some_and(|(_, _, package)| {
                        portable_account_contract(&package.manifest.authentication)
                    })
                })
                .collect()
        }

        /// Providers whose newest signed release keeps named subscription
        /// accounts in the account's Service vault (one sign-in, every Machine).
        /// Native-only Providers (Claude) keep native per-Machine accounts.
        pub fn subscription_account_providers(&self) -> std::collections::BTreeSet<String> {
            let ids: std::collections::BTreeSet<String> = self
                .external
                .read()
                .values()
                .map(|artifact| artifact.entry.provider_id.clone())
                .collect();
            ids.into_iter()
                .filter(|id| {
                    !crate::provider_account::native_only(id)
                        && self.latest_package(id).is_some_and(|(_, _, package)| {
                            subscription_account_contract(&package.manifest.authentication)
                        })
                })
                .collect()
        }

        /// The account-vault Providers that share `provider`'s credential
        /// scope, `provider` included. Empty unless `provider` is itself one;
        /// a named account of any member serves every member.
        pub fn portable_account_scope(&self, provider: &str) -> Vec<String> {
            if crate::provider_account::native_only(provider) {
                return Vec::new();
            }
            let Some((_, _, package)) = self.latest_package(provider) else {
                return Vec::new();
            };
            if !account_vault_contract(&package.manifest.authentication) {
                return Vec::new();
            }
            self.packages_for_authentication_scope(&package.manifest.authentication.portable_schema)
                .into_iter()
                .filter(|member| {
                    !crate::provider_account::native_only(&member.manifest.id)
                        && account_vault_contract(&member.manifest.authentication)
                })
                .map(|member| member.manifest.id)
                .collect()
        }

        /// Return the newest signed package for each Provider in one public
        /// credential scope. Provider packages keep their own projection
        /// contract; only the portable bundle is shared.
        pub fn packages_for_authentication_scope(&self, scope: &str) -> Vec<ProviderPackage> {
            let external = self.external.read();
            let mut latest: BTreeMap<String, &CatalogArtifact> = BTreeMap::new();
            for artifact in external
                .values()
                .filter(|artifact| artifact.entry.authentication_scope == scope)
            {
                let replace = latest
                    .get(&artifact.entry.provider_id)
                    .is_none_or(|current| {
                        compare_versions(
                            &artifact.entry.provider_version,
                            &current.entry.provider_version,
                        ) == std::cmp::Ordering::Greater
                            || (artifact.entry.provider_version == current.entry.provider_version
                                && artifact.entry.artifact_digest > current.entry.artifact_digest)
                    });
                if replace {
                    latest.insert(artifact.entry.provider_id.clone(), artifact);
                }
            }
            latest
                .into_values()
                .map(|artifact| artifact.package.clone())
                .collect()
        }

        /// Every public credential scope declared by a signed Catalog release.
        pub fn authentication_scopes(&self) -> std::collections::BTreeSet<String> {
            self.external
                .read()
                .values()
                .map(|artifact| artifact.entry.authentication_scope.clone())
                .collect()
        }

        pub fn provider_ids_for_authentication_scope(&self, scope: &str) -> Vec<String> {
            self.packages_for_authentication_scope(scope)
                .into_iter()
                .map(|package| package.manifest.id)
                .collect()
        }

        pub fn account_usage_provider(
            &self,
            provider_id: &str,
            version: &str,
            digest: &str,
        ) -> Option<String> {
            self.package(provider_id, version, digest)
                .and_then(|package| package.manifest.host.account_usage)
                .map(|usage| usage.provider)
        }
    }

    fn catalog_artifact(desired: DesiredPlugin) -> Result<CatalogArtifact> {
        let (plugin_package, compatibility_requirements) =
            crate::plugin_catalog::desired_plugin_compatibility(&desired)?;
        let package = plugin_package
            .agent_provider()
            .context("Agent Plugin has no Provider payload")?
            .clone();
        let release = &desired.release;
        let entry = CatalogEntry {
            provider_id: release.plugin_id.clone(),
            provider_version: release.plugin_version.clone(),
            package_digest: ProviderPackage::artifact_digest(&package.canonical_bytes()?),
            artifact_digest: Some(release.artifact_digest.clone()),
            authentication_scope: package.manifest.authentication.portable_schema.clone(),
            release_state: AgentPluginReleaseState::Ready,
            release_detail: None,
            publisher: release.publisher.clone(),
            contract_fingerprint: package.contract_fingerprint.clone(),
            supported_platforms: release.supported_platforms.clone(),
            manifest: default_account_ui(&package),
            compatibility_requirements: Some(compatibility_requirements),
        };
        Ok(CatalogArtifact { entry, package })
    }

    fn load_legacy_catalog(
        root: &Path,
        target: &mut BTreeMap<(String, String, String), CatalogArtifact>,
    ) -> Result<()> {
        if !root.is_dir() {
            return Ok(());
        }
        let trust_root = root.join("trusted-publishers");
        for entry in fs::read_dir(root)
            .with_context(|| format!("reading legacy Provider Catalog {}", root.display()))?
        {
            let path = entry?.path();
            if path.extension().and_then(|value| value.to_str()) != Some("cowboy-provider") {
                continue;
            }
            let bytes = fs::read(&path)
                .with_context(|| format!("reading legacy Provider artifact {}", path.display()))?;
            let release_path = path.with_extension("release.json");
            let release: LegacyProviderRelease = serde_json::from_slice(
                &fs::read(&release_path)
                    .with_context(|| format!("reading {}", release_path.display()))?,
            )?;
            let (package, _binding) = release.validate_and_project(&bytes)?;
            let publisher_key_path = trust_root.join(format!("{}.pub", package.manifest.publisher));
            let publisher_key = fs::read_to_string(&publisher_key_path).with_context(|| {
                format!(
                    "reading legacy trusted publisher {}",
                    publisher_key_path.display()
                )
            })?;
            ensure!(
                verify_namespaced(
                    &publisher_key,
                    LEGACY_PROVIDER_RELEASE_SIGNATURE_NAMESPACE,
                    &release.proof()?,
                    &release.signature,
                )?,
                "legacy Provider release signature is invalid"
            );
            let entry = CatalogEntry {
                provider_id: release.provider_id,
                provider_version: release.provider_version,
                package_digest: release.package_digest,
                artifact_digest: Some(release.artifact_digest.clone()),
                authentication_scope: package.manifest.authentication.portable_schema.clone(),
                release_state: AgentPluginReleaseState::Ready,
                release_detail: None,
                publisher: release.publisher,
                contract_fingerprint: package.contract_fingerprint.clone(),
                supported_platforms: release.supported_platforms,
                manifest: default_account_ui(&package),
                compatibility_requirements: None,
            };
            insert_unique(target, CatalogArtifact { entry, package })?;
        }
        Ok(())
    }

    /// The shared Providers sign-in surface manages the default account.
    /// Named login discovery reads the complete signed package separately.
    fn default_account_ui(package: &ProviderPackage) -> ProviderUiManifest {
        let mut ui = package.manifest.ui_projection();
        let portable = crate::provider_account::portable_contract::contract(package);
        ui.authentication.presentation = portable.ui_presentation();
        ui.authentication.methods.retain(|method| {
            portable
                .methods
                .iter()
                .any(|allowed| allowed.id == method.id)
        });
        ui
    }

    fn insert_unique(
        target: &mut BTreeMap<(String, String, String), CatalogArtifact>,
        artifact: CatalogArtifact,
    ) -> Result<()> {
        crate::project_placement::validate_signed_floor(&artifact.package.manifest)?;
        let key = (
            artifact.entry.provider_id.clone(),
            artifact.entry.provider_version.clone(),
            artifact
                .entry
                .artifact_digest
                .clone()
                .context("released Catalog artifact has no composite digest")?,
        );
        if target.insert(key, artifact).is_some() {
            bail!("duplicate Agent Plugin release in Plugin Catalog")
        }
        Ok(())
    }

    /// A portable account Provider holds only Service-refreshed secrets that
    /// a person enters directly: no native login, no Machine-owned refresh.
    /// Its named accounts keep credentials in the account's Service vault.
    #[must_use]
    pub fn portable_account_contract(auth: &super::sdk::AuthenticationContract) -> bool {
        auth.required
            && auth.refresh == cowboy_provider_sdk::RefreshOwnership::Service
            && !auth.native_accounts()
            && !auth.methods.is_empty()
            && auth.methods.iter().all(|method| {
                matches!(
                    method.executor,
                    cowboy_provider_sdk::AuthExecutor::SecretInputV1 { .. }
                )
            })
    }

    /// A subscription Provider signs named accounts in natively (identity
    /// verified with the signed recipe) and stores the credential, refreshed
    /// by Service compare-and-swap, in the account's own Service vault.
    #[must_use]
    pub fn subscription_account_contract(auth: &super::sdk::AuthenticationContract) -> bool {
        auth.required
            && auth.refresh == cowboy_provider_sdk::RefreshOwnership::CompareAndSwap
            && crate::provider_account::portable_contract::subscription_accounts(auth)
    }

    /// Named accounts of this Provider keep their credential in the account's
    /// Service vault, delivered to every Machine: an entered key or a
    /// subscription sign-in.
    #[must_use]
    pub fn account_vault_contract(auth: &super::sdk::AuthenticationContract) -> bool {
        portable_account_contract(auth) || subscription_account_contract(auth)
    }

    fn compare_versions(left: &str, right: &str) -> std::cmp::Ordering {
        let left = semver::Version::parse(left).expect("validated Provider semantic version");
        let right = semver::Version::parse(right).expect("validated Provider semantic version");
        left.cmp(&right)
    }

    #[cfg(test)]
    pub(crate) mod tests {
        use super::*;

        fn write_legacy_provider_release(root: &Path) -> (String, String, String) {
            use cowboy_provider_sdk::{StandardProviderSource, build_package};

            let source: StandardProviderSource =
                serde_json::from_str(include_str!("../plugins/grok/provider.json")).unwrap();
            let package = build_package(source.compile().unwrap()).unwrap();
            let bytes = package.canonical_bytes().unwrap();
            write_signed_provider(root, &package, &bytes)
        }

        pub(crate) fn write_signed_provider(
            root: &Path,
            package: &ProviderPackage,
            bytes: &[u8],
        ) -> (String, String, String) {
            use cowboy_provider_sdk::{
                PlatformRuntimeArtifacts, PlatformTarget, ProviderArtifactFormat,
                ProviderArtifactProbe, ReleasedPrivateComponent,
            };
            let runtime_artifacts: Vec<PlatformRuntimeArtifacts> = package
                .manifest
                .runtime
                .platforms
                .iter()
                .map(|payload| PlatformRuntimeArtifacts {
                    os: payload.os.clone(),
                    architecture: payload.architecture.clone(),
                    components: payload
                        .private_components
                        .iter()
                        .map(|requirement| ReleasedPrivateComponent {
                            kind: requirement.kind.clone(),
                            slot: requirement.slot.clone(),
                            dependency: requirement.dependency.clone(),
                            version: package
                                .manifest
                                .runtime
                                .dependencies
                                .iter()
                                .find(|d| d.id == requirement.dependency)
                                .unwrap()
                                .version
                                .clone(),
                            command: requirement.command.clone(),
                            artifact_url: "https://example.invalid/runtime".to_owned(),
                            artifact_digest: format!("sha256:{}", "ab".repeat(32)),
                            artifact_format: ProviderArtifactFormat::Raw,
                            entrypoint: None,
                            probe: ProviderArtifactProbe {
                                args: vec!["--version".to_owned()],
                                timeout_ms: 1_000,
                            },
                        })
                        .collect(),
                })
                .collect();
            let supported_platforms = package
                .manifest
                .runtime
                .platforms
                .iter()
                .map(|payload| PlatformTarget {
                    os: payload.os.clone(),
                    architecture: payload.architecture.clone(),
                })
                .collect::<Vec<_>>();
            let mut release = LegacyProviderRelease {
                release_schema: 2,
                provider_id: package.manifest.id.clone(),
                provider_version: package.manifest.version.clone(),
                package_digest: ProviderPackage::artifact_digest(bytes),
                artifact_digest: String::new(),
                artifact_url: "https://example.invalid/grok.cowboy-provider".to_owned(),
                publisher: package.manifest.publisher.clone(),
                contract_fingerprint: package.contract_fingerprint.clone(),
                signature: String::new(),
                supported_platforms,
                runtime_artifacts,
            };
            release.artifact_digest = cowboy_provider_sdk::fingerprint_json(&serde_json::json!({
                "release_schema": release.release_schema,
                "provider_id": release.provider_id,
                "provider_version": release.provider_version,
                "package_digest": release.package_digest,
                "publisher": release.publisher,
                "contract_fingerprint": release.contract_fingerprint,
                "supported_platforms": release.supported_platforms,
                "runtime_artifacts": release.runtime_artifacts,
            }))
            .unwrap();
            let publisher = crate::machine_auth::MachineIdentity::load_or_create(
                &root.join("legacy-publisher"),
            )
            .unwrap();
            release.signature = publisher
                .sign_namespaced(
                    LEGACY_PROVIDER_RELEASE_SIGNATURE_NAMESPACE,
                    &release.proof().unwrap(),
                )
                .unwrap();
            let catalog = root.join("provider-catalog");
            fs::create_dir_all(catalog.join("trusted-publishers")).unwrap();
            fs::write(
                catalog
                    .join("trusted-publishers")
                    .join(format!("{}.pub", release.publisher)),
                publisher.public_key(),
            )
            .unwrap();
            let basename = format!(
                "{}-{}-{}",
                release.provider_id,
                release.provider_version,
                release.artifact_digest.trim_start_matches("sha256:")
            );
            fs::write(catalog.join(format!("{basename}.cowboy-provider")), bytes).unwrap();
            fs::write(
                catalog.join(format!("{basename}.release.json")),
                serde_json::to_vec(&release).unwrap(),
            )
            .unwrap();
            (
                release.provider_id,
                release.provider_version,
                release.artifact_digest,
            )
        }

        #[test]
        fn provider_fingerprints_ignore_serde_json_map_order() {
            let mut first = serde_json::Map::new();
            first.insert("z".to_owned(), serde_json::json!({ "y": 2, "b": 3 }));
            first.insert("a".to_owned(), serde_json::json!(1));
            let mut second = serde_json::Map::new();
            second.insert("a".to_owned(), serde_json::json!(1));
            second.insert("z".to_owned(), serde_json::json!({ "b": 3, "y": 2 }));

            assert_eq!(
                cowboy_provider_sdk::fingerprint_json(&first).unwrap(),
                cowboy_provider_sdk::fingerprint_json(&second).unwrap(),
            );
        }

        #[test]
        fn unmapped_legacy_package_cannot_join_anthropic_scope() {
            let root = tempfile::tempdir().unwrap();
            let plugins =
                Arc::new(crate::plugin_catalog::PluginCatalog::open(root.path(), None).unwrap());
            let catalog = ProviderCatalog::open(root.path(), plugins).unwrap();
            let artifact = |id: &str| {
                let mut source: StandardProviderSource = serde_json::from_str(include_str!(
                    "../plugins/matrix-pi-anthropic/provider.json"
                ))
                .unwrap();
                source.id = id.into();
                let package = build_package(source.compile().unwrap()).unwrap();
                assert!(package.manifest.backends.is_none());
                ProviderCatalog::fixture_artifact(package)
            };
            insert_unique(
                &mut catalog.external.write(),
                artifact("matrix-pi-anthropic"),
            )
            .unwrap();
            for provider in ["fixture", "matrix-pi-openai", "claude-code"] {
                assert!(insert_unique(&mut catalog.external.write(), artifact(provider)).is_err());
                assert!(catalog.portable_account_scope(provider).is_empty());
            }
            assert_eq!(
                catalog.portable_account_scope("matrix-pi-anthropic"),
                ["matrix-pi-anthropic"]
            );
        }

        #[test]
        fn only_service_held_secret_providers_have_portable_accounts() {
            let contract = |source: &str| {
                let source: StandardProviderSource = serde_json::from_str(source).unwrap();
                source.compile().unwrap().authentication
            };
            for source in [
                include_str!("../plugins/claude-deepseek/provider.json"),
                include_str!("../plugins/codex-deepseek/provider.json"),
                include_str!("../plugins/deepseek-harness/provider.json"),
            ] {
                assert!(portable_account_contract(&contract(source)));
            }
            for source in [
                include_str!("../plugins/claude-code/provider.json"),
                include_str!("../plugins/codex/provider.json"),
                include_str!("../plugins/grok/provider.json"),
                include_str!("../plugins/antigravity/provider.json"),
            ] {
                assert!(!portable_account_contract(&contract(source)));
                // Subscriptions keep named accounts in the vault too.
                assert!(subscription_account_contract(&contract(source)));
                assert!(account_vault_contract(&contract(source)));
            }
            let deepseek = include_str!("../plugins/claude-deepseek/provider.json");
            let mut machine_refresh = contract(deepseek);
            machine_refresh.refresh = cowboy_provider_sdk::RefreshOwnership::CompareAndSwap;
            assert!(!portable_account_contract(&machine_refresh));
            let mut optional = contract(deepseek);
            optional.required = false;
            assert!(!portable_account_contract(&optional));
        }

        #[test]
        fn embedded_catalog_contains_every_discovered_first_party_provider() {
            let root = std::env::temp_dir().join(format!(
                "cowboy-provider-catalog-test-{}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&root);
            let plugins =
                Arc::new(crate::plugin_catalog::PluginCatalog::open(&root, None).unwrap());
            let catalog = ProviderCatalog::open(&root, plugins).unwrap();
            let ids: std::collections::BTreeSet<_> = catalog
                .entries()
                .into_iter()
                .map(|entry| entry.provider_id)
                .collect();
            let expected = crate::first_party_sources::PROVIDER_SOURCES
                .iter()
                .map(|(id, _)| (*id).to_owned())
                .collect();
            assert_eq!(ids, expected);
            assert!(catalog.entries().iter().all(|entry| {
                matches!(entry.release_state, AgentPluginReleaseState::Unbound)
                    && entry.artifact_digest.is_none()
            }));
            let _ = fs::remove_dir_all(root);
        }

        #[test]
        fn embedded_codex_catalog_signs_only_astra_6_3_and_defaults_to_medium() {
            let source: cowboy_provider_sdk::StandardProviderSource =
                serde_json::from_str(include_str!("../plugins/codex/provider.json")).unwrap();
            let package = cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap();
            let presets = &package.manifest.configuration.presets;
            let default = presets
                .iter()
                .find(|preset| preset.is_default)
                .expect("Codex must declare a default configuration preset");

            assert_eq!(default.id, "astra-6-3-medium");
            assert_eq!(
                default.values.get("reasoning_effort").map(String::as_str),
                Some("medium")
            );
            // New Codex work runs only GPT-6.3-Astra; 6.2 is retired.
            for preset in presets {
                assert_eq!(
                    preset.values.get("model").map(String::as_str),
                    Some("gpt-6.3-astra"),
                    "{}",
                    preset.id
                );
            }
            let efforts: Vec<_> = presets
                .iter()
                .filter_map(|preset| preset.values.get("reasoning_effort").map(String::as_str))
                .collect();
            assert_eq!(efforts, ["medium", "low", "high", "xhigh", "max", "ultra"]);
        }

        #[test]
        fn default_catalog_retains_signed_legacy_generations_for_execution() {
            let root = std::env::temp_dir().join(format!(
                "cowboy-legacy-provider-catalog-test-{}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&root);
            let (provider_id, provider_version, generation_digest) =
                write_legacy_provider_release(&root);
            let plugins =
                Arc::new(crate::plugin_catalog::PluginCatalog::open(&root, None).unwrap());
            let catalog = ProviderCatalog::open(&root, Arc::clone(&plugins)).unwrap();

            let entry = catalog
                .entries()
                .into_iter()
                .find(|entry| {
                    entry.provider_id == provider_id
                        && entry.provider_version == provider_version
                        && entry.artifact_digest.as_deref() == Some(&generation_digest)
                })
                .unwrap();
            assert!(matches!(
                entry.release_state,
                AgentPluginReleaseState::Ready
            ));
            assert!(catalog.entries().iter().any(|entry| {
                entry.provider_id == provider_id
                    && matches!(entry.release_state, AgentPluginReleaseState::Unbound)
            }));
            assert!(
                catalog
                    .package(&provider_id, &provider_version, &generation_digest)
                    .is_some()
            );
            assert!(plugins.released_plugins().is_empty());
            let _ = fs::remove_dir_all(root);
        }

        #[test]
        fn catalog_entries_expose_only_the_typed_ui_projection() {
            let root = std::env::temp_dir().join(format!(
                "cowboy-provider-catalog-projection-test-{}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&root);
            let plugins =
                Arc::new(crate::plugin_catalog::PluginCatalog::open(&root, None).unwrap());
            let catalog = ProviderCatalog::open(&root, plugins).unwrap();
            let entry = serde_json::to_value(&catalog.entries()[0]).unwrap();
            let manifest = entry.get("manifest").unwrap();
            let authentication = manifest.get("authentication").unwrap();

            assert!(manifest.get("runtime").is_none());
            assert!(authentication.get("portable_schema").is_none());
            assert!(authentication.get("projection_schema").is_none());
            assert!(authentication.get("credential_files").is_none());
            assert!(authentication.get("environment_projection").is_none());
            assert!(
                authentication["methods"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|method| method.get("executor").is_none()
                        && method.get("required_bundle_keys").is_none())
            );
            let _ = fs::remove_dir_all(root);
        }

        #[test]
        fn provider_versions_use_semver_precedence() {
            assert_eq!(
                compare_versions("1.0.0-rc.10", "1.0.0-rc.2"),
                std::cmp::Ordering::Greater
            );
            assert_eq!(
                compare_versions("1.0.0", "1.0.0-rc.10"),
                std::cmp::Ordering::Greater
            );
        }

        #[test]
        fn default_account_ui_does_not_offer_named_native_login() {
            let source: StandardProviderSource =
                serde_json::from_str(include_str!("../plugins/claude-code/provider.json")).unwrap();
            let package = build_package(source.compile().unwrap()).unwrap();
            let ui = default_account_ui(&package);
            let native = package
                .manifest
                .authentication
                .methods
                .iter()
                .find(|method| method.native_identity.is_some())
                .unwrap();
            assert!(
                !ui.authentication
                    .methods
                    .iter()
                    .any(|method| method.id == native.id)
            );
            assert_eq!(
                ui.authentication
                    .methods
                    .iter()
                    .map(|method| method.id.as_str())
                    .collect::<Vec<_>>(),
                vec!["claude-account", "api-key"]
            );
            // Display filtering never rewrites the signed package identity.
            assert_eq!(ui.compatibility, package.manifest.compatibility);
        }
    }
}

#[cfg(feature = "full")]
pub use service_catalog::{
    ProviderCatalog, account_vault_contract, agy_build_from_package, portable_account_contract,
    subscription_account_contract,
};

#[cfg(feature = "full")]
impl crate::supply::catalog::sealed::Installed for ProviderCatalog {}

#[cfg(feature = "full")]
impl crate::supply::catalog::PiCatalog for ProviderCatalog {
    fn signed_pi(&self) -> Option<(String, cowboy_provider_sdk::ProviderManifest)> {
        let (_, digest, package) = self.latest_package("matrix-pi")?;
        Some((digest, package.manifest))
    }
}

#[cfg(all(test, feature = "full", feature = "test-support"))]
pub(crate) use service_catalog::tests::write_signed_provider;

#[cfg(test)]
mod tests {
    #[test]
    fn catalog_is_owned_by_the_component_profile() {
        let catalog = crate::plugin_runtime_args::loopback_catalog("codex-deepseek")
            .expect("codex-deepseek host.json must declare loopback_catalog");
        assert_eq!(
            catalog,
            "/nix/var/nix/profiles/columbus-components/codex-deepseek/share/codex-deepseek/codex-models.json"
        );
        assert!(!catalog.starts_with("/etc/"));
    }

    #[cfg(feature = "full")]
    #[test]
    fn antigravity_agy_build_derives_statically_from_pinned_manifest() {
        let (_, source) = crate::first_party_sources::PROVIDER_SOURCES
            .iter()
            .find(|(id, _)| *id == "antigravity")
            .expect("embedded antigravity provider manifest");
        let parsed: cowboy_provider_sdk::StandardProviderSource =
            serde_json::from_str(source).unwrap();
        let pkg = cowboy_provider_sdk::build_package(parsed.compile().unwrap()).unwrap();
        assert_eq!(
            super::agy_build_from_package(&pkg).as_deref(),
            Some("1.6.1")
        );
    }
}
