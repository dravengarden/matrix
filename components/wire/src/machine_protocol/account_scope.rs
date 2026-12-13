//! Inbound-only scope. This type deliberately has no Serialize implementation.
use anyhow::{Context as _, Result, ensure};
use cowboy_provider_sdk::backend::{Custody, backend_parts, legacy_backend};
use serde::de::DeserializeOwned;
use serde_json::Value;

pub const FLOOR: u16 = 76;

pub use crate::provider_account::AccountScope as Scope;

#[derive(Debug)]
pub struct Inbound<T> {
    pub legacy: T,
    pub scope: Option<Scope>,
}

impl Scope {
    pub fn take(value: &mut Value, protocol: u16) -> Result<Option<Self>> {
        let obj = value.as_object_mut().context("expected account request")?;
        let (backend, custody) = (obj.remove("backend_id"), obj.remove("custody"));
        match (backend, custody) {
            (None, None) => Ok(None),
            (Some(Value::String(backend_id)), Some(custody)) => {
                ensure!(
                    protocol >= FLOOR && backend_parts(&backend_id).is_some(),
                    "unsupported Backend scope"
                );
                Ok(Some(Self {
                    backend_id,
                    custody: serde_json::from_value(custody)?,
                }))
            }
            _ => anyhow::bail!("incomplete Backend scope"),
        }
    }

    /// Call only after authenticating the package, method and frozen account.
    pub fn resolve(
        provider: &str,
        evidence: &Self,
        legacy: bool,
        wire: Option<&Self>,
    ) -> Result<Self> {
        if let Some(scope) = wire {
            ensure!(scope == evidence, "Backend or custody mismatch");
        } else {
            ensure!(
                legacy && legacy_backend(provider) == Some(evidence.backend_id.as_str()),
                "legacy Backend evidence missing"
            );
            if provider == "claude-code" {
                ensure!(
                    evidence.custody == Custody::MachineNative,
                    "unverified Anthropic subscription custody"
                );
            }
        }
        Ok(evidence.clone())
    }

    pub fn read<T: DeserializeOwned>(mut value: Value, protocol: u16) -> Result<Inbound<T>> {
        let scope = Self::take(&mut value, protocol)?;
        Ok(Inbound {
            legacy: serde_json::from_value(value)?,
            scope,
        })
    }
}

const COMMANDS: &[&str] = &[
    "query_account_admission",
    "stop_account_admission",
    "execution",
    "begin_native_login",
    "query_native_profile",
    "export_native_login",
    "collect_native_usage",
    "consume_native_reset",
    "collect_portable_usage",
    "consume_portable_reset",
    "renew_portable_credential",
    "translate_portable_blocks",
    "native_logout",
    "query_login_stop",
    "query_worker_exit",
    "account_sandbox_fence",
    "account_sandbox_remove",
    "purge_native_conversation",
    "prepare_native_binding",
    "begin_login",
    "cancel_login",
    "cancel_login_request",
    "submit_login_code",
    "apply_provider_auth",
    "finalize_provider_auth_candidate",
    "adapter_request",
    "invoke_plugin_host",
    "provider_usage_ack",
];
const EVENTS: &[&str] = &[
    "account_admission_observed",
    "execution_response",
    "provider_auth_receipt",
    "native_profile_completed",
    "native_profile_observed",
    "native_login_exported",
    "native_logout_observed",
    "login_stop_observed",
    "worker_exit_observed",
    "account_sandbox_fence_observed",
    "account_sandbox_remove_observed",
    "native_conversation_purged",
    "native_binding_prepared",
    "service_auth_candidate",
    "provider_auth_refresh_candidate",
    "command_result",
    "plugin_host_response",
    "login_challenge",
    "login_state",
    "adapter_response",
    "provider_usage_batch",
];

