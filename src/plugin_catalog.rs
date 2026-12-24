//! Signed Plugin Catalog shared by every installable Cowboy extension.
//!
//! Capability services may project typed payloads from this catalog, but they
//! never select releases or own a second publication directory.

#![cfg(feature = "full")]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, Result, ensure};
use base64::Engine as _;
use cowboy_plugin_sdk::{
    AuthenticationProviderContract, PLUGIN_RELEASE_SIGNATURE_NAMESPACE,
    PluginCompatibilityRequirements, PluginKind, PluginManifest, PluginPackage, PluginRelease,
    TelemetryBackendContract, TelemetryEncoding,
};
use cowboy_provider_sdk::PlatformTarget;
use parking_lot::RwLock;
use serde::Serialize;

use crate::machine_auth::verify_namespaced;
use crate::machine_protocol::DesiredPlugin;
use crate::plugin_activation::{HostActivationPolicy, HostPreflightReport, HostSourcePolicy};
use crate::plugin_host_bundle::{
    HOST_BUNDLE_SCHEMA_VERSION, MAX_HOST_BUNDLE_BYTES, PluginHostBundle,
};
use crate::store::eval_facts::metric_registry::{MetricRegistry, PackGeneration};

mod lease;
mod retention;
mod watch;

use lease::ReleaseObservation;
pub use lease::VerifiedPluginRelease;
pub use retention::CatalogKeepSet;
pub use watch::{CatalogWatcher, spawn as spawn_catalog_watcher};

#[derive(Debug, Clone, Serialize)]
pub struct PluginCatalogEntry {
    pub plugin_id: String,
    pub plugin_version: String,
    pub plugin_kind: PluginKind,
    pub package_digest: Option<String>,
    pub artifact_digest: Option<String>,
    pub release_state: PluginReleaseState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_detail: Option<String>,
    pub publisher: String,
    pub contract_fingerprint: Option<String>,
    pub component_release: String,
    pub supported_platforms: Vec<PlatformTarget>,
    pub manifest: PluginManifest,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_host_bundle: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compatibility_requirements: Option<PluginCompatibilityRequirements>,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginReleaseState {
    Unbound,
    Ready,
}

#[derive(Clone)]
pub struct CatalogArtifact {
    entry: PluginCatalogEntry,
    desired: DesiredPlugin,
    package: PluginPackage,
    host_bundle: Option<PluginHostBundle>,
    incarnation: Arc<()>,
}

#[derive(Clone)]
pub struct CatalogSnapshot {
    pub external: BTreeMap<(String, String, String), CatalogArtifact>,
    pub runtime: Option<Arc<crate::plugin_runtime::PluginRuntime>>,
    eval_registry: Arc<MetricRegistry>,
    document_translator: Option<SelectedDocumentTranslator>,
}

/// The document translator the activation policy selects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SelectedDocumentTranslator {
    pub id: String,
    pub version: String,
}

/// One exact released host candidate. Every release is retained so installed
/// Machines and existing sessions can resolve the declaration matching their
/// immutable Plugin identity; `default_for_id` is only the presentation and
/// Controller-side behavior choice for callers with no exact identity.
#[derive(Debug, Clone)]
pub struct CatalogHostRelease {
    pub entry: PluginCatalogEntry,
    pub host_bundle: Option<PluginHostBundle>,
    pub default_for_id: bool,
}

pub struct PluginCatalogInventory {
    pub entries: Vec<PluginCatalogEntry>,
    pub runtime: Option<Arc<crate::plugin_runtime::PluginRuntime>>,
}

/// A verified Catalog snapshot projection, not a serialized grant. Only the
/// signature-checked exact-release lookup below can construct this value.
/// It proves a contract, not enrollment, policy or a live installation lease.
pub struct VerifiedTelemetryRelease {
    contract: TelemetryBackendContract,
    generation_digest: String,
    contract_fingerprint: String,
    observation: ReleaseObservation,
}

impl VerifiedTelemetryRelease {
    pub fn current(&self, catalog: &PluginCatalog) -> bool {
        self.observation.current(catalog)
    }

    pub fn matches_installation(
        &self,
        installation: &crate::machine_protocol::telemetry_binding::BindingInstallation,
    ) -> bool {
        installation.plugin_id == self.contract.id
            && installation.plugin_version == self.contract.version
            && String::from(installation.generation_digest.clone()) == self.generation_digest
            && String::from(installation.contract_fingerprint.clone()) == self.contract_fingerprint
    }

    pub fn matches_inventory(&self, plugin: &crate::machine_protocol::PluginInventory) -> bool {
        plugin.plugin_kind == PluginKind::TelemetryBackend
            && plugin.plugin_id == self.contract.id
            && plugin.plugin_version == self.contract.version
            && plugin.generation_digest == self.generation_digest
            && plugin.contract_fingerprint == self.contract_fingerprint
            && plugin.state == crate::machine_protocol::PluginInstallationState::Active
            && plugin.auth_generation.is_none()
    }

    pub fn operation_for(
        &self,
        signal: Option<crate::otlp::Signal>,
    ) -> Option<crate::machine_protocol::PluginHostOperation> {
        use crate::machine_protocol::PluginHostOperation;
        let Some(signal) = signal else {
            return (self.contract.schema_version == 1)
                .then_some(PluginHostOperation::ExportTelemetry);
        };
        let route = match signal {
            crate::otlp::Signal::Logs => self.contract.logs.as_ref(),
            crate::otlp::Signal::Metrics => self.contract.metrics.as_ref(),
            crate::otlp::Signal::Traces => self.contract.traces.as_ref(),
        }?;
        (self.contract.schema_version == 2 && route.encoding == TelemetryEncoding::OtlpHttpProtobuf)
            .then_some(PluginHostOperation::ExportOtlp)
    }
}

pub struct PluginCatalog {
    pub embedded: BTreeMap<(String, String), PluginCatalogEntry>,
    pub state: RwLock<Arc<CatalogSnapshot>>,
    pub refresh_lock: tokio::sync::Mutex<()>,
    pub roots: Vec<PathBuf>,
    pub plugin_dir: crate::plugin_dir::PluginDir,
    pub host_policy: HostActivationPolicy,
    pub disabled: std::collections::BTreeSet<String>,
}

impl PluginCatalog {
    #[cfg(any(test, feature = "test-support"))]
    pub fn open(data_dir: &Path, root: Option<PathBuf>) -> Result<Self> {
        let catalog = Self::inspect(data_dir, root)?;
        catalog.initialize()?;
        Ok(catalog)
    }

    /// Called only after startup preflight, never by inspection or refresh.
    pub fn initialize(&self) -> Result<()> {
        self.plugin_dir.initialize()?;
        for root in &self.roots {
            fs::create_dir_all(root)
                .with_context(|| format!("creating Plugin Catalog {}", root.display()))?;
        }
        Ok(())
    }

