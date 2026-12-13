//! Signed Backend contracts. Legacy IDs are mapped only by exact package identity.
use super::*;

pub(super) const PACKAGE: u16 = 3;
pub(super) const AUTH: u16 = 2;
pub(super) const CONTROLLER: u16 = 3;

#[must_use]
pub fn legacy_backend(provider: &str) -> Option<&'static str> {
    Some(match provider {
        "claude-code" => "claude-code.anthropic",
        "claude-deepseek" => "claude-code.deepseek",
        "codex" => "codex.openai",
        "codex-deepseek" => "codex.deepseek",
        "matrix-pi-openai" => "matrix-pi.openai",
        "matrix-pi-anthropic" => "matrix-pi.anthropic",
        "matrix-pi-deepseek" => "matrix-pi.deepseek",
        "matrix-pi-gemini" => "matrix-pi.google",
        "antigravity" => "antigravity.google",
        "grok" => "grok.xai",
        "deepseek-harness" => "deepseek-harness.deepseek",
        _ => return None,
    })
}

#[must_use]
pub fn backend_parts(id: &str) -> Option<(&str, &str)> {
    let (runtime, vendor) = id.split_once('.')?;
    let valid = |s: &str| {
        s.len() <= 128
            && s.split('-').all(|part| {
                !part.is_empty()
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            })
    };
    (valid(runtime) && valid(vendor)).then_some((runtime, vendor))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Custody {
    MachineNative,
    Portable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialKind {
    Subscription,
    ApiKey,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackendMethod {
    pub id: String,
    pub kind: CredentialKind,
    pub credential_schema: String,
    pub custody: Custody,
    pub requires_host_placement_pin: bool,
    pub service_admission_required: bool,
    pub network_constraints: Vec<String>,
    pub identity_extractor: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Backend {
    pub id: String,
    pub vendor: String,
    pub available: bool,
    pub methods: Vec<BackendMethod>,
    pub runtime: RuntimeContract,
    pub projection: AuthenticationContract,
    pub model_catalog: BTreeMap<String, String>,
    pub presets: Vec<ConfigurationPreset>,
    pub usage_collector: String,
}

pub(super) fn present<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<Backend>>, D::Error> {
    Vec::deserialize(d).map(Some)
}

impl ProviderManifest {
    /// Resolve a selector only on an already authenticated package.
    /// # Errors
    /// Refuses missing, disabled or ambiguous Backend records.
    pub fn backend(&self, id: &str) -> Result<&Backend> {
        let mut matches = self.backends.iter().flatten().filter(|b| b.id == id);
        let backend = matches.next().context("unknown Backend")?;
        ensure!(
            matches.next().is_none() && backend.available,
            "Backend unavailable or ambiguous"
        );
        Ok(backend)
    }

    pub(super) fn validate_backends(&self, current: bool) -> Result<()> {
        let Some(backends) = &self.backends else {
            ensure!(
                self.authentication.schema_version == 1,
                "Backend declaration required"
            );
            return Ok(());
        };
        let sdk = semver::Version::parse(&self.sdk_version)?;
        let floor = semver::Version::new(3, 11, 0);
        ensure!(
            sdk.major == 3
                && sdk >= floor
                && (!current || sdk <= floor)
                && self.authentication.schema_version == AUTH
                && !backends.is_empty(),
            "unsupported Backend grammar"
        );
        let mut ids = BTreeSet::new();
        for b in backends {
            let (runtime, _) = backend_parts(&b.id).context("invalid Backend id")?;
            ensure!(
                runtime == self.id && ids.insert(&b.id),
                "duplicate or unrelated Backend"
            );
            validate_id(&b.vendor, "Backend vendor")?;
            validate_id(&b.usage_collector, "usage collector")?;
            for (model, lineage) in &b.model_catalog {
                ensure!(
                    !model.trim().is_empty() && !lineage.trim().is_empty(),
                    "missing model lineage"
                );
            }
            b.runtime.validate()?;
            b.projection.validate()?;
            ensure!(
                b.projection.schema_version == AUTH,
                "invalid Backend projection version"
            );
            validate_auth_runtime_link(&b.projection, &b.runtime)?;
            let mut configuration = self.configuration.clone();
            configuration.presets.clone_from(&b.presets);
            configuration.validate()?;
            b.validate_methods()?;
        }
        Ok(())
    }
}

impl Backend {
    fn validate_methods(&self) -> Result<()> {
        let mut ids = BTreeSet::new();
        ensure!(
            !self.methods.is_empty() && self.methods.len() == self.projection.methods.len(),
            "incomplete Backend methods"
        );
        for m in &self.methods {
            ensure!(ids.insert(&m.id), "duplicate Backend method");
            let method = self
                .projection
                .methods
                .iter()
                .find(|v| v.id == m.id)
                .context("missing method executor")?;
            validate_id(&m.credential_schema, "credential schema")?;
            validate_id(&m.identity_extractor, "identity extractor")?;
            for constraint in &m.network_constraints {
                validate_id(constraint, "network constraint")?;
            }
            if self.id == "claude-code.anthropic" && m.kind == CredentialKind::Subscription {
                ensure!(
                    m.custody == Custody::MachineNative && m.requires_host_placement_pin,
                    "Anthropic subscription requires pinned native custody"
                );
            }
            if m.kind == CredentialKind::ApiKey {
                ensure!(
                    method.flow == AuthFlow::SecretInput,
                    "API key requires a secret input method"
                );
            }
            if m.custody == Custody::MachineNative {
                ensure!(
                    method.native_identity.is_some(),
                    "native method requires identity evidence"
                );
            }
        }
        Ok(())
    }
}

pub(super) fn check_envelope(bytes: &[u8], current: bool) -> Result<()> {
    let value: serde_json::Value = serde_json::from_slice(bytes)?;
    let m = &value["manifest"];
    if m.get("backends").is_none() {
        ensure!(
            value["package_schema"] == 2 && m["authentication"]["schema_version"] == 1,
            "invalid legacy Provider package schema"
        );
        return Ok(());
    }
    let sdk = semver::Version::parse(m["sdk_version"].as_str().context("missing SDK version")?)?;
    let floor = semver::Version::new(3, 11, 0);
    ensure!(
        value["package_schema"] == PACKAGE
            && m["authentication"]["schema_version"] == AUTH
            && sdk.major == 3
            && sdk >= floor
            && (!current || sdk <= floor)
            && m["backends"].as_array().is_some_and(|v| !v.is_empty()),
        "unsupported Backend envelope"
    );
    Ok(())
}

#[cfg(test)]
pub(super) fn exercise_reader(mut package: ProviderPackage) {
    let original = package.canonical_bytes().unwrap();
    let mut raw: serde_json::Value = serde_json::from_slice(&original).unwrap();
    for invalid in [serde_json::Value::Null, serde_json::json!([])] {
        raw["manifest"]["backends"] = invalid;
        assert!(ProviderPackage::from_bytes(&serde_json::to_vec(&raw).unwrap()).is_err());
    }
    let m = &mut package.manifest;
    m.sdk_version = "3.11.0".into();
    m.authentication.schema_version = 2;
    m.compatibility.min_controller_contract = 3;
    m.compatibility.max_controller_contract = 3;
    m.compatibility.auth_contract_fingerprint = fingerprint_typed_json(&m.authentication).unwrap();
    let methods = m
        .authentication
        .methods
        .iter()
        .map(|v| BackendMethod {
            id: v.id.clone(),
            kind: if v.flow == AuthFlow::SecretInput {
                CredentialKind::ApiKey
            } else {
                CredentialKind::Subscription
            },
            credential_schema: m.authentication.portable_schema.clone(),
            custody: Custody::Portable,
            requires_host_placement_pin: false,
            service_admission_required: false,
            network_constraints: vec![],
            identity_extractor: "subject".into(),
        })
        .collect();
    let b = Backend {
        id: "grok.xai".into(),
        vendor: "xai".into(),
        available: true,
        methods,
        runtime: m.runtime.clone(),
        projection: m.authentication.clone(),
        model_catalog: BTreeMap::new(),
        presets: m.configuration.presets.clone(),
        usage_collector: "usage".into(),
    };
    let mut disabled = b.clone();
    disabled.available = false;
    disabled.id = "grok.disabled".into();
    m.backends = Some(vec![b, disabled]);
    package.package_schema = 3;
    package.contract_fingerprint = contract_fingerprint(m).unwrap();
    let mut raw = serde_json::to_value(&package).unwrap();
    assert!(raw["manifest"].get("backends").is_none());
    raw["manifest"]["backends"] = serde_json::to_value(&package.manifest.backends).unwrap();
    let bytes = serde_json::to_vec(&raw).unwrap();
    let decoded = ProviderPackage::from_bytes(&bytes).unwrap();
    assert_eq!(decoded, package);
    assert_eq!(
        ProviderPackage::from_historical_bytes(&bytes).unwrap(),
        package
    );
    assert!(decoded.manifest.backend("grok.xai").is_ok());
    assert!(decoded.manifest.backend("grok.disabled").is_err());
    assert!(decoded.canonical_bytes().is_err());
    let ui = serde_json::to_value(decoded.manifest.ui_projection()).unwrap();
    assert!(ui.get("backends").is_none() && ui.get("runtime").is_none());
    for (path, bad) in [
        ("/package_schema", serde_json::json!(2)),
        ("/package_schema", serde_json::json!(4)),
        (
            "/manifest/authentication/schema_version",
            serde_json::json!(1),
        ),
        ("/manifest/sdk_version", serde_json::json!("3.10.0")),
        (
            "/manifest/compatibility/max_machine_contract",
            serde_json::json!(3),
        ),
        (
            "/manifest/compatibility/max_controller_contract",
            serde_json::json!(2),
        ),
        ("/manifest/backends/0/id", serde_json::json!("grok../xai")),
        ("/manifest/backends/1/id", serde_json::json!("grok.xai")),
        (
            "/manifest/backends/0/methods/0/custody",
            serde_json::Value::Null,
        ),
    ] {
        let mut changed = raw.clone();
        *changed.pointer_mut(path).unwrap() = bad;
        let bytes = serde_json::to_vec(&changed).unwrap();
        assert!(ProviderPackage::from_bytes(&bytes).is_err(), "{path}");
        assert!(
            ProviderPackage::from_historical_bytes(&bytes).is_err(),
            "{path}"
        );
    }
    raw["manifest"]["backends"][0]["machine"] = serde_json::json!("ovh");
    assert!(serde_json::from_value::<ProviderPackage>(raw).is_err());
}
