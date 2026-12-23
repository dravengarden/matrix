//! Generic, signed Cowboy plugin package and release contracts.
//!
//! Agent Provider data is one typed payload kind. It does not own the Catalog,
//! release, installation, or Machine lifecycle.

#![warn(clippy::pedantic)]

mod authentication_host;
mod cli_auth;
mod code_intelligence;
mod compatibility;
mod document_translator;
mod eval_metric_pack;
#[cfg(test)]
mod execution_tests;
pub mod host;
mod host_usage;
mod machine_browser;
mod mcp_discovery;
mod mcp_server;
pub use mcp_discovery::{McpToolDefinition, validate_mcp_discovery};
mod payload_validation;
mod review_extension;
mod session_extension;
mod telemetry;
mod workspace_extension;

pub use cli_auth::{
    CliAuthCondition, CliAuthOutcome, CliAuthProbeState, CliAuthRule, CliAuthRuleSet, CliAuthSource,
};
pub use code_intelligence::*;
pub use document_translator::*;
pub use eval_metric_pack::*;
pub use host::*;
pub use machine_browser::*;
pub use mcp_server::*;
use payload_validation::validate_payload;
pub use review_extension::*;
pub use session_extension::*;
pub use telemetry::*;
pub use workspace_extension::*;

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context as _, Result, bail, ensure};
use cowboy_provider_sdk::{
    AgentRuntimeBinding, PlatformRuntimeArtifacts, PlatformTarget, PrivateComponentKind,
    ProviderArtifactFormat, ProviderArtifactProbe, ProviderPackage,
    RUNTIME_BINDING_SCHEMA_VERSION as PROVIDER_RUNTIME_BINDING_SCHEMA_VERSION,
    ReleasedPrivateComponent,
};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

pub const PLUGIN_SDK_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const MANIFEST_SCHEMA_VERSION: u16 = 1;
pub const PACKAGE_SCHEMA_VERSION: u16 = 1;
pub const RELEASE_SCHEMA_MIN_VERSION: u16 = 1;
pub const RELEASE_SCHEMA_VERSION: u16 = DOCUMENT_TRANSLATOR_RELEASE_SCHEMA_VERSION;
pub const HOST_RELEASE_SCHEMA_VERSION: u16 = 2;
pub const WORKSPACE_RELEASE_SCHEMA_VERSION: u16 = 3;
/// Old Catalog readers must skip execution-capable Agent payloads before
/// decoding their new closed capability vocabulary.
pub const EXECUTION_RELEASE_SCHEMA_VERSION: u16 = 4;
/// Old Catalog readers must skip session-extension kinds they cannot decode.
pub const SESSION_EXTENSION_RELEASE_SCHEMA_VERSION: u16 = 5;
/// Old Catalog readers must skip the Machine browser kind, whose runtime
/// artifact and host requirements they cannot decode.
pub const MACHINE_BROWSER_RELEASE_SCHEMA_VERSION: u16 = 7;
/// Old Catalog readers must skip the new review kind and workspace schema 3.
pub const REVIEW_EXTENSION_RELEASE_SCHEMA_VERSION: u16 = 8;
/// Older Controllers skip this envelope before decoding the new kind.
pub const EVAL_METRIC_PACK_RELEASE_SCHEMA_VERSION: u16 = 9;
/// Older Controllers skip this envelope before decoding the new kind.
pub const DOCUMENT_TRANSLATOR_RELEASE_SCHEMA_VERSION: u16 = 10;
pub const AUTHENTICATION_PROVIDER_SCHEMA_MIN_VERSION: u16 = 1;
pub const AUTHENTICATION_PROVIDER_SCHEMA_VERSION: u16 = 2;
pub const CODE_INTELLIGENCE_SCHEMA_MIN_VERSION: u16 = 1;
pub const CODE_INTELLIGENCE_SCHEMA_VERSION: u16 = 2;
pub const HOST_BUNDLE_SCHEMA_VERSION: u16 = 1;
pub const HOST_BUNDLE_SCHEMA: &str = "dravengarden.cowboy.plugin-hostbundle/v1";
pub const PLUGIN_RELEASE_SIGNATURE_NAMESPACE: &str = "cowboy-plugin-release-v1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginManifest {
    pub schema_version: u16,
    pub id: String,
    pub version: String,
    pub component_release: String,
    pub publisher: String,
    pub kind: PluginKind,
    pub entrypoint: String,
    pub components: Vec<ComponentDependency>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginKind {
    AgentProvider,
    AuthenticationProvider,
    CodeIntelligence,
    TelemetryBackend,
    WorkspaceExtension,
    MemoryBackend,
    CallProfile,
    McpServer,
    MachineBrowser,
    ReviewExtension,
    EvalMetricPack,
    DocumentTranslator,
}