    /// Read the same trusted Catalog as startup without creating any state.
    /// Missing roots are empty inventories, not an instruction to initialize.
    pub fn inspect(data_dir: &Path, root: Option<PathBuf>) -> Result<Self> {
        let plugin_dir = crate::plugin_dir::PluginDir::inspect(data_dir);
        let embedded = crate::plugin::first_party_plugins()
            .iter()
            .map(|manifest| {
                let entry = PluginCatalogEntry {
                    plugin_id: manifest.id.clone(),
                    plugin_version: manifest.version.clone(),
                    plugin_kind: manifest.kind,
                    package_digest: None,
                    artifact_digest: None,
                    release_state: PluginReleaseState::Unbound,
                    release_detail: Some(
                        "No signed runtime release is published for this Plugin version."
                            .to_owned(),
                    ),
                    publisher: manifest.publisher.clone(),
                    contract_fingerprint: None,
                    component_release: manifest.component_release.clone(),
                    supported_platforms: Vec::new(),
                    manifest: manifest.clone(),
                    has_host_bundle: false,
                    compatibility_requirements: None,
                };
                ((manifest.id.clone(), manifest.version.clone()), entry)
            })
            .collect();
        let roots = if let Some(root) = root {
            vec![root]
        } else {
            let mut roots = vec![plugin_dir.catalog_dir()];
            let legacy = crate::plugin_dir::PluginDir::legacy_catalog_dir(data_dir);
            if legacy.exists() && legacy != plugin_dir.catalog_dir() {
                roots.push(legacy);
            }
            roots
        };
        let mut external = BTreeMap::new();
        for (index, root) in roots.iter().enumerate() {
            load_catalog_root(root, &mut external, index > 0)?;
        }
        Ok(Self {
            embedded,
            state: RwLock::new(Arc::new(CatalogSnapshot {
                external,
                runtime: None,
                eval_registry: Arc::new(MetricRegistry::build([])),
                document_translator: None,
            })),
            refresh_lock: tokio::sync::Mutex::new(()),
            roots,
            plugin_dir,
            host_policy: HostActivationPolicy::default(),
            disabled: std::collections::BTreeSet::new(),
        })
    }

    pub fn load_external(&self) -> Result<BTreeMap<(String, String, String), CatalogArtifact>> {
        let mut next = BTreeMap::new();
        for (index, root) in self.roots.iter().enumerate() {
            load_catalog_root(root, &mut next, index > 0)?;
        }
        next.retain(|(id, _, _), _| self.plugin_enabled(id));
        Ok(next)
    }

    pub fn plugin_enabled(&self, id: &str) -> bool {
        !self.disabled.contains(id)
    }

    pub fn configure_disabled(&mut self, ids: Vec<String>) -> Result<()> {
        ensure!(
            self.state.read().runtime.is_none(),
            "Plugin disable policy is immutable after startup"
        );
        self.disabled = ids.into_iter().collect();
        self.embedded
            .retain(|(id, _), _| !self.disabled.contains(id));
        let external = self.load_external()?;
        *self.state.write() = Arc::new(CatalogSnapshot {
            external,
            runtime: None,
            eval_registry: Arc::new(MetricRegistry::build([])),
            document_translator: None,
        });
        Ok(())
    }

    /// Set the immutable startup policy before the Catalog is shared. This
    /// preflight performs no generation staging, marker writes, or migrations.
    pub fn configure_hosts(&mut self, policy: HostActivationPolicy) -> Result<()> {
        let current = self.state.read();
        ensure!(
            current.runtime.is_none(),
            "host activation policy is immutable after startup"
        );
        self.select_host_releases(&current.external, &policy)?;
        drop(current);
        self.host_policy = policy;
        Ok(())
    }

    pub fn strict_host_activation(&self) -> bool {
        self.host_policy.strict_activation()
    }

    pub fn host_preflight_report(&self) -> Result<HostPreflightReport> {
        let current = self.state.read();
        let (releases, catalog_only_recorded) =
            self.select_host_releases(&current.external, &self.host_policy)?;
        let registry = build_eval_registry(&current.external, &releases, None)?;
        if let Some(pack) = registry.rejected.values().next() {
            anyhow::bail!(
                "eval metric pack {} {}: {}",
                pack.id,
                pack.version,
                pack.error
            );
        }
        self.host_policy.report(&releases, catalog_only_recorded)
    }

    fn select_host_releases(
        &self,
        external: &BTreeMap<(String, String, String), CatalogArtifact>,
        policy: &HostActivationPolicy,
    ) -> Result<(Vec<CatalogHostRelease>, bool)> {
        let catalog_only_recorded = self.plugin_dir.catalog_only_required()?;
        ensure!(
            !catalog_only_recorded || policy.source == HostSourcePolicy::CatalogOnly,
            "Controller previously activated catalog_only; configure its exact host policy before restarting"
        );
        let mut releases = catalog_host_releases(external);
        policy.select(&mut releases)?;
        if policy.source == HostSourcePolicy::Bootstrap && policy.require_webauthn_storage {
            self.check_bootstrap_webauthn_storage(&releases)?;
        }
        Ok((releases, catalog_only_recorded))
    }

    /// Source storage is only the pre-Catalog compatibility path. Once its ID
    /// has a release authority, missing selection must fail preflight, not get
    /// discovered after the core database has already been migrated.
    fn check_bootstrap_webauthn_storage(&self, releases: &[CatalogHostRelease]) -> Result<()> {
        let capability = crate::core_passkeys::STORAGE_CAPABILITY;
        let mut claims = Vec::new();
        for release in releases.iter().filter(|release| release.default_for_id) {
            let Some(bundle) = &release.host_bundle else {
                continue;
            };
            let host = crate::plugin_host::PluginHostSpec::from_json(
                bundle.files["host.json"].as_bytes(),
            )?;
            if host
                .native_capabilities
                .iter()
                .any(|name| name == capability)
            {
                ensure!(
                    release.entry.plugin_kind == PluginKind::AuthenticationProvider
                        && host.storage.is_some(),
                    "selected WebAuthn host does not implement authentication storage"
                );
                claims.push(release.entry.plugin_id.as_str());
            }
        }
        for (id, source) in crate::first_party_sources::HOST_SOURCES {
            if releases
                .iter()
                .any(|release| release.entry.plugin_id == *id)
                || self.plugin_dir.has_catalog_authority(id)?
            {
                continue;
            }
            let host = crate::plugin_host::PluginHostSpec::from_json(source.as_bytes())?;
            crate::core_passkeys_contract::validate_legacy_host(&host)?;
            if host
                .native_capabilities
                .iter()
                .any(|name| name == capability)
            {
                ensure!(
                    host.storage.is_some(),
                    "bootstrap WebAuthn host has no storage"
                );
                claims.push(id);
            }
        }
        ensure!(
            claims.len() == 1,
            "bootstrap requires one WebAuthn storage host; configure an exact host selection for a published storage Plugin"
        );
        Ok(())
    }

    fn record_host_authority(&self) -> Result<()> {
        if self.host_policy.source == HostSourcePolicy::CatalogOnly {
            self.plugin_dir.record_catalog_only()?;
        }
        Ok(())
    }

    /// Stage the current Catalog host inventory and attach it to this Catalog
    /// snapshot. Startup uses this after the storage backend is available.
    ///
    /// # Errors
    /// Returns without changing the visible snapshot when staging, semantic
    /// validation, or a required Plugin migration fails.
    pub async fn activate_runtime(
        &self,
        storage: &crate::plugin_storage::PluginStorage,
    ) -> Result<Arc<crate::plugin_runtime::PluginRuntime>> {
        let _refresh = self.refresh_lock.lock().await;
        let current = self.state.read().clone();
        let (releases, _) = self.select_host_releases(&current.external, &self.host_policy)?;
        let eval_registry = build_eval_registry(&current.external, &releases, Some(&current))?;
        let candidate_ids = releases
            .iter()
            .map(|release| release.entry.plugin_id.clone())
            .collect();
        let mut runtime = crate::plugin_runtime::PluginRuntime::activate_selected(
            storage,
            &releases,
            self.host_policy.source == HostSourcePolicy::Bootstrap,
            &self.disabled,
        )
        .await?;
        if let Some(previous) = current.runtime.as_deref() {
            runtime.retain_previous_generations(previous, &candidate_ids);
        }
        let runtime = Arc::new(runtime);
        self.record_host_authority()?;
        *self.state.write() = Arc::new(CatalogSnapshot {
            external: current.external.clone(),
            runtime: Some(Arc::clone(&runtime)),
            eval_registry,
            document_translator: selected_document_translator(&releases),
        });
        Ok(runtime)
    }

