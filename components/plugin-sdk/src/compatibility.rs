//! Release-derived compatibility requirements and Machine capability negotiation.

use anyhow::{Result, ensure};
use cowboy_provider_sdk::{
    PACKAGE_SCHEMA_VERSION as PROVIDER_PACKAGE_SCHEMA_VERSION, PlatformTarget,
};
use semver::Version;

use crate::{
    AUTHENTICATION_PROVIDER_SCHEMA_MIN_VERSION, AUTHENTICATION_PROVIDER_SCHEMA_VERSION,
    CODE_INTELLIGENCE_SCHEMA_MIN_VERSION, CODE_INTELLIGENCE_SCHEMA_VERSION,
    DOCUMENT_TRANSLATOR_RELEASE_SCHEMA_VERSION, EVAL_METRIC_PACK_RELEASE_SCHEMA_VERSION,
    EVAL_METRIC_REGISTRY_API, EXECUTION_RELEASE_SCHEMA_VERSION, HOST_BUNDLE_SCHEMA_VERSION,
    HOST_RELEASE_SCHEMA_VERSION, MACHINE_BROWSER_RELEASE_SCHEMA_VERSION, MACHINE_BROWSER_SDK,
    MANIFEST_SCHEMA_VERSION, MCP_SERVER_RELEASE_SCHEMA, PACKAGE_SCHEMA_VERSION, PLUGIN_SDK_VERSION,
    PluginCompatibilityCode, PluginCompatibilityProblem, PluginCompatibilityRequirements,
    PluginContractInventory, PluginKind, PluginPackage, PluginPayload, PluginRelease,
    RELEASE_SCHEMA_MIN_VERSION, REVIEW_EXTENSION_RELEASE_SCHEMA_VERSION,
    SESSION_EXTENSION_RELEASE_SCHEMA_VERSION, SESSION_EXTENSION_SDK,
    WORKSPACE_RELEASE_SCHEMA_VERSION, review_extension, validate_version,
};

impl PluginCompatibilityRequirements {
    /// Derive the outer compatibility requirements from a release that has
    /// already reached the Controller's trusted Catalog boundary.
    ///
    /// # Errors
    /// Returns when the release, SDK dependency, payload schema, or host
    /// capability description is inconsistent.
    pub fn for_release(
        package: &PluginPackage,
        release: &PluginRelease,
        host_bundle_schema: Option<u16>,
        host_schema: Option<u16>,
    ) -> Result<Self> {
        release.validate_for(package)?;
        let plugin_sdk_version = package
            .manifest
            .components
            .iter()
            .find(|component| component.id == "cowboy.plugin-sdk")
            .map(|component| component.version.clone());
        let payload_schema = match &package.payload {
            PluginPayload::AgentProvider(provider) => provider.package_schema,
            PluginPayload::AuthenticationProvider(contract) => contract.schema_version,
            PluginPayload::CodeIntelligence(contract) => contract.schema_version,
            PluginPayload::TelemetryBackend(contract) => contract.schema_version,
            PluginPayload::WorkspaceExtension(contract) => contract.schema_version,
            PluginPayload::MemoryBackend(contract) => contract.schema_version,
            PluginPayload::CallProfile(contract) => contract.schema_version,
            PluginPayload::McpServer(contract) => contract.schema_version,
            PluginPayload::MachineBrowser(contract) => contract.schema_version,
            PluginPayload::ReviewExtension(contract) => contract.schema_version,
            PluginPayload::EvalMetricPack(pack) => pack.registry_api,
            PluginPayload::DocumentTranslator(contract) => contract.schema_version,
        };
        let requirements = Self {
            plugin_sdk_version,
            manifest_schema: package.manifest.schema_version,
            package_schema: package.package_schema,
            release_schema: release.release_schema,
            plugin_kind: package.manifest.kind,
            payload_schema,
            host_bundle_schema,
            host_schema,
        };
        requirements.validate()?;
        ensure!(
            requirements.host_bundle_schema.is_some() == release.host_bundle_digest.is_some(),
            "plugin host compatibility does not match the signed release"
        );
        Ok(requirements)
    }