impl PluginKind {
    #[must_use]
    pub const fn machine_installable(self) -> bool {
        match self {
            Self::AuthenticationProvider | Self::EvalMetricPack | Self::DocumentTranslator => false,
            Self::AgentProvider
            | Self::CodeIntelligence
            | Self::TelemetryBackend
            | Self::WorkspaceExtension
            | Self::MemoryBackend
            | Self::CallProfile
            | Self::McpServer
            | Self::MachineBrowser
            | Self::ReviewExtension => true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentDependency {
    pub id: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginPackage {
    pub package_schema: u16,
    pub manifest: PluginManifest,
    pub component_release: String,
    pub payload: PluginPayload,
    pub contract_fingerprint: String,
}

#[derive(Serialize)]
struct LegacyContractFingerprint<'a> {
    manifest: &'a PluginManifest,
    component_release: &'a str,
    payload: &'a PluginPayload,
}

#[derive(Serialize)]
struct LegacyReleaseFingerprint<'a> {
    release_schema: u16,
    plugin_id: &'a str,
    plugin_version: &'a str,
    plugin_kind: PluginKind,
    package_digest: &'a str,
    publisher: &'a str,
    contract_fingerprint: &'a str,
    component_release: &'a str,
    supported_platforms: &'a [PlatformTarget],
    runtime_artifacts: &'a [PluginRuntimeArtifacts],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "contract",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum PluginPayload {
    AgentProvider(Box<ProviderPackage>),
    AuthenticationProvider(AuthenticationProviderContract),
    CodeIntelligence(CodeIntelligenceContract),
    TelemetryBackend(TelemetryBackendContract),
    WorkspaceExtension(WorkspaceExtensionContract),
    MemoryBackend(MemoryBackendContract),
    CallProfile(CallProfileContract),
    McpServer(McpServerContract),
    MachineBrowser(MachineBrowserContract),
    ReviewExtension(ReviewExtensionContract),
    EvalMetricPack(EvalMetricPack),
    DocumentTranslator(DocumentTranslatorContract),
}

/// Declarative identity-provider package consumed by Cowboy's built-in
/// protocol drivers. Authentication plugins never execute code in the
/// Controller and never contain client secrets or account mappings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthenticationProviderContract {
    pub schema_version: u16,
    pub id: String,
    pub version: String,
    pub display_name: String,
    pub button_label: String,
    pub protocol: AuthenticationProtocol,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "configuration",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[allow(clippy::large_enum_variant)] // Preserve the existing OIDC SDK constructor; contracts are bounded, cold Catalog data.
pub enum AuthenticationProtocol {
    OpenIdConnect(OpenIdConnectContract),
    LocalPassword(LocalAuthenticationContract),
    Webauthn(LocalAuthenticationContract),
}

/// Select an existing Controller-owned local protocol driver. Algorithms,
/// secrets, relying-party policy, users, and sessions are never package data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LocalAuthenticationContract {}

impl<'de> Deserialize<'de> for LocalAuthenticationContract {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        // A derived empty struct also accepts `[]`; the public contract
        // intentionally permits only an empty object, never policy or secrets.
        let fields = BTreeMap::<String, serde::de::IgnoredAny>::deserialize(deserializer)?;
        if !fields.is_empty() {
            return Err(serde::de::Error::custom(
                "local authentication configuration must be an empty object",
            ));
        }
        Ok(Self {})
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenIdConnectContract {
    pub issuer: String,
    pub authorization_endpoint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pushed_authorization_request_endpoint: Option<String>,
    pub token_endpoint: String,
    pub jwks_uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_session_endpoint: Option<String>,
    pub scopes: Vec<String>,
    pub client_authentication_methods: Vec<OidcClientAuthenticationMethod>,
    pub id_token_signing_algorithms: Vec<OidcIdTokenAlgorithm>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub authorization_parameters: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OidcClientAuthenticationMethod {
    ClientSecretPost,
    PrivateKeyJwtEd25519,
    AppleClientSecretEs256,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum OidcIdTokenAlgorithm {
    EdDSA,
    RS256,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodeIntelligenceContract {
    pub schema_version: u16,
    pub id: String,
    pub version: String,
    pub transport: String,
    pub operations: Vec<String>,
    pub states: Vec<String>,
    pub supported_platforms: Vec<PlatformTarget>,
    /// Schema 1 is retained only for already published legacy adapters.
    /// Schema 2 owns the complete executable graph and launch protocol.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<CodeIntelligenceRuntime>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginRelease {
    pub release_schema: u16,
    pub plugin_id: String,
    pub plugin_version: String,
    pub plugin_kind: PluginKind,
    pub package_digest: String,
    pub artifact_digest: String,
    pub artifact_url: String,
    pub publisher: String,
    pub contract_fingerprint: String,
    pub component_release: String,
    /// Exact bytes of the Controller host artifact. Schema 2 makes this part of
    /// the outer Plugin release identity instead of a parallel signed release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_bundle_digest: Option<String>,
    pub signature: String,
    pub supported_platforms: Vec<PlatformTarget>,
    pub runtime_artifacts: Vec<PluginRuntimeArtifacts>,
}

/// Exact generic contract requirements derived from one validated Plugin
/// release. Provider payload requirements remain a separate, narrower
/// capability contract; these fields cover the outer Plugin decoder and host
/// integration used by every installable kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginCompatibilityRequirements {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_sdk_version: Option<String>,
    pub manifest_schema: u16,
    pub package_schema: u16,
    pub release_schema: u16,
    pub plugin_kind: PluginKind,
    pub payload_schema: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_bundle_schema: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_schema: Option<u16>,
}

/// Signed, generic Plugin decoder capabilities advertised by one Machine.
/// A Controller uses this envelope before sending package or host bytes; the
/// Machine still repeats complete validation during installation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginContractInventory {
    pub plugin_sdk_version: String,
    pub min_manifest_schema: u16,
    pub max_manifest_schema: u16,
    pub min_package_schema: u16,
    pub max_package_schema: u16,
    pub min_release_schema: u16,
    pub max_release_schema: u16,
    pub min_agent_provider_schema: u16,
    pub max_agent_provider_schema: u16,
    pub min_authentication_provider_schema: u16,
    pub max_authentication_provider_schema: u16,
    pub min_code_intelligence_schema: u16,
    pub max_code_intelligence_schema: u16,
    pub min_host_bundle_schema: u16,
    pub max_host_bundle_schema: u16,
    pub min_host_schema: u16,
    pub max_host_schema: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginCompatibilityCode {
    CapabilityInventoryUnavailable,
    CapabilityInventoryInvalid,
    ReleaseContractInvalid,
    PluginSdkUnsupported,
    ManifestSchemaUnsupported,
    PackageSchemaUnsupported,
    ReleaseSchemaUnsupported,
    PayloadSchemaUnsupported,
    HostBundleSchemaUnsupported,
    HostSchemaUnsupported,
    PlatformUnsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginCompatibilityProblem {
    pub code: PluginCompatibilityCode,
    pub detail: String,
}

impl PluginCompatibilityProblem {
    #[must_use]
    pub fn capability_inventory_unavailable() -> Self {
        Self {
            code: PluginCompatibilityCode::CapabilityInventoryUnavailable,
            detail: "This Cowboy Machine predates generic Plugin compatibility negotiation. Update Cowboy Machine before installing or upgrading Plugins."
                .to_owned(),
        }
    }

    #[must_use]
    pub fn new(code: PluginCompatibilityCode, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginRuntimeArtifacts {
    pub os: cowboy_provider_sdk::OperatingSystem,
    pub architecture: cowboy_provider_sdk::Architecture,
    pub components: Vec<ReleasedPluginComponent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleasedPluginComponent {
    pub kind: PluginComponentKind,
    pub slot: String,
    pub dependency: String,
    pub version: String,
    pub command: String,
    pub artifact_url: String,
    pub artifact_digest: String,
    pub artifact_format: PluginArtifactFormat,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entrypoint: Option<String>,
    pub probe: PluginArtifactProbe,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginComponentKind {
    AgentCli,
    AgentAdapter,
    AgentGateway,
    AcpRuntime,
    CodeIntelligenceAdapter,
    CodeIntelligenceServer,
    McpServer,
    /// The single browser runtime tree of a `machine_browser` Plugin.
    MachineBrowserRuntime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginArtifactFormat {
    Raw,
    TarGz,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginArtifactProbe {
    #[serde(default)]
    pub args: Vec<String>,
    pub timeout_ms: u64,
}

impl PluginManifest {
    /// Validate the generic identity and exact component dependency graph.
    ///
    /// # Errors
    /// Returns an error when identity, version, entrypoint, or component pins
    /// are invalid or incomplete.
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.schema_version == MANIFEST_SCHEMA_VERSION,
            "unsupported plugin manifest schema"
        );
        validate_id(&self.id, "plugin id")?;
        validate_version(&self.version, "plugin version")?;
        validate_version(&self.component_release, "component release")?;
        ensure!(
            !self.publisher.trim().is_empty(),
            "plugin publisher is empty"
        );
        ensure!(
            !self.entrypoint.is_empty()
                && !self.entrypoint.starts_with('/')
                && !self.entrypoint.split('/').any(|part| part == ".."),
            "invalid plugin entrypoint"
        );
        ensure!(!self.components.is_empty(), "plugin has no components");
        let mut ids = BTreeSet::new();
        for component in &self.components {
            let suffix = component
                .id
                .strip_prefix("cowboy.")
                .context("component id must use the cowboy namespace")?;
            validate_id(suffix, "component id")?;
            validate_version(&component.version, "component version")?;
            ensure!(
                ids.insert(component.id.as_str()),
                "duplicate component dependency"
            );
        }
        ensure!(
            ids.contains("cowboy.plugin-contract"),
            "missing plugin contract"
        );
        Ok(())
    }
}

impl PluginPackage {
    /// Construct and fingerprint one validated generic Plugin package.
    ///
    /// # Errors
    /// Returns an error when the manifest, payload binding, or component
    /// release is invalid.
    pub fn new(
        manifest: PluginManifest,
        component_release: String,
        payload: PluginPayload,
    ) -> Result<Self> {
        manifest.validate()?;
        validate_version(&component_release, "component release")?;
        ensure!(
            manifest.component_release == component_release,
            "plugin manifest component release mismatch"
        );
        validate_payload(&manifest, &payload)?;
        let contract_fingerprint = fingerprint_json(&serde_json::json!({
            "manifest": &manifest,
            "component_release": &component_release,
            "payload": &payload,
        }))?;
        Ok(Self {
            package_schema: PACKAGE_SCHEMA_VERSION,
            manifest,
            component_release,
            payload,
            contract_fingerprint,
        })
    }

    /// Parse canonical package bytes and recompute their contract fingerprint.
    ///
    /// # Errors
    /// Returns an error for malformed, unsupported, or inconsistent bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let package: Self = serde_json::from_slice(bytes)?;
        ensure!(
            package.package_schema == PACKAGE_SCHEMA_VERSION,
            "unsupported plugin package schema"
        );
        let rebuilt = Self::new(
            package.manifest.clone(),
            package.component_release.clone(),
            package.payload.clone(),
        )?;
        let legacy_fingerprint = legacy_contract_fingerprint(&package)?;
        ensure!(
            package.contract_fingerprint == rebuilt.contract_fingerprint
                || package.contract_fingerprint == legacy_fingerprint,
            "plugin contract fingerprint mismatch"
        );
        Ok(package)
    }

    /// Serialize the package in its stable newline-terminated representation.
    ///
    /// # Errors
    /// Returns an error when the package cannot be serialized.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>> {
        let mut bytes = serde_json::to_vec(self)?;
        bytes.push(b'\n');
        Ok(bytes)
    }

    #[must_use]
    pub fn artifact_digest(bytes: &[u8]) -> String {
        format!("sha256:{:x}", Sha256::digest(bytes))
    }

    #[must_use]
    pub fn agent_provider(&self) -> Option<&ProviderPackage> {
        match &self.payload {
            PluginPayload::AgentProvider(provider) => Some(provider),
            PluginPayload::AuthenticationProvider(_)
            | PluginPayload::CodeIntelligence(_)
            | PluginPayload::TelemetryBackend(_)
            | PluginPayload::WorkspaceExtension(_)
            | PluginPayload::MemoryBackend(_)
            | PluginPayload::CallProfile(_)
            | PluginPayload::McpServer(_)
            | PluginPayload::MachineBrowser(_)
            | PluginPayload::EvalMetricPack(_)
            | PluginPayload::DocumentTranslator(_)
            | PluginPayload::ReviewExtension(_) => None,
        }
    }

    #[must_use]
    pub fn machine_browser(&self) -> Option<&MachineBrowserContract> {
        match &self.payload {
            PluginPayload::MachineBrowser(contract) => Some(contract),
            _ => None,
        }
    }

    #[must_use]
    pub fn authentication_provider(&self) -> Option<&AuthenticationProviderContract> {
        match &self.payload {
            PluginPayload::AuthenticationProvider(provider) => Some(provider),
            PluginPayload::AgentProvider(_)
            | PluginPayload::CodeIntelligence(_)
            | PluginPayload::TelemetryBackend(_)
            | PluginPayload::WorkspaceExtension(_)
            | PluginPayload::MemoryBackend(_)
            | PluginPayload::CallProfile(_)
            | PluginPayload::McpServer(_)
            | PluginPayload::MachineBrowser(_)
            | PluginPayload::EvalMetricPack(_)
            | PluginPayload::DocumentTranslator(_)
            | PluginPayload::ReviewExtension(_) => None,
        }
    }

    #[must_use]
    pub fn eval_metric_pack(&self) -> Option<&EvalMetricPack> {
        match &self.payload {
            PluginPayload::EvalMetricPack(pack) => Some(pack),
            _ => None,
        }
    }

    #[must_use]
    pub fn document_translator(&self) -> Option<&DocumentTranslatorContract> {
        match &self.payload {
            PluginPayload::DocumentTranslator(contract) => Some(contract),
            _ => None,
        }
    }

    /// Check host semantics and capability ownership against this package.
    ///
    /// # Errors
    /// Rejects missing required hosts, executable Authentication hosts, and
    /// renderer/capability claims inconsistent with the selected protocol.
    pub fn validate_host_contract(&self, files: Option<&BTreeMap<String, String>>) -> Result<()> {
        if matches!(
            self.payload,
            PluginPayload::TelemetryBackend(_)
                | PluginPayload::WorkspaceExtension(_)
                | PluginPayload::MemoryBackend(_)
                | PluginPayload::CallProfile(_)
                | PluginPayload::McpServer(_)
                | PluginPayload::MachineBrowser(_)
                | PluginPayload::ReviewExtension(_)
                | PluginPayload::EvalMetricPack(_)
                | PluginPayload::DocumentTranslator(_)
        ) {
            ensure!(
                files.is_none(),
                "this Plugin kind cannot declare executable Controller host bundles"
            );
        }
        let host = files
            .map(|files| {
                let source = files
                    .get("host.json")
                    .context("host bundle is missing host.json")?;
                let host = PluginHostSpec::from_json(source.as_bytes())?;
                host.validate_runtime_files(files)?;
                Ok::<_, anyhow::Error>(host)
            })
            .transpose()?;
        if let Some(contract) = self.authentication_provider() {
            authentication_host::validate(contract, host.as_ref(), files)?;
        }
        if let (Some(provider), Some(usage)) = (
            self.agent_provider(),
            host.as_ref().and_then(|spec| spec.usage.as_ref()),
        ) && usage.collector.is_named_native()
            && let Some(command) = usage.named_native_command.as_deref()
        {
            host_usage::validate_named_native_provider(provider, command)?;
        }
        Ok(())
    }

    #[must_use]
    pub fn minimum_release_schema(&self) -> u16 {
        if self
            .agent_provider()
            .is_some_and(|provider| provider.manifest.runtime.behavior.execution.is_some())
        {
            EXECUTION_RELEASE_SCHEMA_VERSION
        } else if self.manifest.kind == PluginKind::McpServer {
            MCP_SERVER_RELEASE_SCHEMA
        } else if let PluginPayload::WorkspaceExtension(contract) = &self.payload {
            if contract.schema_version >= 3 {
                REVIEW_EXTENSION_RELEASE_SCHEMA_VERSION
            } else {
                WORKSPACE_RELEASE_SCHEMA_VERSION
            }
        } else if self.manifest.kind == PluginKind::ReviewExtension {
            REVIEW_EXTENSION_RELEASE_SCHEMA_VERSION
        } else if self.manifest.kind == PluginKind::EvalMetricPack {
            EVAL_METRIC_PACK_RELEASE_SCHEMA_VERSION
        } else if self.manifest.kind == PluginKind::DocumentTranslator {
            DOCUMENT_TRANSLATOR_RELEASE_SCHEMA_VERSION
        } else if matches!(
            self.manifest.kind,
            PluginKind::MemoryBackend | PluginKind::CallProfile
        ) {
            SESSION_EXTENSION_RELEASE_SCHEMA_VERSION
        } else if self.manifest.kind == PluginKind::MachineBrowser {
            MACHINE_BROWSER_RELEASE_SCHEMA_VERSION
        } else {
            RELEASE_SCHEMA_MIN_VERSION
        }
    }

    fn expected_platforms(&self) -> BTreeSet<PlatformTarget> {
        match &self.payload {
            PluginPayload::AgentProvider(provider) => provider
                .manifest
                .runtime
                .platforms
                .iter()
                .map(|platform| PlatformTarget {
                    os: platform.os.clone(),
                    architecture: platform.architecture.clone(),
                })
                .collect(),
            PluginPayload::AuthenticationProvider(_)
            | PluginPayload::EvalMetricPack(_)
            | PluginPayload::DocumentTranslator(_) => BTreeSet::new(),
            PluginPayload::CodeIntelligence(contract) => {
                contract.supported_platforms.iter().cloned().collect()
            }
            PluginPayload::WorkspaceExtension(contract) => {
                contract.supported_platforms.iter().cloned().collect()
            }
            PluginPayload::TelemetryBackend(contract) => {
                contract.supported_platforms.iter().cloned().collect()
            }
            PluginPayload::MemoryBackend(contract) => {
                contract.supported_platforms.iter().cloned().collect()
            }
            PluginPayload::CallProfile(contract) => {
                contract.supported_platforms.iter().cloned().collect()
            }
            PluginPayload::McpServer(contract) => {
                contract.supported_platforms.iter().cloned().collect()
            }
            PluginPayload::MachineBrowser(contract) => {
                contract.supported_platforms.iter().cloned().collect()
            }
            PluginPayload::ReviewExtension(contract) => {
                contract.supported_platforms.iter().cloned().collect()
            }
        }
    }
}

impl PluginRelease {
    /// Project an Agent Plugin's generic release binding into the typed
    /// Provider capability validator used by the Machine runtime.
    ///
    /// # Errors
    /// Returns an error for non-Agent plugins or invalid runtime bindings.
    pub fn agent_provider_binding(&self, package: &PluginPackage) -> Result<AgentRuntimeBinding> {
        let provider = package
            .agent_provider()
            .context("Plugin is not an Agent Provider")?;
        let runtime_artifacts = self
            .runtime_artifacts
            .iter()
            .map(PluginRuntimeArtifacts::to_agent_provider)
            .collect::<Result<Vec<_>>>()?;
        let mut release = AgentRuntimeBinding {
            binding_schema: PROVIDER_RUNTIME_BINDING_SCHEMA_VERSION,
            provider_id: self.plugin_id.clone(),
            provider_version: self.plugin_version.clone(),
            package_digest: ProviderPackage::artifact_digest(&provider.canonical_bytes()?),
            artifact_digest: String::new(),
            publisher: self.publisher.clone(),
            contract_fingerprint: provider.contract_fingerprint.clone(),
            supported_platforms: self.supported_platforms.clone(),
            runtime_artifacts,
        };
        release.artifact_digest = release.computed_artifact_digest()?;
        release.validate_for(provider)?;
        Ok(release)
    }

    /// Validate a release against exact package bytes.
    ///
    /// # Errors
    /// Returns an error for invalid package bytes or any release mismatch.
    pub fn validate_bytes(&self, bytes: &[u8]) -> Result<PluginPackage> {
        let package = PluginPackage::from_bytes(bytes)?;
        self.validate_for(&package)?;
        ensure!(
            self.package_digest == PluginPackage::artifact_digest(bytes),
            "plugin release package digest mismatch"
        );
        Ok(package)
    }

    /// Validate the complete release identity and runtime matrix.
    ///
    /// # Errors
    /// Returns an error for identity, signature presence, platform, component,
    /// or digest mismatches.
    pub fn validate_for(&self, package: &PluginPackage) -> Result<()> {
        self.validate_envelope_for(package)?;
        ensure!(
            self.plugin_id == package.manifest.id,
            "plugin release id mismatch"
        );
        ensure!(
            self.plugin_version == package.manifest.version,
            "plugin release version mismatch"
        );
        ensure!(
            self.plugin_kind == package.manifest.kind,
            "plugin release kind mismatch"
        );
        ensure!(
            self.publisher == package.manifest.publisher,
            "plugin release publisher mismatch"
        );
        ensure!(
            self.contract_fingerprint == package.contract_fingerprint,
            "plugin release contract mismatch"
        );
        ensure!(
            self.component_release == package.component_release,
            "plugin component release mismatch"
        );
        validate_digest(&self.package_digest, "plugin package digest")?;
        validate_digest(&self.artifact_digest, "plugin artifact digest")?;
        ensure!(
            self.artifact_url.starts_with("https://"),
            "plugin artifact URL must use HTTPS"
        );
        ensure!(
            !self.signature.trim().is_empty(),
            "plugin release is unsigned"
        );
        let expected = package.expected_platforms();
        let supported = self
            .supported_platforms
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>();
        ensure!(
            supported.len() == self.supported_platforms.len() && supported == expected,
            "plugin platform matrix mismatch"
        );
        let canonical_artifact_digest = self.computed_artifact_digest()?;
        let legacy_artifact_digest = self.legacy_artifact_digest()?;
        ensure!(
            self.artifact_digest == canonical_artifact_digest
                || (self.release_schema == RELEASE_SCHEMA_MIN_VERSION
                    && self.artifact_digest == legacy_artifact_digest),
            "plugin composite artifact digest mismatch"
        );
        self.validate_payload_release(package)
    }

    fn validate_payload_release(&self, package: &PluginPackage) -> Result<()> {
        match &package.payload {
            PluginPayload::AgentProvider(_) => {
                self.agent_provider_binding(package)?;
            }
            PluginPayload::CodeIntelligence(contract) => {
                code_intelligence::validate_release(contract, self)?;
            }
            PluginPayload::McpServer(contract) => mcp_server::validate_release(contract, self)?,
            PluginPayload::AuthenticationProvider(_) => ensure!(
                self.runtime_artifacts.is_empty(),
                "Authentication Plugin cannot declare Machine runtime artifacts"
            ),
            PluginPayload::EvalMetricPack(_) => ensure!(
                self.runtime_artifacts.is_empty(),
                "eval metric pack cannot declare Machine runtime artifacts"
            ),
            PluginPayload::DocumentTranslator(_) => ensure!(
                self.runtime_artifacts.is_empty(),
                "document translator cannot declare Machine runtime artifacts"
            ),
            PluginPayload::WorkspaceExtension(contract) => {
                workspace_extension::validate_release(contract, self)?;
            }
            PluginPayload::TelemetryBackend(contract) => {
                telemetry::validate_release(contract, self)?;
            }
            PluginPayload::MemoryBackend(contract) => {
                session_extension::validate_data_only_release(
                    &contract.supported_platforms,
                    self,
                    "memory backend",
                )?;
            }
            PluginPayload::CallProfile(contract) => {
                session_extension::validate_data_only_release(
                    &contract.supported_platforms,
                    self,
                    "call profile",
                )?;
            }
            PluginPayload::MachineBrowser(contract) => {
                machine_browser::validate_release(contract, self)?;
            }
            PluginPayload::ReviewExtension(contract) => {
                session_extension::validate_data_only_release(
                    &contract.supported_platforms,
                    self,
                    "review extension",
                )?;
            }
        }
        Ok(())
    }

    fn validate_envelope_for(&self, package: &PluginPackage) -> Result<()> {
        ensure!(
            (RELEASE_SCHEMA_MIN_VERSION..=RELEASE_SCHEMA_VERSION).contains(&self.release_schema),
            "unsupported plugin release schema"
        );
        ensure!(
            self.release_schema >= package.minimum_release_schema(),
            "Plugin payload requires a newer release envelope for safe Catalog readers"
        );
        match self.release_schema {
            RELEASE_SCHEMA_MIN_VERSION => ensure!(
                self.host_bundle_digest.is_none(),
                "plugin release schema 1 cannot bind a host bundle"
            ),
            HOST_RELEASE_SCHEMA_VERSION => {
                let digest = self
                    .host_bundle_digest
                    .as_deref()
                    .context("plugin release schema 2 requires a host bundle")?;
                validate_digest(digest, "plugin host bundle digest")?;
            }
            WORKSPACE_RELEASE_SCHEMA_VERSION => ensure!(
                matches!(&package.payload, PluginPayload::WorkspaceExtension(contract)
                    if matches!(contract.schema_version, 1 | 2))
                    && self.host_bundle_digest.is_none(),
                "release schema 3 is reserved for workspace extension schemas 1 and 2"
            ),
            MCP_SERVER_RELEASE_SCHEMA => ensure!(
                matches!(package.payload, PluginPayload::McpServer(_))
                    && self.host_bundle_digest.is_none(),
                "release schema 6 is reserved for MCP servers"
            ),
            SESSION_EXTENSION_RELEASE_SCHEMA_VERSION => ensure!(
                matches!(
                    package.payload,
                    PluginPayload::MemoryBackend(_) | PluginPayload::CallProfile(_)
                ) && self.host_bundle_digest.is_none(),
                "release schema 5 is reserved for data-only session extensions"
            ),
            MACHINE_BROWSER_RELEASE_SCHEMA_VERSION => ensure!(
                matches!(package.payload, PluginPayload::MachineBrowser(_))
                    && self.host_bundle_digest.is_none(),
                "release schema 7 is reserved for Machine browsers"
            ),
            REVIEW_EXTENSION_RELEASE_SCHEMA_VERSION => ensure!(
                package.minimum_release_schema() == REVIEW_EXTENSION_RELEASE_SCHEMA_VERSION
                    && self.host_bundle_digest.is_none(),
                "release schema 8 is reserved for data-only review extensions and workspace schema 3"
            ),
            EVAL_METRIC_PACK_RELEASE_SCHEMA_VERSION => ensure!(
                package.manifest.kind == PluginKind::EvalMetricPack
                    && self.host_bundle_digest.is_none(),
                "release schema 9 is reserved for declarative eval metric packs"
            ),
            DOCUMENT_TRANSLATOR_RELEASE_SCHEMA_VERSION => ensure!(
                package.manifest.kind == PluginKind::DocumentTranslator
                    && self.host_bundle_digest.is_none(),
                "release schema 10 is reserved for document translators"
            ),
            EXECUTION_RELEASE_SCHEMA_VERSION => {
                ensure!(
                    package.minimum_release_schema() == EXECUTION_RELEASE_SCHEMA_VERSION,
                    "release schema 4 requires an execution-capable Agent"
                );
                ensure!(
                    package
                        .manifest
                        .components
                        .iter()
                        .any(|component| component.id == "cowboy.plugin-sdk"
                            && Version::parse(&component.version)
                                .is_ok_and(|version| version >= Version::new(1, 11, 0))),
                    "execution-capable release requires Plugin SDK 1.11 or newer"
                );
                if let Some(digest) = &self.host_bundle_digest {
                    validate_digest(digest, "plugin host bundle digest")?;
                }
            }
            _ => unreachable!("release schema interval was checked"),
        }
        if package.authentication_provider().is_some_and(|contract| {
            !matches!(contract.protocol, AuthenticationProtocol::OpenIdConnect(_))
        }) {
            ensure!(
                self.host_bundle_digest.is_some(),
                "local Authentication Plugin requires a release-bound host bundle"
            );
        }
        Ok(())
    }

    /// Compute the composite package and runtime-artifact identity.
    ///
    /// # Errors
    /// Returns an error when the release identity cannot be serialized.
    pub fn computed_artifact_digest(&self) -> Result<String> {
        let mut identity = serde_json::json!({
            "release_schema": self.release_schema,
            "plugin_id": self.plugin_id,
            "plugin_version": self.plugin_version,
            "plugin_kind": self.plugin_kind,
            "package_digest": self.package_digest,
            "publisher": self.publisher,
            "contract_fingerprint": self.contract_fingerprint,
            "component_release": self.component_release,
            "supported_platforms": self.supported_platforms,
            "runtime_artifacts": self.runtime_artifacts,
        });
        if let Some(digest) = &self.host_bundle_digest {
            identity
                .as_object_mut()
                .context("plugin release identity is not an object")?
                .insert(
                    "host_bundle_digest".to_owned(),
                    serde_json::Value::String(digest.clone()),
                );
        }
        fingerprint_json(&identity)
    }

    fn legacy_artifact_digest(&self) -> Result<String> {
        let input = LegacyReleaseFingerprint {
            release_schema: self.release_schema,
            plugin_id: &self.plugin_id,
            plugin_version: &self.plugin_version,
            plugin_kind: self.plugin_kind,
            package_digest: &self.package_digest,
            publisher: &self.publisher,
            contract_fingerprint: &self.contract_fingerprint,
            component_release: &self.component_release,
            supported_platforms: &self.supported_platforms,
            runtime_artifacts: &self.runtime_artifacts,
        };
        Ok(format!(
            "sha256:{:x}",
            Sha256::digest(serde_json::to_vec(&input)?)
        ))
    }

    #[must_use]
    pub fn proof(&self) -> Vec<u8> {
        let fields = [
            self.plugin_id.as_str(),
            self.plugin_version.as_str(),
            self.package_digest.as_str(),
            self.artifact_digest.as_str(),
            self.publisher.as_str(),
            self.contract_fingerprint.as_str(),
            self.component_release.as_str(),
        ];
        let mut proof = format!("{PLUGIN_RELEASE_SIGNATURE_NAMESPACE}\n").into_bytes();
        for field in fields {
            proof.extend_from_slice(field.len().to_string().as_bytes());
            proof.push(b':');
            proof.extend_from_slice(field.as_bytes());
            proof.push(b'\n');
        }
        proof
    }
}

impl PluginRuntimeArtifacts {
    fn to_agent_provider(&self) -> Result<PlatformRuntimeArtifacts> {
        Ok(PlatformRuntimeArtifacts {
            os: self.os.clone(),
            architecture: self.architecture.clone(),
            components: self
                .components
                .iter()
                .map(ReleasedPluginComponent::to_agent_provider)
                .collect::<Result<Vec<_>>>()?,
        })
    }
}

impl ReleasedPluginComponent {
    fn to_agent_provider(&self) -> Result<ReleasedPrivateComponent> {
        let kind = match self.kind {
            PluginComponentKind::AgentCli => PrivateComponentKind::ProviderCli,
            PluginComponentKind::AgentAdapter => PrivateComponentKind::ProviderAdapter,
            PluginComponentKind::AgentGateway => PrivateComponentKind::ProviderGateway,
            PluginComponentKind::AcpRuntime => PrivateComponentKind::AcpRuntime,
            PluginComponentKind::CodeIntelligenceAdapter
            | PluginComponentKind::CodeIntelligenceServer
            | PluginComponentKind::McpServer
            | PluginComponentKind::MachineBrowserRuntime => {
                bail!("non-agent runtime component cannot satisfy an agent Provider payload")
            }
        };
        Ok(ReleasedPrivateComponent {
            kind,
            slot: self.slot.clone(),
            dependency: self.dependency.clone(),
            version: self.version.clone(),
            command: self.command.clone(),
            artifact_url: self.artifact_url.clone(),
            artifact_digest: self.artifact_digest.clone(),
            artifact_format: match self.artifact_format {
                PluginArtifactFormat::Raw => ProviderArtifactFormat::Raw,
                PluginArtifactFormat::TarGz => ProviderArtifactFormat::TarGz,
            },
            entrypoint: self.entrypoint.clone(),
            probe: ProviderArtifactProbe {
                args: self.probe.args.clone(),
                timeout_ms: self.probe.timeout_ms,
            },
        })
    }
}

fn fingerprint_json(value: &serde_json::Value) -> Result<String> {
    let mut value = value.clone();
    value.sort_all_objects();
    Ok(format!(
        "sha256:{:x}",
        Sha256::digest(serde_json::to_vec(&value)?)
    ))
}

fn legacy_contract_fingerprint(package: &PluginPackage) -> Result<String> {
    let input = LegacyContractFingerprint {
        manifest: &package.manifest,
        component_release: &package.component_release,
        payload: &package.payload,
    };
    Ok(format!(
        "sha256:{:x}",
        Sha256::digest(serde_json::to_vec(&input)?)
    ))
}

fn validate_digest(value: &str, label: &str) -> Result<()> {
    let Some(hex) = value.strip_prefix("sha256:") else {
        bail!("{label} must use sha256")
    };
    ensure!(
        hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "invalid {label}"
    );
    Ok(())
}

fn validate_id(value: &str, label: &str) -> Result<()> {
    ensure!(
        !value.is_empty()
            && value.split('-').all(|part| {
                !part.is_empty()
                    && part
                        .bytes()
                        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
            }),
        "invalid {label}"
    );
    Ok(())
}

fn validate_version(value: &str, label: &str) -> Result<()> {
    let version = Version::parse(value).with_context(|| format!("invalid {label}"))?;
    ensure!(
        version.pre.is_empty() && version.build.is_empty(),
        "{label} must be exact stable SemVer"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_rejects_ranges_and_duplicate_components() {
        let mut manifest = PluginManifest {
            schema_version: 1,
            id: "zed".to_owned(),
            version: "1.0.0".to_owned(),
            component_release: "1.0.0".to_owned(),
            publisher: "cowboy-project".to_owned(),
            kind: PluginKind::CodeIntelligence,
            entrypoint: "adapter/Cargo.toml".to_owned(),
            components: vec![ComponentDependency {
                id: "cowboy.plugin-contract".to_owned(),
                version: "1.0.0".to_owned(),
            }],
        };
        manifest.validate().unwrap();
        manifest.components.push(manifest.components[0].clone());
        assert!(manifest.validate().is_err());
        manifest.components.pop();
        manifest.version = "1.x".to_owned();
        assert!(manifest.validate().is_err());
    }

    #[test]
    #[allow(clippy::too_many_lines)] // One fixture covers legacy and current auth release identities.
    fn authentication_plugin_is_data_only_and_rejects_reserved_parameters() {
        let manifest = PluginManifest {
            schema_version: 1,
            id: "google".to_owned(),
            version: "1.0.0".to_owned(),
            component_release: "2.0.3".to_owned(),
            publisher: "example".to_owned(),
            kind: PluginKind::AuthenticationProvider,
            entrypoint: "authentication.json".to_owned(),
            components: vec![ComponentDependency {
                id: "cowboy.plugin-contract".to_owned(),
                version: "1.2.0".to_owned(),
            }],
        };
        let mut contract = AuthenticationProviderContract {
            schema_version: 1,
            id: "google".to_owned(),
            version: "1.0.0".to_owned(),
            display_name: "Google".to_owned(),
            button_label: "Continue with Google".to_owned(),
            protocol: AuthenticationProtocol::OpenIdConnect(OpenIdConnectContract {
                issuer: "https://accounts.google.com".to_owned(),
                authorization_endpoint: "https://accounts.google.com/o/oauth2/v2/auth".to_owned(),
                pushed_authorization_request_endpoint: None,
                token_endpoint: "https://oauth2.googleapis.com/token".to_owned(),
                jwks_uri: "https://www.googleapis.com/oauth2/v3/certs".to_owned(),
                end_session_endpoint: None,
                scopes: vec!["openid".to_owned(), "email".to_owned()],
                client_authentication_methods: vec![
                    OidcClientAuthenticationMethod::ClientSecretPost,
                ],
                id_token_signing_algorithms: vec![OidcIdTokenAlgorithm::RS256],
                authorization_parameters: BTreeMap::new(),
            }),
        };
        let package = PluginPackage::new(
            manifest.clone(),
            manifest.component_release.clone(),
            PluginPayload::AuthenticationProvider(contract.clone()),
        )
        .unwrap();
        assert!(package.expected_platforms().is_empty());

        let mut legacy_package = package.clone();
        legacy_package.contract_fingerprint = legacy_contract_fingerprint(&legacy_package).unwrap();
        assert_ne!(
            legacy_package.contract_fingerprint,
            package.contract_fingerprint
        );
        let legacy_bytes = legacy_package.canonical_bytes().unwrap();
        assert_eq!(
            PluginPackage::from_bytes(&legacy_bytes).unwrap(),
            legacy_package
        );

        let package_bytes = package.canonical_bytes().unwrap();
        let mut legacy_release = PluginRelease {
            release_schema: RELEASE_SCHEMA_MIN_VERSION,
            plugin_id: package.manifest.id.clone(),
            plugin_version: package.manifest.version.clone(),
            plugin_kind: package.manifest.kind,
            package_digest: PluginPackage::artifact_digest(&package_bytes),
            artifact_digest: String::new(),
            artifact_url: "https://plugins.example/google.cowboy-plugin".to_owned(),
            publisher: package.manifest.publisher.clone(),
            contract_fingerprint: package.contract_fingerprint.clone(),
            component_release: package.component_release.clone(),
            host_bundle_digest: None,
            signature: "legacy-signature".to_owned(),
            supported_platforms: Vec::new(),
            runtime_artifacts: Vec::new(),
        };
        legacy_release.artifact_digest = legacy_release.legacy_artifact_digest().unwrap();
        assert_ne!(
            legacy_release.artifact_digest,
            legacy_release.computed_artifact_digest().unwrap()
        );
        legacy_release.validate_for(&package).unwrap();

        let mut host_release = legacy_release.clone();
        host_release.release_schema = HOST_RELEASE_SCHEMA_VERSION;
        host_release.host_bundle_digest = Some(format!("sha256:{}", "a".repeat(64)));
        host_release.artifact_digest = host_release.computed_artifact_digest().unwrap();
        host_release.validate_for(&package).unwrap();
        let first_host_identity = host_release.artifact_digest.clone();
        host_release.host_bundle_digest = Some(format!("sha256:{}", "b".repeat(64)));
        host_release.artifact_digest = host_release.computed_artifact_digest().unwrap();
        assert_ne!(host_release.artifact_digest, first_host_identity);
        host_release.artifact_digest = host_release.legacy_artifact_digest().unwrap();
        assert!(host_release.validate_for(&package).is_err());

        let mut missing_host = legacy_release.clone();
        missing_host.release_schema = HOST_RELEASE_SCHEMA_VERSION;
        missing_host.artifact_digest = missing_host.computed_artifact_digest().unwrap();
        assert!(missing_host.validate_for(&package).is_err());

        let mut too_many_scopes = contract.clone();
        let AuthenticationProtocol::OpenIdConnect(oidc) = &mut too_many_scopes.protocol else {
            panic!("OIDC fixture");
        };
        oidc.scopes = std::iter::once("openid".to_owned())
            .chain((0..32).map(|index| format!("scope-{index}")))
            .collect();
        assert!(
            PluginPackage::new(
                manifest.clone(),
                manifest.component_release.clone(),
                PluginPayload::AuthenticationProvider(too_many_scopes),
            )
            .is_err()
        );

        let AuthenticationProtocol::OpenIdConnect(oidc) = &mut contract.protocol else {
            panic!("OIDC fixture");
        };
        oidc.authorization_parameters.insert(
            "redirect_uri".to_owned(),
            "https://attacker.example".to_owned(),
        );
        assert!(
            PluginPackage::new(
                manifest.clone(),
                manifest.component_release,
                PluginPayload::AuthenticationProvider(contract),
            )
            .is_err()
        );
    }

    #[test]
    fn generic_machine_inventory_rejects_outer_release_and_host_schemas() {
        let target = PlatformTarget {
            os: cowboy_provider_sdk::OperatingSystem::Linux,
            architecture: cowboy_provider_sdk::Architecture::X86_64,
        };
        let requirements = PluginCompatibilityRequirements {
            plugin_sdk_version: Some(PLUGIN_SDK_VERSION.to_owned()),
            manifest_schema: MANIFEST_SCHEMA_VERSION,
            package_schema: PACKAGE_SCHEMA_VERSION,
            release_schema: HOST_RELEASE_SCHEMA_VERSION,
            plugin_kind: PluginKind::CodeIntelligence,
            payload_schema: CODE_INTELLIGENCE_SCHEMA_VERSION,
            host_bundle_schema: Some(HOST_BUNDLE_SCHEMA_VERSION),
            host_schema: Some(1),
        };
        let current = PluginContractInventory::current_machine(1);
        assert_eq!(
            current.compatibility_problem(
                &requirements,
                "zed",
                "1.0.0",
                std::slice::from_ref(&target),
                &target,
            ),
            None
        );

        let mut old_release = current.clone();
        old_release.max_release_schema = 1;
        assert_eq!(
            old_release
                .compatibility_problem(
                    &requirements,
                    "zed",
                    "1.0.0",
                    std::slice::from_ref(&target),
                    &target,
                )
                .unwrap()
                .code,
            PluginCompatibilityCode::ReleaseSchemaUnsupported
        );

        let mut old_host = current;
        old_host.min_host_schema = 2;
        old_host.max_host_schema = 2;
        assert_eq!(
            old_host
                .compatibility_problem(
                    &requirements,
                    "zed",
                    "1.0.0",
                    std::slice::from_ref(&target),
                    &target,
                )
                .unwrap()
                .code,
            PluginCompatibilityCode::HostSchemaUnsupported
        );
    }
}