    /// Reload, verify, stage, and migrate a complete Catalog candidate before
    /// atomically making either its releases or host runtime visible.
    ///
    /// # Errors
    /// Leaves the previous Catalog/runtime snapshot untouched on any failure.
    pub async fn refresh_with_runtime(
        &self,
        storage: &crate::plugin_storage::PluginStorage,
    ) -> Result<usize> {
        let _refresh = self.refresh_lock.lock().await;
        let current = self.state.read().clone();
        let mut external = self.load_external()?;
        let previous_ambiguous = ambiguous_unpinned_latest(&current.external, &self.host_policy);
        for (plugin_id, version) in ambiguous_unpinned_latest(&external, &self.host_policy) {
            ensure!(
                previous_ambiguous.get(&plugin_id).map(String::as_str) == Some(version.as_str()),
                "refusing Catalog refresh: latest Plugin version {version} for {plugin_id} is ambiguous across multiple digests; remove the conflicting release or publish a bumped version"
            );
        }
        let (releases, _) = self.select_host_releases(&external, &self.host_policy)?;
        let eval_registry = build_eval_registry(&external, &releases, Some(&current))?;
        let candidate_ids = releases
            .iter()
            .map(|release| release.entry.plugin_id.clone())
            .collect();
        let mut runtime = crate::plugin_runtime::PluginRuntime::activate_selected(
            storage,
            &releases,
            self.host_policy.source == HostSourcePolicy::Bootstrap,
            &self.disabled,
        )
        .await?;
        if let Some(previous) = current.runtime.as_deref() {
            runtime.retain_previous_generations(previous, &candidate_ids);
        }
        let runtime = Arc::new(runtime);
        let count = external.len();
        self.record_host_authority()?;
        let mut accepted = self.state.write();
        // Only accepted, continuous *complete envelopes* retain a lease. All
        // fallible validation/staging above must finish before this publication.
        // Never revive a removed release from retained runtime generations.
        for (key, next) in &mut external {
            if let Some(previous) = accepted.external.get(key)
                && previous.desired == next.desired
            {
                next.incarnation = Arc::clone(&previous.incarnation);
            }
        }
        *accepted = Arc::new(CatalogSnapshot {
            external,
            runtime: Some(runtime),
            eval_registry,
            document_translator: selected_document_translator(&releases),
        });
        Ok(count)
    }

    /// Install a fail-closed empty runtime after a startup activation failure.
    pub fn install_empty_runtime(&self) -> Arc<crate::plugin_runtime::PluginRuntime> {
        let runtime = Arc::new(crate::plugin_runtime::PluginRuntime::empty());
        let mut current = self.state.write();
        *current = Arc::new(CatalogSnapshot {
            external: current.external.clone(),
            runtime: Some(Arc::clone(&runtime)),
            eval_registry: Arc::new(MetricRegistry::build([])),
            document_translator: None,
        });
        runtime
    }

    #[must_use]
    pub fn runtime(&self) -> Option<Arc<crate::plugin_runtime::PluginRuntime>> {
        self.state.read().runtime.clone()
    }

    #[must_use]
    pub fn eval_registry(&self) -> Arc<MetricRegistry> {
        Arc::clone(&self.state.read().eval_registry)
    }

    #[must_use]
    pub fn document_translator(&self) -> Option<SelectedDocumentTranslator> {
        self.state.read().document_translator.clone()
    }

    pub fn entries(&self) -> Vec<PluginCatalogEntry> {
        let snapshot = self.state.read().clone();
        self.entries_for(&snapshot.external)
    }

    #[must_use]
    pub fn inventory(&self) -> PluginCatalogInventory {
        let snapshot = self.state.read().clone();
        PluginCatalogInventory {
            entries: self.entries_for(&snapshot.external),
            runtime: snapshot.runtime.clone(),
        }
    }

    fn entries_for(
        &self,
        external: &BTreeMap<(String, String, String), CatalogArtifact>,
    ) -> Vec<PluginCatalogEntry> {
        let released_ids = external
            .values()
            .map(|artifact| artifact.entry.plugin_id.as_str())
            .collect::<BTreeSet<_>>();
        let mut entries = external
            .values()
            .map(|artifact| artifact.entry.clone())
            .collect::<Vec<_>>();
        entries.extend(
            self.embedded
                .values()
                .filter(|entry| !released_ids.contains(entry.plugin_id.as_str()))
                .cloned(),
        );
        entries.sort_by(|left, right| {
            left.plugin_id
                .cmp(&right.plugin_id)
                .then(compare_versions(
                    &left.plugin_version,
                    &right.plugin_version,
                ))
                .then(left.artifact_digest.cmp(&right.artifact_digest))
        });
        entries
    }

    pub fn released_plugins(&self) -> Vec<DesiredPlugin> {
        self.state
            .read()
            .external
            .values()
            .filter(|artifact| artifact.entry.plugin_kind.machine_installable())
            .map(|artifact| artifact.desired.clone())
            .collect()
    }

    pub fn resolve_authentication_provider(
        &self,
        plugin_id: &str,
        version: &str,
        digest: &str,
    ) -> Result<AuthenticationProviderContract> {
        let snapshot = self.state.read().clone();
        let external = &snapshot.external;
        let artifact = external
            .get(&(plugin_id.to_owned(), version.to_owned(), digest.to_owned()))
            .context("authentication Plugin release is not in the Catalog")?;
        ensure!(
            artifact.entry.plugin_kind == PluginKind::AuthenticationProvider,
            "configured Plugin is not an Authentication Provider"
        );
        artifact
            .package
            .authentication_provider()
            .cloned()
            .context("authentication Plugin payload is unavailable")
    }

    /// No latest/version fallback and no embedded/source-only contract. Trust
    /// is the currently accepted Catalog snapshot; refresh failure retains the
    /// previous snapshot under the existing Catalog policy. The result retains
    /// its original observation; callers recheck it at later effect boundaries.
    pub fn resolve_telemetry_backend(
        &self,
        plugin_id: &str,
        version: &str,
        digest: &str,
    ) -> Result<VerifiedTelemetryRelease> {
        let snapshot = self.state.read();
        let artifact = snapshot
            .external
            .get(&(plugin_id.to_owned(), version.to_owned(), digest.to_owned()))
            .context("telemetry Plugin release is not in the Catalog")?;
        let cowboy_plugin_sdk::PluginPayload::TelemetryBackend(contract) =
            &artifact.package.payload
        else {
            anyhow::bail!("configured Plugin is not a Telemetry Backend");
        };
        Ok(VerifiedTelemetryRelease {
            contract: contract.clone(),
            generation_digest: digest.to_owned(),
            contract_fingerprint: artifact.package.contract_fingerprint.clone(),
            observation: ReleaseObservation::capture(artifact),
        })
    }