    /// Validate one release-derived generic compatibility description.
    ///
    /// # Errors
    /// Returns when versions or host capability fields are malformed.
    pub fn validate(&self) -> Result<()> {
        if let Some(version) = &self.plugin_sdk_version {
            validate_version(version, "Plugin SDK version")?;
        }
        for (label, value) in [
            ("Plugin manifest schema", self.manifest_schema),
            ("Plugin package schema", self.package_schema),
            ("Plugin release schema", self.release_schema),
            ("Plugin payload schema", self.payload_schema),
        ] {
            ensure!(value > 0, "invalid {label}");
        }
        ensure!(
            self.host_bundle_schema.is_some() == self.host_schema.is_some(),
            "Plugin host compatibility is incomplete"
        );
        if let Some(schema) = self.host_bundle_schema {
            ensure!(schema > 0, "invalid Plugin host-bundle schema");
        }
        if let Some(schema) = self.host_schema {
            ensure!(schema > 0, "invalid Plugin host schema");
        }
        // New review-aware payloads require an envelope older readers skip
        // before decoding. Do not let a compatibility description advertise
        // a different envelope or understate the SDK needed to read it.
        let expected_review_schema = match (self.plugin_kind, self.payload_schema) {
            (PluginKind::WorkspaceExtension, 1 | 2) => Some(WORKSPACE_RELEASE_SCHEMA_VERSION),
            (PluginKind::WorkspaceExtension, 3) | (PluginKind::ReviewExtension, 1) => {
                Some(REVIEW_EXTENSION_RELEASE_SCHEMA_VERSION)
            }
            _ => None,
        };
        ensure!(
            self.plugin_kind != PluginKind::ReviewExtension
                || self.release_schema >= REVIEW_EXTENSION_RELEASE_SCHEMA_VERSION,
            "review extensions require release schema 8 or newer"
        );
        if let Some(expected) = expected_review_schema {
            ensure!(
                self.release_schema == expected,
                "review-aware Plugin payload requires its exact release schema"
            );
        }
        ensure!(
            (self.plugin_kind == PluginKind::EvalMetricPack)
                == (self.release_schema == EVAL_METRIC_PACK_RELEASE_SCHEMA_VERSION),
            "release schema 9 is reserved for eval metric packs"
        );
        ensure!(
            (self.plugin_kind == PluginKind::DocumentTranslator)
                == (self.release_schema == DOCUMENT_TRANSLATOR_RELEASE_SCHEMA_VERSION),
            "release schema 10 is reserved for document translators"
        );
        self.validate_release_schema(expected_review_schema)
    }

