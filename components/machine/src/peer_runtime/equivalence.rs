use crate::passthrough_policy::{
    EquivalenceReport, PassthroughBaseline, PassthroughEquivalenceCheck,
};
use anyhow::{Result, ensure};

fn descriptor(input: &str) -> Result<PassthroughBaseline> {
    // The policy type denies unknown fields in both formats. Never propagate
    // parser excerpts containing launch arguments or environment fingerprints.
    let launch: PassthroughBaseline = if input.trim_start().starts_with('{') {
        serde_json::from_str::<JsonProperties>(input)
            .and_then(|_| serde_json::from_str(input))
            .ok()
    } else {
        toml::from_str(input).ok()
    }
    .ok_or_else(|| anyhow::anyhow!("invalid launch descriptor"))?;
    ensure!(
        [
            &launch.executable_digest,
            &launch.state_root,
            &launch.unit_name,
            &launch.apparmor_profile,
            &launch.env_fingerprint,
            &launch.egress_profile,
            &launch.observed_egress,
            &launch.initial_instructions_digest,
            &launch.mcp_tool_schema_digest,
        ]
        .iter()
        .all(|field| !field.trim().is_empty()),
        "missing launch evidence"
    );
    Ok(launch)
}

/// Release only on a successful parse and a passing report. Drift reports
/// contain canonical descriptor field names, never descriptor values.
pub fn passthrough_equivalence_check(accepted: &str, candidate: &str) -> Result<EquivalenceReport> {
    let expected = descriptor(accepted)?;
    let actual = descriptor(candidate)?;
    Ok(PassthroughEquivalenceCheck {
        expected: &expected,
    }
    .compare(&actual))
}

// Serde rejects duplicate struct fields, but the baseline's BTreeMap would
// silently keep the last occurrence of a repeated systemd property in JSON.
// TOML already rejects duplicate keys at every level.
#[derive(serde::Deserialize)]
struct JsonProperties {
    #[serde(deserialize_with = "unique_keys", rename = "unit_properties")]
    _checked: (),
}

fn unique_keys<'de, D: serde::Deserializer<'de>>(input: D) -> Result<(), D::Error> {
    struct Keys;
    impl<'de> serde::de::Visitor<'de> for Keys {
        type Value = ();

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("unique systemd properties")
        }

        fn visit_map<M: serde::de::MapAccess<'de>>(self, mut map: M) -> Result<(), M::Error> {
            let mut seen = std::collections::HashSet::new();
            while let Some(key) = map.next_key::<String>()? {
                if !seen.insert(key) {
                    return Err(serde::de::Error::custom("duplicate unit property"));
                }
                map.next_value::<serde::de::IgnoredAny>()?;
            }
            Ok(())
        }
    }
    input.deserialize_map(Keys)
}