    /// The signed contract of the exact MCP server generation a session
    /// binding names (`artifact_digest` is the generation digest). MCP Apps
    /// views are served only from this verified package, never from what a
    /// running server returns (docs/widget-apps-mcp.md §3).
    pub fn resolve_mcp_server(
        &self,
        plugin_id: &str,
        generation_digest: &str,
    ) -> Result<cowboy_plugin_sdk::McpServerContract> {
        let snapshot = self.state.read();
        let mut found = snapshot
            .external
            .iter()
            .filter(|((id, _, digest), _)| id == plugin_id && digest == generation_digest);
        let (_, artifact) = found
            .next()
            .context("MCP server release is not in the Catalog")?;
        let cowboy_plugin_sdk::PluginPayload::McpServer(contract) = &artifact.package.payload
        else {
            anyhow::bail!("selected Plugin is not an MCP server");
        };
        Ok(contract.clone())
    }

    /// Resolve the signed WorkspaceExtension contract for an exact Machine
    /// installation generation. There is no latest or source-manifest fallback.
    pub fn resolve_workspace_extension(
        &self,
        plugin_id: &str,
        generation_digest: &str,
    ) -> Result<cowboy_plugin_sdk::WorkspaceExtensionContract> {
        let snapshot = self.state.read();
        let (_, artifact) = snapshot
            .external
            .iter()
            .find(|((id, _, digest), _)| id == plugin_id && digest == generation_digest)
            .context("workspace extension release is not in the Catalog")?;
        let cowboy_plugin_sdk::PluginPayload::WorkspaceExtension(contract) =
            &artifact.package.payload
        else {
            anyhow::bail!("selected Plugin is not a Workspace Extension");
        };
        Ok(contract.clone())
    }

    /// Resolve an exact signed ReviewExtension contract, never an embedded
    /// manifest or another generation. Callers still attest its installation
    /// and evaluate the closed driver in the current session's context.
    pub fn resolve_review_extension(
        &self,
        plugin_id: &str,
        generation_digest: &str,
    ) -> Result<cowboy_plugin_sdk::ReviewExtensionContract> {
        let snapshot = self.state.read();
        let (_, artifact) = snapshot
            .external
            .iter()
            .find(|((id, _, digest), _)| id == plugin_id && digest == generation_digest)
            .context("review extension release is not in the Catalog")?;
        let cowboy_plugin_sdk::PluginPayload::ReviewExtension(contract) = &artifact.package.payload
        else {
            anyhow::bail!("selected Plugin is not a Review Extension");
        };
        Ok(contract.clone())
    }

    pub fn published_artifact_path(&self, digest: &str, name: &str) -> Option<PathBuf> {
        let digest = digest.strip_prefix("sha256:").unwrap_or(digest);
        if digest.len() != 64
            || !digest.bytes().all(|byte| byte.is_ascii_hexdigit())
            || name.is_empty()
            || name.len() > 255
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        {
            return None;
        }
        let relative = Path::new("artifacts")
            .join(digest.to_ascii_lowercase())
            .join(name);
        // Download from the same ordered roots used to read the Catalog. A
        // default-layout migration must not strand immutable published URLs in
        // the still-readable legacy root. An explicit root remains exclusive.
        // Only absence permits fallback: a present but unreadable/non-file
        // primary candidate must reach the normal HTTP error path instead.
        self.roots
            .iter()
            .map(|root| root.join(&relative))
            .find(|path| {
                !matches!(fs::symlink_metadata(path), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
            })
            .or_else(|| Some(self.catalog_root().join(relative)))
    }

    pub fn catalog_root(&self) -> PathBuf {
        self.roots
            .first()
            .cloned()
            .expect("plugin catalog has a primary root")
    }

    #[must_use]
    #[cfg(any(test, feature = "test-support"))]
    pub fn host_releases(&self) -> Vec<CatalogHostRelease> {
        catalog_host_releases(&self.state.read().external)
    }

    pub fn resolve(
        &self,
        plugin_id: &str,
        version: Option<&str>,
        digest: Option<&str>,
    ) -> Result<DesiredPlugin> {
        let snapshot = self.state.read().clone();
        let external = &snapshot.external;
        let mut candidates = external
            .values()
            .filter(|artifact| artifact.entry.plugin_id == plugin_id)
            .filter(|artifact| version.is_none_or(|value| artifact.entry.plugin_version == value))
            .filter(|artifact| {
                digest.is_none_or(|value| artifact.entry.artifact_digest.as_deref() == Some(value))
            })
            .collect::<Vec<_>>();
        candidates.sort_by(|left, right| {
            compare_versions(&left.entry.plugin_version, &right.entry.plugin_version)
                .then(left.entry.artifact_digest.cmp(&right.entry.artifact_digest))
        });
        let selected = candidates.pop().ok_or_else(|| {
            anyhow::anyhow!(if self.embedded.keys().any(|(id, _)| id == plugin_id) {
                "Plugin is known, but no signed runtime release is published"
            } else {
                "Plugin release is not in the Catalog"
            })
        })?;
        if digest.is_none() {
            ensure!(
                !candidates.iter().any(|candidate| {
                    candidate.entry.plugin_version == selected.entry.plugin_version
                        && candidate.entry.artifact_digest != selected.entry.artifact_digest
                }),
                "latest Plugin version is ambiguous; select its exact version and digest"
            );
        }
        Ok(selected.desired.clone())
    }
}

/// Two selected translators select none: documents never go to a service by
/// the order of its name.
fn selected_document_translator(
    releases: &[CatalogHostRelease],
) -> Option<SelectedDocumentTranslator> {
    let mut selected = releases.iter().filter(|release| {
        release.default_for_id && release.entry.plugin_kind == PluginKind::DocumentTranslator
    });
    let translator = selected.next()?;
    if let Some(other) = selected.next() {
        tracing::warn!(
            first = translator.entry.plugin_id,
            second = other.entry.plugin_id,
            "more than one document translator is selected; none is used"
        );
        return None;
    }
    Some(SelectedDocumentTranslator {
        id: translator.entry.plugin_id.clone(),
        version: translator.entry.plugin_version.clone(),
    })
}

fn build_eval_registry(
    external: &BTreeMap<(String, String, String), CatalogArtifact>,
    releases: &[CatalogHostRelease],
    previous: Option<&CatalogSnapshot>,
) -> Result<Arc<MetricRegistry>> {
    let packs = releases.iter().filter_map(|release| {
        let entry = &release.entry;
        if !release.default_for_id || entry.plugin_kind != PluginKind::EvalMetricPack {
            return None;
        }
        let key = (
            entry.plugin_id.clone(),
            entry.plugin_version.clone(),
            entry
                .artifact_digest
                .clone()
                .expect("verified artifact digest"),
        );
        let pack = external[&key]
            .package
            .eval_metric_pack()
            .expect("verified payload kind");
        Some((
            PackGeneration {
                id: key.0,
                version: key.1,
                generation_digest: key.2,
            },
            pack,
        ))
    });
    let registry = MetricRegistry::build(packs);
    if let Some(previous) = previous.filter(|snapshot| snapshot.runtime.is_some()) {
        for pack in registry.rejected.values() {
            // A startup rejection can survive unrelated Catalog refreshes.
            // An invalid new selection must leave the live snapshot untouched.
            ensure!(
                previous.eval_registry.rejected.get(&pack.id) == Some(pack),
                "eval metric pack {} {}: {}",
                pack.id,
                pack.version,
                pack.error
            );
        }
        if previous.eval_registry.digest == registry.digest
            && previous.eval_registry.rejected == registry.rejected
        {
            return Ok(Arc::clone(&previous.eval_registry));
        }
    }
    Ok(Arc::new(registry))
}

/// The publisher comes from the unsigned manifest and selects the key that
/// verifies its own release, so a path here would choose the trust root.
fn trusted_publisher_key(trust_root: &Path, publisher: &str) -> Result<PathBuf> {
    ensure!(
        publisher.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        }),
        "invalid plugin publisher"
    );
    Ok(trust_root.join(format!("{publisher}.pub")))
}

