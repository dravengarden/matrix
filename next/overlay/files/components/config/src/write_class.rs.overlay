//! Who may change a setting.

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
            || self.key == "diagnostics.signal_source_catalog"
            || self.key == "browsers.default_machine"
        {
            ConfigWriteClass::OperatorHostOnly
        } else {
            ConfigWriteClass::Standard
        }
    }
}
