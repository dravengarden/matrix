use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Compare the observed launch verbatim, including path spelling and argv order.
#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PassthroughBaseline {
    pub executable_digest: String,
    pub uid: u32,
    pub state_root: String,
    pub unit_name: String,
    /// Effective systemd launch properties with canonical values, keyed by name.
    pub unit_properties: BTreeMap<String, String>,
    pub apparmor_profile: String,
    pub argv: Vec<String>,
    pub env_fingerprint: String,
    pub egress_profile: String,
    /// Observed address and route, independent of the configured profile.
    pub observed_egress: String,
    pub initial_instructions_digest: String,
    pub mcp_tool_schema_digest: String,
}

/// Report field names only. Launch arguments and environment data stay local.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct FieldDiff {
    pub field: &'static str,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct EquivalenceReport {
    pub passed: bool,
    pub diffs: Vec<FieldDiff>,
}

/// Hold the accepted launch fixed across candidate checks.
pub struct PassthroughEquivalenceCheck<'a> {
    pub expected: &'a PassthroughBaseline,
}

impl PassthroughEquivalenceCheck<'_> {
    pub fn compare(&self, actual: &PassthroughBaseline) -> EquivalenceReport {
        compare_passthrough_baseline(self.expected, actual)
    }
}

pub fn compare_passthrough_baseline(
    expected: &PassthroughBaseline,
    actual: &PassthroughBaseline,
) -> EquivalenceReport {
    // Exhaustive destructuring makes adding a field without comparing it a
    // compile error. Keep the report in declaration order.
    macro_rules! compare_fields {
        ($($field:ident),+ $(,)?) => {{
            let PassthroughBaseline { $($field),+ } = expected;
            let mut diffs = Vec::new();
            $(
                if $field != &actual.$field {
                    diffs.push(FieldDiff { field: stringify!($field) });
                }
            )+
            EquivalenceReport { passed: diffs.is_empty(), diffs }
        }};
    }
    compare_fields!(
        executable_digest,
        uid,
        state_root,
        unit_name,
        unit_properties,
        apparmor_profile,
        argv,
        env_fingerprint,
        egress_profile,
        observed_egress,
        initial_instructions_digest,
        mcp_tool_schema_digest,
    )
}