/// A continuation must match both its request and the original pair, including absence.
pub fn read_carrier(
    value: &mut Value,
    protocol: u16,
    expected: Option<(&str, Option<&Scope>)>,
) -> Result<Option<Scope>> {
    let scope = Scope::take(value, protocol)?;
    if let Some((id, expected)) = expected {
        ensure!(
            value["request_id"] == id && scope.as_ref() == expected,
            "account reply scope mismatch"
        );
    }
    if scope.is_some() {
        ensure!(
            value["command"]
                .as_str()
                .is_some_and(|c| COMMANDS.contains(&c))
                || value["event"].as_str().is_some_and(|e| EVENTS.contains(&e)),
            "unsupported scoped message"
        );
    }
    for key in ["request", "envelope", "launch"] {
        if let Some(nested) = value.get_mut(key).filter(|v| v.is_object()) {
            let requires_pair = nested.get("envelope_schema").is_some()
                || nested.get("backend_id").is_some()
                || nested.get("custody").is_some()
                || (nested.get("plugin_id").is_some() && nested.get("auth_generation").is_some());
            if requires_pair {
                let pair = Scope::take(nested, protocol)?;
                ensure!(pair == scope, "nested Backend scope mismatch");
                if let Some(schema) = nested.get("envelope_schema") {
                    ensure!(
                        if pair.is_some() {
                            schema == 3
                        } else {
                            schema == 1 || schema == 2
                        },
                        "invalid scoped proof version"
                    );
                }
            }
        }
    }
    Ok(scope)
}

fn frame(bytes: &mut Vec<u8>, field: &[u8]) {
    bytes.extend_from_slice(
        &u64::try_from(field.len())
            .expect("bounded field")
            .to_be_bytes(),
    );
    bytes.extend_from_slice(field);
}

impl Inbound<super::SealedProviderAuth> {
    pub fn sealed(value: Value, protocol: u16) -> Result<Self> {
        let request: Self = Scope::read(value, protocol)?;
        let e = &request.legacy;
        ensure!(
            matches!(
                (e.envelope_schema, &request.scope),
                (1 | 2, None) | (3, Some(_))
            ) && (e.envelope_schema != 1 || e.account_id.is_default()),
            "auth envelope schema mismatch"
        );
        Ok(request)
    }

    #[must_use]
    pub fn proof(&self) -> Vec<u8> {
        self.bytes(false)
    }
    #[must_use]
    pub fn aad(&self) -> Vec<u8> {
        self.bytes(true)
    }
    fn bytes(&self, aad: bool) -> Vec<u8> {
        let e = &self.legacy;
        let Some(scope) = &self.scope else {
            return if aad {
                e.authentication_aad()
            } else {
                e.proof()
            };
        };
        let mut bytes = if aad {
            b"cowboy.provider-auth.aad.v3\0".to_vec()
        } else {
            b"cowboy.provider-auth.proof.v3\0".to_vec()
        };
        let action = match e.action {
            super::ProviderAuthAction::Apply => "apply",
            super::ProviderAuthAction::Wipe => "wipe",
        };
        let custody = match scope.custody {
            Custody::MachineNative => "machine_native",
            Custody::Portable => "portable",
        };
        for field in [
            e.envelope_schema.to_string().as_str(),
            &e.provider_id,
            e.account_id.as_str(),
            &scope.backend_id,
            custody,
            &e.auth_generation.to_string(),
            &e.auth_contract_fingerprint,
            &e.projection_schema,
            action,
            &e.service_public_key,
        ] {
            frame(&mut bytes, field.as_bytes());
        }
        if !aad {
            for field in [&e.ephemeral_public_key, &e.nonce, &e.ciphertext] {
                frame(&mut bytes, field.as_bytes());
            }
        }
        bytes
    }
}

/// R2 can parse future scopes, but has no writer that can return an explicit
/// echo. Never dispatch an extended operation through the legacy event loop.
pub fn legacy_frame(text: &str, protocol: u16) -> Result<super::MachineFrame> {
    if text.contains("backend_id") || text.contains("custody") || text.contains("\\u") {
        let mut raw: Value = serde_json::from_str(text)?;
        for key in ["command", "event"] {
            if let Some(message) = raw.get_mut(key).filter(|v| v.is_object()) {
                ensure!(
                    read_carrier(message, protocol, None)?.is_none(),
                    "explicit account operation requires scope-aware dispatch"
                );
            }
        }
        if let Some(frame) = raw.get_mut("frame") {
            let check = |launch: &mut Value| -> Result<()> {
                if launch.is_object() {
                    ensure!(
                        Scope::take(launch, protocol)?.is_none(),
                        "extended launch requires authenticated scope"
                    );
                }
                Ok(())
            };
            for path in [
                "/session",
                "/launch",
                "/start",
                "/command/session",
                "/worker/launch",
            ] {
                if let Some(launch) = frame.pointer_mut(path) {
                    check(launch)?;
                }
            }
            if let Some(workers) = frame.get_mut("workers").and_then(Value::as_array_mut) {
                for launch in workers
                    .iter_mut()
                    .filter_map(|worker| worker.get_mut("launch"))
                {
                    check(launch)?;
                }
            }
        }
    }
    Ok(serde_json::from_str(text)?)
}

