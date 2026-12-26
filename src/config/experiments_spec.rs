//! Configuration write classes and declarative experiment spec document parsing.

use serde::Serialize;

/// Who is permitted to mutate a configuration field.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigWriteClass {
    /// Editable by the Owner via `configuration.service_set` or host CLI.
    Standard,
    /// Protected policy or host-wiring setting: only mutable via host-level `cowboy config apply`.
    /// Agent/MCP callers (including Owner-backed sessions) are denied for both
    /// writes and resets-to-default (`null`).
    OperatorHostOnly,
}

impl super::Field {
    #[must_use]
    pub fn write_class(&self) -> ConfigWriteClass {
        if self.key.starts_with("experiments.")
            || self.key.starts_with("evals.")
            || self.key.starts_with("views.")
            || self.key == "diagnostics.signal_source_catalog"
            || self.key == "browsers.default_machine"
        {
            ConfigWriteClass::OperatorHostOnly
        } else {
            ConfigWriteClass::Standard
        }
    }
}

/// Parse a declarative experiment spec document from JSON or TOML.
#[cfg(feature = "full")]
pub fn parse_experiment_spec_document(
    text: &str,
    file_hint: Option<&str>,
) -> anyhow::Result<crate::store::experiments::ExperimentSpec> {
    let trimmed = text.trim();
    anyhow::ensure!(!trimmed.is_empty(), "experiment spec document is empty");
    let prefer_toml = file_hint.is_some_and(|p| {
        std::path::Path::new(p)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"))
    });
    if prefer_toml {
        let val: serde_json::Value = toml::from_str(trimmed)
            .map_err(|e| anyhow::anyhow!("invalid experiment spec TOML: {e}"))?;
        return serde_json::from_value(val)
            .map_err(|e| anyhow::anyhow!("invalid experiment spec fields: {e}"));
    }
    match serde_json::from_str::<crate::store::experiments::ExperimentSpec>(trimmed) {
        Ok(spec) => Ok(spec),
        Err(json_err) => {
            if let Ok(val) = toml::from_str::<serde_json::Value>(trimmed) {
                serde_json::from_value(val)
                    .map_err(|e| anyhow::anyhow!("invalid experiment spec fields: {e}"))
            } else {
                Err(anyhow::anyhow!("invalid experiment spec JSON: {json_err}"))
            }
        }
    }
}
