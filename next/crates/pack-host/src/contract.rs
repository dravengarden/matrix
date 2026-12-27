//! The generated Rust aliases erase refinements such as list and token bounds.
//! Read those from the same generated descriptor, never from a second schema.
use actor_contract::{ActorInput, Proposal};
use anyhow::{Context, Result, bail, ensure};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::sync::LazyLock;

static TYPES: LazyLock<Value> = LazyLock::new(|| {
    let mut descriptor: Value =
        serde_json::from_str(include_str!("../../../contract/descriptor.json"))
            .expect("generated contract descriptor");
    assert_eq!(descriptor["version"], 1);
    descriptor["types"].take()
});

pub fn input(bytes: &[u8]) -> Result<()> {
    decode::<ActorInput>("ActorInput", bytes).map(drop)
}

pub fn proposal(bytes: &[u8]) -> Result<Proposal> {
    decode("Proposal", bytes)
}

fn decode<T: DeserializeOwned>(name: &str, bytes: &[u8]) -> Result<T> {
    let raw = serde_json::from_slice(bytes).context("invalid JSON")?;
    check(name, &raw, name)?;
    // Decode the original bytes, so duplicate fields cannot disappear in Value.
    Ok(serde_json::from_slice(bytes)?)
}

fn check(name: &str, value: &Value, path: &str) -> Result<()> {
    let rule = &TYPES[name];
    let max = rule["max"].as_u64().unwrap_or(0);
    let valid = match rule["kind"].as_str() {
        Some("object") => {
            let obj = value
                .as_object()
                .with_context(|| format!("{path}: expected object, got {value}"))?;
            let fields = rule["fields"].as_array().context("missing fields")?;
            for key in obj.keys() {
                ensure!(
                    fields.iter().any(|f| f["name"] == *key),
                    "{path}.{key}: unknown field, got {}",
                    obj[key]
                );
            }
            for field in fields {
                let key = field["name"].as_str().context("missing field name")?;
                if let Some(child) = obj.get(key) {
                    check(
                        field["type"].as_str().context("missing type")?,
                        child,
                        &format!("{path}.{key}"),
                    )?;
                } else {
                    ensure!(
                        field["optional"] == true,
                        "{path}.{key}: required, got missing"
                    );
                }
            }
            true
        }
        Some("union") => {
            let tag = &value["tag"];
            let variant = rule["variants"]
                .as_array()
                .context("missing variants")?
                .iter()
                .filter_map(Value::as_str)
                .find(|v| {
                    let kind = &TYPES[*v]["fields"][0]["type"];
                    kind.as_str().is_some_and(|t| &TYPES[t]["value"] == tag)
                })
                .with_context(|| format!("{path}.tag: unknown {name}, got {tag}"))?;
            return check(variant, value, path);
        }
        Some("list") => {
            let items = value
                .as_array()
                .with_context(|| format!("{path}: expected array, got {value}"))?;
            ensure!(
                items.len() as u64 <= max,
                "{path}: at most {max} items, got {}",
                items.len()
            );
            let item = rule["item"].as_str().context("missing list type")?;
            for (i, child) in items.iter().enumerate() {
                check(item, child, &format!("{path}[{i}]"))?;
            }
            true
        }
        Some("enum") => rule["values"]
            .as_array()
            .context("missing enum choices")?
            .contains(value),
        Some("const") => *value == rule["value"],
        Some("int") => value
            .as_u64()
            .is_some_and(|n| n <= max && n >= rule["min"].as_u64().unwrap_or(0)),
        Some("text") => value
            .as_str()
            .is_some_and(|s| s.chars().count() as u64 <= max),
        Some("token") => {
            let first = rule["first"].as_str().context("missing token prefix")?;
            let rest = rule["rest"].as_str().context("missing token alphabet")?;
            value.as_str().is_some_and(|s| {
                let mut chars = s.chars();
                s.len() as u64 <= max
                    && chars.next().is_some_and(|c| first.contains(c))
                    && chars.all(|c| rest.contains(c))
            })
        }
        _ => bail!("{path}: unsupported contract rule {name}"),
    };
    ensure!(valid, "{path}: expected {name} {rule}, got {value}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_fields_and_unknown_shapes_fail() {
        for bad in [
            r#"{"state":"a","state":"b","log":[],"messages":[],"timers":[],"effects":[]}"#,
            r#"{"state":"a","log":[],"messages":[],"timers":[],"effects":[],"extra":true}"#,
            r#"{"state":"a","log":[],"messages":[],"timers":[],"effects":[{"effect_id":"id","kind":"x","class":"other","payload":""}]}"#,
            r#"{"state":"a","log":[],"messages":[],"timers":[],"effects":[],"log":[]}"#,
            r#"{"state":"a","log":[],"messages":[],"timers":[]}"#,
        ] {
            assert!(proposal(bad.as_bytes()).is_err(), "{bad}");
        }
    }
}