fn load_catalog_root(
    root: &Path,
    next: &mut BTreeMap<(String, String, String), CatalogArtifact>,
    skip_duplicates: bool,
) -> Result<()> {
    let trust_root = root.join("trusted-publishers");
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(error)
                .with_context(|| format!("reading Plugin Catalog {}", root.display()));
        }
    };
    for entry in entries {
        let path = entry?.path();
        if path.extension().and_then(|value| value.to_str()) != Some("cowboy-plugin") {
            continue;
        }
        let release_path = path.with_extension("release.json");
        // Publication installs this commit marker last. Inspect its format
        // before the package: newer packages may be opaque to this reader.
        // Unsupported releases grant no identity, host or install authority.
        let Some(release) = read_supported_release(&release_path)? else {
            continue;
        };
        let bytes = fs::read(&path)
            .with_context(|| format!("reading Plugin artifact {}", path.display()))?;
        if requires_newer_provider_sdk(&bytes)? {
            // The package is opaque to this reader. It contributes neither a
            // Catalog identity nor host/install authority. An exact active
            // host pin still fails closed if only an unsupported release exists.
            ensure!(
                PluginPackage::artifact_digest(&bytes) == release.package_digest,
                "unsupported Plugin package digest mismatch"
            );
            tracing::warn!("newer Provider SDK package skipped by Catalog reader");
            continue;
        }
        let package = PluginPackage::from_bytes(&bytes)
            .with_context(|| format!("validating Plugin artifact {}", path.display()))?;
        release
            .validate_bytes(&bytes)
            .with_context(|| format!("validating Plugin release {}", release_path.display()))?;
        let key_path = trusted_publisher_key(&trust_root, &package.manifest.publisher)?;
        let public_key = fs::read_to_string(&key_path)
            .with_context(|| format!("reading trusted publisher {}", key_path.display()))?;
        ensure!(
            verify_namespaced(
                &public_key,
                PLUGIN_RELEASE_SIGNATURE_NAMESPACE,
                &release.proof(),
                &release.signature,
            )?,
            "Plugin release signature is invalid"
        );
        let host_bundle = PluginHostBundle::load_bytes_for_package(
            &path.with_extension("hostbundle.json"),
            &package.manifest.id,
            &package.manifest.version,
            &PluginPackage::artifact_digest(&bytes),
            release.host_bundle_digest.as_deref(),
        )?;
        let artifact = catalog_artifact(package, bytes, release, &public_key, host_bundle)?;
        let key = (
            artifact.entry.plugin_id.clone(),
            artifact.entry.plugin_version.clone(),
            artifact
                .entry
                .artifact_digest
                .clone()
                .context("released Plugin has no artifact digest")?,
        );
        if next.contains_key(&key) {
            ensure!(
                skip_duplicates,
                "duplicate Plugin release in {}",
                path.display()
            );
            continue;
        }
        next.insert(key, artifact);
    }
    Ok(())
}

pub fn requires_newer_provider_sdk(bytes: &[u8]) -> Result<bool> {
    // Inspect only the existing typed format discriminator, before decoding a
    // future Provider vocabulary. Derived structs reject duplicate identity
    // fields; unknown future fields confer no authority and remain opaque.
    #[derive(serde::Deserialize)]
    struct PackageHeader {
        payload: PayloadHeader,
    }
    #[derive(serde::Deserialize)]
    struct PayloadHeader {
        kind: PluginKind,
        contract: ContractHeader,
    }
    #[derive(serde::Deserialize)]
    struct ContractHeader {
        manifest: Option<ManifestHeader>,
    }
    #[derive(serde::Deserialize)]
    struct ManifestHeader {
        sdk_version: String,
    }
    let header: PackageHeader =
        serde_json::from_slice(bytes).context("decoding Plugin payload SDK header")?;
    if header.payload.kind != PluginKind::AgentProvider {
        return Ok(false);
    }
    let version = header
        .payload
        .contract
        .manifest
        .context("Agent Plugin is missing its Provider manifest")?
        .sdk_version;
    ensure!(version.len() <= 128, "Provider SDK version is too long");
    let requested = semver::Version::parse(&version).context("invalid Provider SDK version")?;
    let supported = semver::Version::parse(cowboy_provider_sdk::PROVIDER_SDK_VERSION)?;
    Ok(requested > supported)
}

pub fn read_supported_release(path: &Path) -> Result<Option<PluginRelease>> {
    read_release_at_most(path, cowboy_plugin_sdk::RELEASE_SCHEMA_VERSION)
}

fn read_release_at_most(path: &Path, max_schema: u16) -> Result<Option<PluginRelease>> {
    use std::io::Read as _;
    use std::os::unix::fs::OpenOptionsExt as _;

    const MAX_ENVELOPE_BYTES: u64 = 1024 * 1024;
    let file = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).context("opening Plugin release marker"),
    };
    ensure!(
        file.metadata()?.is_file(),
        "Plugin release marker must be a regular file"
    );
    let mut bytes = Vec::new();
    file.take(MAX_ENVELOPE_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_ENVELOPE_BYTES,
        "Plugin release marker is too large"
    );
    // Deliberately inspect only the format discriminator. Serde still rejects
    // absent, duplicate, non-integer and negative schema fields. No unsigned
    // Plugin ID, version, URL or other future field influences the inventory.
    #[derive(serde::Deserialize)]
    struct Header {
        release_schema: u32,
    }
    let header: Header =
        serde_json::from_slice(&bytes).context("decoding Plugin release header")?;
    ensure!(header.release_schema > 0, "invalid Plugin release schema");
    if header.release_schema > u32::from(max_schema) {
        tracing::warn!(
            schema = header.release_schema,
            "unsupported Plugin release skipped by Catalog reader"
        );
        return Ok(None);
    }
    Ok(Some(
        serde_json::from_slice(&bytes).context("decoding supported Plugin release")?,
    ))
}