    /// What each release schema allows and requires of its Plugin.
    fn validate_release_schema(&self, expected_review_schema: Option<u16>) -> Result<()> {
        match self.release_schema {
            RELEASE_SCHEMA_MIN_VERSION => ensure!(
                self.host_bundle_schema.is_none(),
                "Plugin release schema 1 cannot declare host compatibility"
            ),
            HOST_RELEASE_SCHEMA_VERSION => ensure!(
                self.host_bundle_schema.is_some(),
                "Plugin release schema 2 requires host compatibility"
            ),
            WORKSPACE_RELEASE_SCHEMA_VERSION => ensure!(
                self.plugin_kind == PluginKind::WorkspaceExtension
                    && matches!(self.payload_schema, 1 | 2)
                    && self.host_bundle_schema.is_none(),
                "Plugin release schema 3 is reserved for workspace extension schemas 1 and 2"
            ),
            EXECUTION_RELEASE_SCHEMA_VERSION => ensure!(
                self.plugin_kind == PluginKind::AgentProvider,
                "Plugin release schema 4 is reserved for execution-capable Agents"
            ),
            MCP_SERVER_RELEASE_SCHEMA => ensure!(
                self.plugin_kind == PluginKind::McpServer && self.host_bundle_schema.is_none(),
                "release schema 6 is reserved for MCP servers"
            ),
            SESSION_EXTENSION_RELEASE_SCHEMA_VERSION => ensure!(
                matches!(
                    self.plugin_kind,
                    PluginKind::MemoryBackend | PluginKind::CallProfile
                ) && self.host_bundle_schema.is_none(),
                "Plugin release schema 5 is reserved for session extensions"
            ),
            MACHINE_BROWSER_RELEASE_SCHEMA_VERSION => ensure!(
                self.plugin_kind == PluginKind::MachineBrowser && self.host_bundle_schema.is_none(),
                "Plugin release schema 7 is reserved for Machine browsers"
            ),
            REVIEW_EXTENSION_RELEASE_SCHEMA_VERSION => ensure!(
                expected_review_schema == Some(REVIEW_EXTENSION_RELEASE_SCHEMA_VERSION)
                    && self.host_bundle_schema.is_none()
                    && self
                        .plugin_sdk_version
                        .as_deref()
                        .is_some_and(review_extension::supports_review_extensions),
                "Plugin release schema 8 requires a data-only review extension or workspace schema 3 and Plugin SDK 1.26 or newer"
            ),
            EVAL_METRIC_PACK_RELEASE_SCHEMA_VERSION => ensure!(
                self.payload_schema == EVAL_METRIC_REGISTRY_API
                    && self.host_bundle_schema.is_none(),
                "release schema 9 requires a declarative eval metric pack with registry API 1"
            ),
            DOCUMENT_TRANSLATOR_RELEASE_SCHEMA_VERSION => ensure!(
                self.payload_schema == 1 && self.host_bundle_schema.is_none(),
                "release schema 10 requires a declarative document translator with schema 1"
            ),
            _ => {}
        }
        Ok(())
    }
}

impl PluginContractInventory {
    #[must_use]
    pub fn current_machine(host_schema: u16) -> Self {
        Self {
            plugin_sdk_version: PLUGIN_SDK_VERSION.to_owned(),
            min_manifest_schema: MANIFEST_SCHEMA_VERSION,
            max_manifest_schema: MANIFEST_SCHEMA_VERSION,
            min_package_schema: PACKAGE_SCHEMA_VERSION,
            max_package_schema: PACKAGE_SCHEMA_VERSION,
            min_release_schema: RELEASE_SCHEMA_MIN_VERSION,
            max_release_schema: REVIEW_EXTENSION_RELEASE_SCHEMA_VERSION,
            min_agent_provider_schema: cowboy_provider_sdk::LEGACY_PACKAGE_SCHEMA_VERSION,
            max_agent_provider_schema: PROVIDER_PACKAGE_SCHEMA_VERSION,
            min_authentication_provider_schema: AUTHENTICATION_PROVIDER_SCHEMA_MIN_VERSION,
            max_authentication_provider_schema: AUTHENTICATION_PROVIDER_SCHEMA_VERSION,
            min_code_intelligence_schema: CODE_INTELLIGENCE_SCHEMA_MIN_VERSION,
            max_code_intelligence_schema: CODE_INTELLIGENCE_SCHEMA_VERSION,
            min_host_bundle_schema: HOST_BUNDLE_SCHEMA_VERSION,
            max_host_bundle_schema: HOST_BUNDLE_SCHEMA_VERSION,
            min_host_schema: host_schema,
            max_host_schema: host_schema,
        }
    }

    /// Validate one advertised Machine capability envelope.
    ///
    /// # Errors
    /// Returns when a version is malformed or a supported interval is empty.
    pub fn validate(&self) -> Result<()> {
        validate_version(&self.plugin_sdk_version, "Machine Plugin SDK version")?;
        for (label, minimum, maximum) in [
            (
                "Plugin manifest schema",
                self.min_manifest_schema,
                self.max_manifest_schema,
            ),
            (
                "Plugin package schema",
                self.min_package_schema,
                self.max_package_schema,
            ),
            (
                "Plugin release schema",
                self.min_release_schema,
                self.max_release_schema,
            ),
            (
                "Agent Provider payload schema",
                self.min_agent_provider_schema,
                self.max_agent_provider_schema,
            ),
            (
                "Authentication Provider payload schema",
                self.min_authentication_provider_schema,
                self.max_authentication_provider_schema,
            ),
            (
                "code-intelligence payload schema",
                self.min_code_intelligence_schema,
                self.max_code_intelligence_schema,
            ),
            (
                "Plugin host-bundle schema",
                self.min_host_bundle_schema,
                self.max_host_bundle_schema,
            ),
            (
                "Plugin host schema",
                self.min_host_schema,
                self.max_host_schema,
            ),
        ] {
            ensure!(
                minimum > 0 && minimum <= maximum,
                "invalid {label} interval"
            );
        }
        Ok(())
    }

