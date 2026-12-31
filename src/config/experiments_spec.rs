//! Declarative experiment spec document parsing.

/// Parse a declarative experiment spec document from JSON or TOML.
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