impl Inbound<crate::runtime_wire::StartSession> {
    pub fn launch(
        value: Value,
        protocol: u16,
        evidence: &Scope,
        predecessor: bool,
    ) -> Result<Self> {
        let mut request: Self = Scope::read(value, protocol)?;
        request.legacy.account_scope.clone_from(&request.scope);
        let session = &request.legacy;
        Scope::resolve(
            &session.provider,
            evidence,
            predecessor,
            request.scope.as_ref(),
        )?;
        if evidence.custody == Custody::MachineNative {
            ensure!(
                !session.provider_account_id.is_default()
                    && session.provider_auth_generation.is_some_and(|g| g > 0)
                    && !session.provider_version.is_empty()
                    && !session.provider_generation_digest.is_empty(),
                "native launch lacks account evidence"
            );
        }
        Ok(request)
    }
}

impl Inbound<super::portable_usage::PortableUsageRequest> {
    pub fn usage(value: Value, protocol: u16, evidence: &Scope, predecessor: bool) -> Result<Self> {
        let request: Self = Scope::read(value, protocol)?;
        let usage = &request.legacy;
        Scope::resolve(
            &usage.plugin_id,
            evidence,
            predecessor,
            request.scope.as_ref(),
        )?;
        ensure!(
            evidence.custody == Custody::Portable
                && !usage.account_id.is_default()
                && usage.auth_generation > 0,
            "portable usage requires a verified portable method"
        );
        Ok(request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn legacy_runtime_refuses_nested_launch_scopes() {
        let session =
            json!({"session_id":"s","provider":"claude-code","cwd":"/work","generation":"g"});
        let worker = json!({"session_id":"s","worker_epoch":"e","generation":"g","state":"busy","launch":session});
        for (frame, path) in [
            (
                json!({"type":"core_command","command":{"command":"ensure_session","session":session}}),
                "/command/session",
            ),
            (json!({"type":"snapshot","worker":worker}), "/worker/launch"),
            (
                json!({"type":"welcome","protocol":1,"controller_epoch":1,"workers":[worker,worker]}),
                "/workers/1/launch",
            ),
        ] {
            let mut raw = json!({"type":"runtime","frame":frame});
            legacy_frame(&raw.to_string(), 77).unwrap();
            let launch = raw["frame"].pointer_mut(path).unwrap();
            launch["backend_id"] = json!("claude-code.anthropic");
            assert!(legacy_frame(&raw.to_string(), 77).is_err());
            raw["frame"].pointer_mut(path).unwrap()["custody"] = json!("portable");
            for protocol in [75, 77] {
                assert!(legacy_frame(&raw.to_string(), protocol).is_err());
            }
            if path == "/command/session" {
                raw["frame"]["command"]["command"] = json!("recover_execution_session");
                assert!(
                    legacy_frame(&raw.to_string(), 77)
                        .unwrap_err()
                        .to_string()
                        .contains("extended launch")
                );
            }
        }
    }

    #[test]
    fn every_account_carrier_checks_floor_and_correlation() {
        for (name, values) in [("command", COMMANDS), ("event", EVENTS)] {
            for tag in values {
                let raw = json!({(name):tag,"request_id":"r","backend_id":"codex.openai","custody":"portable"});
                assert!(read_carrier(&mut raw.clone(), 75, None).is_err());
                let mut stripped = raw.clone();
                let scope = read_carrier(&mut stripped, 76, None).unwrap().unwrap();
                assert!(read_carrier(&mut raw.clone(), 76, Some(("r", Some(&scope)))).is_ok());
                assert!(read_carrier(&mut raw.clone(), 76, Some(("other", Some(&scope)))).is_err());
                assert!(
                    read_carrier(&mut stripped.clone(), 76, Some(("r", Some(&scope)))).is_err()
                );
                assert!(
                    read_carrier(&mut stripped, 75, Some(("r", None)))
                        .unwrap()
                        .is_none()
                );
                assert!(stripped.get("backend_id").is_none() && stripped.get("custody").is_none());
            }
        }
    }
}