    /// Return a typed incompatibility before package bytes cross the Machine
    /// control channel.
    #[must_use]
    pub fn compatibility_problem(
        &self,
        requirements: &PluginCompatibilityRequirements,
        plugin_id: &str,
        plugin_version: &str,
        supported_platforms: &[PlatformTarget],
        target: &PlatformTarget,
    ) -> Option<PluginCompatibilityProblem> {
        if let Err(error) = self.validate() {
            return Some(PluginCompatibilityProblem::new(
                PluginCompatibilityCode::CapabilityInventoryInvalid,
                format!("Cowboy Machine reported an invalid Plugin capability inventory: {error}"),
            ));
        }
        if let Err(error) = requirements.validate() {
            return Some(PluginCompatibilityProblem::new(
                PluginCompatibilityCode::ReleaseContractInvalid,
                format!("Plugin release has an invalid compatibility contract: {error}"),
            ));
        }
        let update = |requirement: &str| {
            format!(
                "Plugin {plugin_id} {plugin_version} requires {requirement}. Update Cowboy Machine before installing or upgrading this Plugin."
            )
        };
        if let Some(problem) = self.schema_problem(requirements, plugin_id, plugin_version) {
            return Some(problem);
        }
        if let Some(required_sdk) = &requirements.plugin_sdk_version {
            let required_sdk = Version::parse(required_sdk).ok()?;
            let machine_sdk = Version::parse(&self.plugin_sdk_version).ok()?;
            if required_sdk.major != machine_sdk.major || required_sdk > machine_sdk {
                return Some(PluginCompatibilityProblem::new(
                    PluginCompatibilityCode::PluginSdkUnsupported,
                    update(&format!("Cowboy Plugin SDK {required_sdk}")),
                ));
            }
        }
        if !supported_platforms.contains(target) {
            return Some(PluginCompatibilityProblem::new(
                PluginCompatibilityCode::PlatformUnsupported,
                format!(
                    "Plugin {plugin_id} {plugin_version} is not published for this Cowboy Machine platform."
                ),
            ));
        }
        None
    }

    fn payload_range(&self, kind: PluginKind) -> (u16, u16, &'static str) {
        match kind {
            PluginKind::AgentProvider => (
                self.min_agent_provider_schema,
                self.max_agent_provider_schema,
                "Agent Provider payload schema",
            ),
            PluginKind::AuthenticationProvider => (
                self.min_authentication_provider_schema,
                self.max_authentication_provider_schema,
                "Authentication Provider payload schema",
            ),
            PluginKind::EvalMetricPack => (1, 0, "Controller-only eval metric pack schema"),
            PluginKind::DocumentTranslator => (1, 0, "Controller-only document translator schema"),
            PluginKind::CodeIntelligence => (
                self.min_code_intelligence_schema,
                self.max_code_intelligence_schema,
                "code-intelligence payload schema",
            ),
            // SDK version is already attested by challenge proof v3. Derive
            // schema-one support from it without changing historical proofs.
            PluginKind::WorkspaceExtension => (
                1,
                Version::parse(&self.plugin_sdk_version).map_or(0, |v| {
                    if review_extension::supports_review_extensions(&self.plugin_sdk_version) {
                        3
                    } else if v >= Version::new(1, 10, 0) {
                        2
                    } else {
                        u16::from(v >= Version::new(1, 9, 0))
                    }
                }),
                "workspace extension schema (Plugin SDK 1.9/1.10/1.26)",
            ),
            PluginKind::TelemetryBackend => (
                1,
                Version::parse(&self.plugin_sdk_version).map_or(0, |version| {
                    if version >= Version::new(1, 8, 0) {
                        2
                    } else {
                        u16::from(version >= Version::new(1, 7, 0))
                    }
                }),
                "telemetry payload schema (Plugin SDK 1.7/1.8)",
            ),
            PluginKind::McpServer => (
                1,
                u16::from(
                    Version::parse(&self.plugin_sdk_version)
                        .is_ok_and(|v| v >= Version::new(1, 13, 0)),
                ),
                "MCP server schema (Plugin SDK 1.13)",
            ),
            // Derived from the attested SDK version like the other data-only kinds.
            PluginKind::MemoryBackend | PluginKind::CallProfile => (
                1,
                u16::from(
                    Version::parse(&self.plugin_sdk_version).is_ok_and(|version| {
                        let (major, minor, patch) = SESSION_EXTENSION_SDK;
                        version >= Version::new(major, minor, patch)
                    }),
                ),
                "session extension payload schema (Plugin SDK 1.12)",
            ),
            PluginKind::ReviewExtension => (
                1,
                u16::from(review_extension::supports_review_extensions(
                    &self.plugin_sdk_version,
                )),
                "review extension payload schema (Plugin SDK 1.26)",
            ),
            PluginKind::MachineBrowser => (
                1,
                u16::from(
                    Version::parse(&self.plugin_sdk_version).is_ok_and(|version| {
                        let (major, minor, patch) = MACHINE_BROWSER_SDK;
                        version >= Version::new(major, minor, patch)
                    }),
                ),
                "machine browser payload schema (Plugin SDK 1.14)",
            ),
        }
    }

