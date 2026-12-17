//! Optional resident-host observation. Nothing in this envelope grants
//! scheduling authority or changes the retained execution worker protocol.
use super::{Config, SCHEMA_VERSION, Scope, Value};
use serde_json::{Value as Json, json};
use std::fmt::Write as _;

pub fn scalar(value: &Value) -> Json {
    match value {
        Value::Bool(b) => json!(b),
        Value::Integer(i) => json!(i),
        Value::Choice(c) => json!(c),
        Value::Duration(_) | Value::Bytes(_) => json!(value.to_toml().trim_matches('"')),
        Value::Path(_) | Value::Machine(_) | Value::Patterns(_) => json!("[redacted]"),
    }
}

fn render(config: &Config) -> String {
    let mut text = format!("schema = {SCHEMA_VERSION}\n");
    for (field, value, _) in config.entries() {
        if scalar(value) != "[redacted]" {
            writeln!(text, "{} = {}", field.key, value.to_toml()).expect("writing to a String");
        }
    }
    text
}

fn proof(machine: &str, challenge: &str, body: &str) -> Vec<u8> {
    json!(["matrix.device.v1", machine, challenge, body])
        .to_string()
        .into_bytes()
}

pub fn signed(
    identity: &crate::machine_auth::MachineIdentity,
    machine: &str,
    challenge: &str,
    config: &Config,
) -> anyhow::Result<Json> {
    anyhow::ensure!(config.scope() == Scope::Device);
    let body = render(config);
    let signature = identity.sign(&proof(machine, challenge, &body))?;
    Ok(json!({"body":body,"signature":signature}))
}

fn decode(body: &str) -> Option<Json> {
    let config = super::check_text(Scope::Device, body, None).config?;
    // Require exactly the canonical allowlisted scalar subset. A missing
    // field, unknown key or a free-form value invalidates the observation.
    if render(&config) != body {
        return None;
    }
    Some(
        config
            .entries()
            .map(|(field, value, _)| (field.key.to_owned(), scalar(value)))
            .collect(),
    )
}

pub fn verified(key: &str, machine: &str, challenge: &str, report: &Json) -> Option<Json> {
    let body = report["body"].as_str().filter(|b| b.len() <= 8192)?;
    let signature = report["signature"].as_str()?;
    if !crate::machine_auth::verify(key, &proof(machine, challenge, body), signature).ok()? {
        return None;
    }
    decode(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signed_report_is_authenticated_before_projection() {
        let dir = tempfile::tempdir().unwrap();
        let identity = crate::machine_auth::MachineIdentity::load_or_create(dir.path()).unwrap();
        let mut report =
            signed(&identity, "test", "epoch", &Config::defaults(Scope::Device)).unwrap();
        let key = identity.public_key();
        assert!(verified(key, "test", "epoch", &report).is_some());
        assert!(verified(key, "other", "epoch", &report).is_none());
        assert!(verified(key, "test", "other", &report).is_none());
        report["body"] = json!("changed");
        assert!(verified(key, "test", "epoch", &report).is_none());
    }

    #[test]
    fn device_report_is_closed_and_connection_bound() {
        let text = render(&Config::defaults(Scope::Device));
        let values = decode(&text).unwrap();
        assert_eq!(values.as_object().unwrap().len(), 45);
        assert_eq!(values["execution.user_mcp_allowlist"], "[redacted]");
        assert!(values["code.agent_process_budget"].is_number());
        assert!(decode("").is_none());
        assert!(
            decode(&format!(
                "{text}execution.user_mcp_allowlist = [\"private\"]\n"
            ))
            .is_none()
        );
        assert_ne!(proof("host", "one", &text), proof("host", "two", &text));
        assert_ne!(proof("host", "one", &text), proof("other", "one", &text));
    }
}