fn catalog_artifact(
    package: PluginPackage,
    bytes: Vec<u8>,
    release: PluginRelease,
    public_key: &str,
    host_bundle: Option<(PluginHostBundle, Vec<u8>)>,
) -> Result<CatalogArtifact> {
    let (host_bundle, host_bundle_bytes) = host_bundle
        .map(|(bundle, bytes)| (Some(bundle), Some(bytes)))
        .unwrap_or((None, None));
    let compatibility_requirements =
        plugin_compatibility_requirements(&package, &release, host_bundle.as_ref())?;
    let entry = PluginCatalogEntry {
        plugin_id: release.plugin_id.clone(),
        plugin_version: release.plugin_version.clone(),
        plugin_kind: release.plugin_kind,
        package_digest: Some(release.package_digest.clone()),
        artifact_digest: Some(release.artifact_digest.clone()),
        release_state: PluginReleaseState::Ready,
        release_detail: None,
        publisher: release.publisher.clone(),
        contract_fingerprint: Some(release.contract_fingerprint.clone()),
        component_release: release.component_release.clone(),
        supported_platforms: release.supported_platforms.clone(),
        manifest: package.manifest.clone(),
        has_host_bundle: host_bundle.is_some(),
        compatibility_requirements: Some(compatibility_requirements),
    };
    Ok(CatalogArtifact {
        entry,
        desired: DesiredPlugin {
            release,
            package_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
            publisher_public_key: crate::machine_auth::validate_public_key(public_key)?,
            host_bundle_base64: host_bundle_bytes
                .map(|bytes| base64::engine::general_purpose::STANDARD.encode(bytes)),
        },
        package,
        host_bundle,
        incarnation: Arc::new(()),
    })
}

pub fn desired_plugin_compatibility(
    desired: &DesiredPlugin,
) -> Result<(PluginPackage, PluginCompatibilityRequirements)> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&desired.package_base64)
        .context("decoding Catalog Plugin package")?;
    let package = desired
        .release
        .validate_bytes(&bytes)
        .context("validating Catalog Plugin release")?;
    let host_bytes = desired
        .host_bundle_base64
        .as_deref()
        .map(|encoded| {
            ensure!(
                encoded.len() <= MAX_HOST_BUNDLE_BYTES.saturating_mul(4).div_ceil(3) + 4,
                "encoded Catalog Plugin host bundle is too large"
            );
            base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .context("decoding Catalog Plugin host bundle")
        })
        .transpose()?;
    let host = PluginHostBundle::from_bytes_for_package(
        host_bytes.as_deref(),
        &package.manifest.id,
        &package.manifest.version,
        &desired.release.package_digest,
        desired.release.host_bundle_digest.as_deref(),
    )?;
    let requirements =
        plugin_compatibility_requirements(&package, &desired.release, host.as_ref())?;
    Ok((package, requirements))
}

fn plugin_compatibility_requirements(
    package: &PluginPackage,
    release: &PluginRelease,
    host: Option<&PluginHostBundle>,
) -> Result<PluginCompatibilityRequirements> {
    package.validate_host_contract(host.map(|host| &host.files))?;
    let host_schema = host
        .map(|host| {
            crate::plugin_host::PluginHostSpec::from_json(host.files["host.json"].as_bytes())
                .map(|spec| spec.schema_version)
        })
        .transpose()?;
    PluginCompatibilityRequirements::for_release(
        package,
        release,
        host.map(|_| HOST_BUNDLE_SCHEMA_VERSION),
        host_schema,
    )
}

fn catalog_host_releases(
    external: &BTreeMap<(String, String, String), CatalogArtifact>,
) -> Vec<CatalogHostRelease> {
    let mut defaults = BTreeMap::<&str, Option<(&str, &str)>>::new();
    let mut grouped = BTreeMap::<&str, Vec<&CatalogArtifact>>::new();
    for artifact in external.values() {
        grouped
            .entry(artifact.entry.plugin_id.as_str())
            .or_default()
            .push(artifact);
    }
    for (plugin_id, artifacts) in grouped {
        let identity = latest_unique_release_identity(artifacts.iter().filter_map(|artifact| {
            Some((
                artifact.entry.plugin_version.as_str(),
                artifact.entry.artifact_digest.as_deref()?,
            ))
        }));
        if identity.is_none() {
            tracing::error!(
                plugin_id,
                "latest Plugin version is ambiguous; an exact host selection is required for an ID default"
            );
        }
        defaults.insert(plugin_id, identity);
    }
    external
        .values()
        .map(|artifact| {
            let identity = artifact
                .entry
                .artifact_digest
                .as_deref()
                .map(|digest| (artifact.entry.plugin_version.as_str(), digest));
            CatalogHostRelease {
                entry: artifact.entry.clone(),
                host_bundle: artifact.host_bundle.clone(),
                default_for_id: defaults
                    .get(artifact.entry.plugin_id.as_str())
                    .copied()
                    .flatten()
                    == identity,
            }
        })
        .collect()
}

fn compare_versions(left: &str, right: &str) -> std::cmp::Ordering {
    semver::Version::parse(left)
        .expect("validated Plugin semantic version")
        .cmp(&semver::Version::parse(right).expect("validated Plugin semantic version"))
}

pub fn latest_unique_release_identity<'a>(
    candidates: impl Iterator<Item = (&'a str, &'a str)>,
) -> Option<(&'a str, &'a str)> {
    let mut latest = None;
    let mut ambiguous = false;
    for candidate in candidates {
        let Some(current) = latest else {
            latest = Some(candidate);
            continue;
        };
        match compare_versions(candidate.0, current.0) {
            std::cmp::Ordering::Greater => {
                latest = Some(candidate);
                ambiguous = false;
            }
            std::cmp::Ordering::Equal if candidate.1 != current.1 => {
                ambiguous = true;
            }
            std::cmp::Ordering::Equal | std::cmp::Ordering::Less => {}
        }
    }
    (!ambiguous).then_some(latest).flatten()
}

fn ambiguous_unpinned_latest(
    external: &BTreeMap<(String, String, String), CatalogArtifact>,
    policy: &HostActivationPolicy,
) -> BTreeMap<String, String> {
    let mut latest = BTreeMap::<&str, (&str, &str, bool)>::new();
    for (id, version, digest) in external.keys() {
        if policy.has_pin(id) {
            continue;
        }
        latest
            .entry(id.as_str())
            .and_modify(
                |(cur_ver, cur_dig, ambig)| match compare_versions(version, cur_ver) {
                    std::cmp::Ordering::Greater => {
                        *cur_ver = version.as_str();
                        *cur_dig = digest.as_str();
                        *ambig = false;
                    }
                    std::cmp::Ordering::Equal if digest.as_str() != *cur_dig => *ambig = true,
                    std::cmp::Ordering::Equal | std::cmp::Ordering::Less => {}
                },
            )
            .or_insert((version.as_str(), digest.as_str(), false));
    }
    latest
        .into_iter()
        .filter(|(_, (_, _, ambig))| *ambig)
        .map(|(id, (ver, _, _))| (id.to_owned(), ver.to_owned()))
        .collect()
}

#[cfg(test)]
mod publisher_key_tests {
    use super::trusted_publisher_key;
    use std::path::Path;

    #[test]
    fn a_publisher_cannot_name_a_key_outside_the_trust_root() {
        let root = Path::new("/catalog/trusted-publishers");
        assert_eq!(
            trusted_publisher_key(root, "dravengarden-cardea-v2").unwrap(),
            root.join("dravengarden-cardea-v2.pub")
        );
        for publisher in ["../../tmp/attacker", "/tmp/attacker", "a/b", "a.b", "", " "] {
            assert!(
                trusted_publisher_key(root, publisher).is_err(),
                "{publisher:?}"
            );
        }
    }
}

#[cfg(test)]
mod release_tests {
    use super::*;
    use cowboy_plugin_sdk::{PluginPayload, PluginRuntimeArtifacts};