    fn schema_problem(
        &self,
        requirements: &PluginCompatibilityRequirements,
        plugin_id: &str,
        plugin_version: &str,
    ) -> Option<PluginCompatibilityProblem> {
        let (min_payload, max_payload, payload_label) =
            self.payload_range(requirements.plugin_kind);
        for (value, minimum, maximum, code, label) in [
            (
                requirements.manifest_schema,
                self.min_manifest_schema,
                self.max_manifest_schema,
                PluginCompatibilityCode::ManifestSchemaUnsupported,
                "Plugin manifest schema",
            ),
            (
                requirements.package_schema,
                self.min_package_schema,
                self.max_package_schema,
                PluginCompatibilityCode::PackageSchemaUnsupported,
                "Plugin package schema",
            ),
            (
                requirements.release_schema,
                self.min_release_schema,
                self.max_release_schema,
                PluginCompatibilityCode::ReleaseSchemaUnsupported,
                "Plugin release schema",
            ),
            (
                requirements.payload_schema,
                min_payload,
                max_payload,
                PluginCompatibilityCode::PayloadSchemaUnsupported,
                payload_label,
            ),
        ] {
            if !(minimum..=maximum).contains(&value) {
                return Some(plugin_requirement_problem(
                    code,
                    plugin_id,
                    plugin_version,
                    label,
                    value,
                ));
            }
        }
        for (schema, minimum, maximum, code, label) in [
            (
                requirements.host_bundle_schema,
                self.min_host_bundle_schema,
                self.max_host_bundle_schema,
                PluginCompatibilityCode::HostBundleSchemaUnsupported,
                "Plugin host-bundle schema",
            ),
            (
                requirements.host_schema,
                self.min_host_schema,
                self.max_host_schema,
                PluginCompatibilityCode::HostSchemaUnsupported,
                "Plugin host schema",
            ),
        ] {
            if let Some(schema) = schema
                && !(minimum..=maximum).contains(&schema)
            {
                return Some(plugin_requirement_problem(
                    code,
                    plugin_id,
                    plugin_version,
                    label,
                    schema,
                ));
            }
        }
        None
    }
}

fn plugin_requirement_problem(
    code: PluginCompatibilityCode,
    plugin_id: &str,
    plugin_version: &str,
    label: &str,
    value: u16,
) -> PluginCompatibilityProblem {
    PluginCompatibilityProblem::new(
        code,
        format!(
            "Plugin {plugin_id} {plugin_version} requires {label} {value}. Update Cowboy Machine before installing or upgrading this Plugin."
        ),
    )
}