    fn write_fixture_release(
        directory: &Path,
        publisher: &crate::machine_auth::MachineIdentity,
        manifest: &str,
        payload: PluginPayload,
    ) -> PluginRelease {
        let supported_platforms = match &payload {
            PluginPayload::WorkspaceExtension(contract) => contract.supported_platforms.clone(),
            PluginPayload::ReviewExtension(contract) => contract.supported_platforms.clone(),
            PluginPayload::EvalMetricPack(_) | PluginPayload::DocumentTranslator(_) => Vec::new(),
            _ => unreachable!("declarative plugin fixture"),
        };
        let manifest: PluginManifest = serde_json::from_str(manifest).unwrap();
        let package = PluginPackage::new(
            manifest.clone(),
            manifest.component_release.clone(),
            payload,
        )
        .unwrap();
        let bytes = package.canonical_bytes().unwrap();
        let mut release = PluginRelease {
            release_schema: package.minimum_release_schema(),
            plugin_id: manifest.id.clone(),
            plugin_version: manifest.version,
            plugin_kind: manifest.kind,
            package_digest: PluginPackage::artifact_digest(&bytes),
            artifact_digest: String::new(),
            artifact_url: format!("https://plugins.example.test/{}.cowboy-plugin", manifest.id),
            publisher: manifest.publisher,
            contract_fingerprint: package.contract_fingerprint,
            component_release: package.component_release,
            host_bundle_digest: None,
            signature: String::new(),
            runtime_artifacts: supported_platforms
                .iter()
                .map(|target| PluginRuntimeArtifacts {
                    os: target.os.clone(),
                    architecture: target.architecture.clone(),
                    components: vec![],
                })
                .collect(),
            supported_platforms,
        };
        release.artifact_digest = release.computed_artifact_digest().unwrap();
        release.signature = publisher
            .sign_namespaced(PLUGIN_RELEASE_SIGNATURE_NAMESPACE, &release.proof())
            .unwrap();
        fs::write(
            directory.join(format!("{}.cowboy-plugin", manifest.id)),
            bytes,
        )
        .unwrap();
        let marker = directory.join(format!("{}.release.json", manifest.id));
        fs::write(&marker, serde_json::to_vec(&release).unwrap()).unwrap();
        assert!(
            read_release_at_most(&marker, release.release_schema - 1)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            read_supported_release(&marker).unwrap(),
            Some(release.clone())
        );
        release
    }

    #[test]
    fn exact_review_contract_readers_use_verified_schema_eight_releases() {
        let root = tempfile::tempdir().unwrap();
        let publisher =
            crate::machine_auth::MachineIdentity::load_or_create(&root.path().join("publisher"))
                .unwrap();
        let catalog_root = root.path().join("catalog");
        let trust = catalog_root.join("trusted-publishers");
        fs::create_dir_all(&trust).unwrap();
        fs::write(trust.join("cowboy-first-party.pub"), publisher.public_key()).unwrap();
        let workspace: cowboy_plugin_sdk::WorkspaceExtensionContract =
            serde_json::from_str(include_str!("../plugins/github/contract.json")).unwrap();
        let review: cowboy_plugin_sdk::ReviewExtensionContract =
            serde_json::from_str(include_str!("../plugins/vasco/contract.json")).unwrap();
        let github = write_fixture_release(
            &catalog_root,
            &publisher,
            include_str!("../plugins/github/plugin.json"),
            PluginPayload::WorkspaceExtension(workspace.clone()),
        );
        let vasco = write_fixture_release(
            &catalog_root,
            &publisher,
            include_str!("../plugins/vasco/plugin.json"),
            PluginPayload::ReviewExtension(review.clone()),
        );
        let mut external = BTreeMap::new();
        load_catalog_root(&catalog_root, &mut external, false).unwrap();
        // Exercise exact lookup against a genuinely signature-verified
        // external snapshot, independently of the source-only manifest list.
        let catalog = PluginCatalog {
            embedded: BTreeMap::new(),
            state: RwLock::new(Arc::new(CatalogSnapshot {
                external,
                runtime: None,
                eval_registry: Arc::new(MetricRegistry::build([])),
                document_translator: None,
            })),
            refresh_lock: tokio::sync::Mutex::new(()),
            roots: vec![catalog_root],
            plugin_dir: crate::plugin_dir::PluginDir::inspect(root.path()),
            host_policy: HostActivationPolicy::default(),
            disabled: BTreeSet::new(),
        };
        assert_eq!(
            catalog
                .resolve_workspace_extension("github", &github.artifact_digest)
                .unwrap(),
            workspace
        );
        assert_eq!(
            catalog
                .resolve_review_extension("vasco", &vasco.artifact_digest)
                .unwrap(),
            review
        );
        assert!(
            catalog
                .resolve_review_extension("github", &github.artifact_digest)
                .is_err()
        );
        assert!(
            catalog
                .resolve_workspace_extension("vasco", &vasco.artifact_digest)
                .is_err()
        );
        assert!(
            catalog
                .resolve_review_extension("vasco", &github.artifact_digest)
                .is_err()
        );
        assert!(
            catalog
                .resolve_workspace_extension("github", &vasco.artifact_digest)
                .is_err()
        );
        *catalog.state.write() = Arc::new(CatalogSnapshot {
            external: BTreeMap::new(),
            runtime: None,
            eval_registry: Arc::new(MetricRegistry::build([])),
            document_translator: None,
        });
        assert!(
            catalog
                .resolve_review_extension("vasco", &vasco.artifact_digest)
                .is_err()
        );
    }

    #[test]
    fn release_schema_eight_is_opaque_to_a_schema_seven_reader() {
        let root = tempfile::tempdir().unwrap();
        let marker = root.path().join("review.release.json");
        fs::write(
            &marker,
            br#"{"release_schema":8,"plugin_kind":"review_extension","future_field":true}"#,
        )
        .unwrap();
        assert!(read_release_at_most(&marker, 7).unwrap().is_none());
        assert!(read_supported_release(&marker).is_err());
    }
    #[tokio::test]
    async fn metric_pack_publication_and_activation_are_distinct() {
        let root = tempfile::tempdir().unwrap();
        let publisher =
            crate::machine_auth::MachineIdentity::load_or_create(&root.path().join("publisher"))
                .unwrap();
        let catalog_root = root.path().join("catalog");
        let trust = catalog_root.join("trusted-publishers");
        fs::create_dir_all(&trust).unwrap();
        fs::write(trust.join("fixture.pub"), publisher.public_key()).unwrap();
        let mut catalog = PluginCatalog {
            embedded: BTreeMap::new(),
            state: RwLock::new(Arc::new(CatalogSnapshot {
                external: BTreeMap::new(),
                runtime: None,
                eval_registry: Arc::new(MetricRegistry::build([])),
                document_translator: None,
            })),
            refresh_lock: tokio::sync::Mutex::new(()),
            roots: vec![catalog_root.clone()],
            plugin_dir: crate::plugin_dir::PluginDir::inspect(root.path()),
            host_policy: HostActivationPolicy::default(),
            disabled: BTreeSet::new(),
        };
        catalog.host_policy.source = HostSourcePolicy::CatalogOnly;
        catalog.initialize().unwrap();
        let storage =
            crate::plugin_storage::PluginStorage::sqlite_files(catalog.plugin_dir.clone());
        catalog.activate_runtime(&storage).await.unwrap();
        let empty = catalog.eval_registry();

        let valid = eval_fixture(&catalog_root, &publisher, "evals-valid", "turn");
        assert_eq!(valid.release_schema, 9);
        assert_eq!(catalog.refresh_with_runtime(&storage).await.unwrap(), 1);
        assert!(Arc::ptr_eq(&empty, &catalog.eval_registry()));
        assert!(catalog.released_plugins().is_empty());

        // Simulate a new exact selection at the same Catalog publication boundary.
        let pin = |release: &PluginRelease| crate::plugin_activation::HostReleasePin {
            plugin_id: release.plugin_id.clone(),
            plugin_version: release.plugin_version.clone(),
            artifact_digest: release.artifact_digest.clone(),
        };
        catalog.host_policy.pin(pin(&valid), true).unwrap();
        catalog.refresh_with_runtime(&storage).await.unwrap();
        let active = catalog.eval_registry();
        assert!(active.metric("evals-valid/metric").is_some());
        assert!(empty.declarations().is_empty());
        assert_ne!(empty.digest, active.digest);

        let invalid = eval_fixture(&catalog_root, &publisher, "evals-invalid", "unknown");
        assert_eq!(catalog.refresh_with_runtime(&storage).await.unwrap(), 2);
        assert!(Arc::ptr_eq(&active, &catalog.eval_registry()));
        catalog.host_policy.pin(pin(&invalid), true).unwrap();
        let error = catalog.refresh_with_runtime(&storage).await.unwrap_err();
        assert!(error.to_string().contains("unknown family"));
        assert!(Arc::ptr_eq(&active, &catalog.eval_registry()));

        // At restart an invalid persisted selection is reported without
        // preventing valid packs or other Controller hosts from activating.
        let external = catalog.load_external().unwrap();
        *catalog.state.write() = Arc::new(CatalogSnapshot {
            external,
            runtime: None,
            eval_registry: Arc::clone(&empty),
            document_translator: None,
        });
        assert!(catalog.host_preflight_report().is_err());
        catalog.activate_runtime(&storage).await.unwrap();
        let restarted = catalog.eval_registry();
        assert!(restarted.metric("evals-valid/metric").is_some());
        assert!(restarted.metric("evals-invalid/metric").is_none());
        assert!(
            restarted.rejected["evals-invalid"]
                .error
                .contains("unknown family")
        );
        assert_eq!(restarted.digest, active.digest);

        catalog.host_policy = HostActivationPolicy::default();
        catalog.host_policy.source = HostSourcePolicy::CatalogOnly;
        catalog.refresh_with_runtime(&storage).await.unwrap();
        assert!(catalog.eval_registry().declarations().is_empty());
        assert!(active.metric("evals-valid/metric").is_some());
    }

    fn translator_fixture(
        directory: &Path,
        publisher: &crate::machine_auth::MachineIdentity,
        id: &str,
    ) -> PluginRelease {
        let manifest = serde_json::json!({
            "schema_version": 1, "id": id, "version": "1.0.0",
            "component_release": "3.273.0", "publisher": "fixture",
            "kind": "document_translator", "entrypoint": "contract.json",
            "components": [
                {"id": "cowboy.plugin-contract", "version": "1.18.0"},
                {"id": "cowboy.plugin-sdk", "version": cowboy_plugin_sdk::PLUGIN_SDK_VERSION}
            ]
        });
        let contract = serde_json::from_value(serde_json::json!({
            "schema_version": 1, "id": id, "version": "1.0.0",
            "display_name": "Fixture", "description": "Fixture",
            "protocol": "torres_http_v1", "target_languages": ["zh-CN"]
        }))
        .unwrap();
        write_fixture_release(
            directory,
            publisher,
            &manifest.to_string(),
            PluginPayload::DocumentTranslator(contract),
        )
    }

    #[tokio::test]
    async fn a_document_translator_needs_an_exact_and_single_selection() {
        let root = tempfile::tempdir().unwrap();
        let publisher =
            crate::machine_auth::MachineIdentity::load_or_create(&root.path().join("publisher"))
                .unwrap();
        let catalog_root = root.path().join("catalog");
        let trust = catalog_root.join("trusted-publishers");
        fs::create_dir_all(&trust).unwrap();
        fs::write(trust.join("fixture.pub"), publisher.public_key()).unwrap();
        let mut catalog = PluginCatalog {
            embedded: BTreeMap::new(),
            state: RwLock::new(Arc::new(CatalogSnapshot {
                external: BTreeMap::new(),
                runtime: None,
                eval_registry: Arc::new(MetricRegistry::build([])),
                document_translator: None,
            })),
            refresh_lock: tokio::sync::Mutex::new(()),
            roots: vec![catalog_root.clone()],
            plugin_dir: crate::plugin_dir::PluginDir::inspect(root.path()),
            host_policy: HostActivationPolicy::default(),
            disabled: BTreeSet::new(),
        };
        catalog.host_policy.source = HostSourcePolicy::CatalogOnly;
        catalog.initialize().unwrap();
        let storage =
            crate::plugin_storage::PluginStorage::sqlite_files(catalog.plugin_dir.clone());
        catalog.activate_runtime(&storage).await.unwrap();

        let first = translator_fixture(&catalog_root, &publisher, "first");
        let second = translator_fixture(&catalog_root, &publisher, "second");
        assert_eq!(first.release_schema, 10);
        assert_eq!(catalog.refresh_with_runtime(&storage).await.unwrap(), 2);
        assert_eq!(catalog.document_translator(), None);
        assert!(catalog.released_plugins().is_empty());

        let pin = |release: &PluginRelease| crate::plugin_activation::HostReleasePin {
            plugin_id: release.plugin_id.clone(),
            plugin_version: release.plugin_version.clone(),
            artifact_digest: release.artifact_digest.clone(),
        };
        catalog.host_policy.pin(pin(&first), true).unwrap();
        catalog.refresh_with_runtime(&storage).await.unwrap();
        assert_eq!(
            catalog.document_translator(),
            Some(SelectedDocumentTranslator {
                id: "first".to_owned(),
                version: "1.0.0".to_owned(),
            })
        );

        catalog.host_policy.pin(pin(&second), true).unwrap();
        catalog.refresh_with_runtime(&storage).await.unwrap();
        assert_eq!(catalog.document_translator(), None);
    }

    fn eval_fixture(
        directory: &Path,
        publisher: &crate::machine_auth::MachineIdentity,
        id: &str,
        family: &str,
    ) -> PluginRelease {
        let manifest = serde_json::json!({
            "schema_version": 1, "id": id, "version": "1.0.0",
            "component_release": "3.232.0", "publisher": "fixture",
            "kind": "eval_metric_pack", "entrypoint": "pack.json",
            "components": [
                {"id": "cowboy.plugin-contract", "version": "1.16.0"},
                {"id": "cowboy.plugin-sdk", "version": cowboy_plugin_sdk::PLUGIN_SDK_VERSION}
            ]
        });
        let pack = serde_json::from_value(serde_json::json!({
            "schema": "matrix.eval_metric_pack/v1", "registry_api": 1,
            "metrics": [{
                "id": "metric", "version": 1, "title": "Duration", "description": "Fixture",
                "domain": "fixture", "role": "diagnostic", "statistic": "mean_per_unit",
                "numerator": {"family": family, "sum": ["duration_ms"], "where": {}},
                "unit": "ms", "direction": "neutral", "strata": [],
                "population": {"session_origin": ["interactive"]}, "min_units": 30,
                "lifecycle": "active", "owner": "fixture"
            }]
        }))
        .unwrap();
        write_fixture_release(
            directory,
            publisher,
            &manifest.to_string(),
            PluginPayload::EvalMetricPack(pack),
        )
    }
}
