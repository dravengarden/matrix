//! Control adapters for `configuration.*` operations.

use std::sync::Arc;

use serde_json::{Value, json};

use super::{AppState, SessionMeta, arg_str, current_identity, only_keys, web};

/// Reject the entire patch before reserving an operation or opening the writer.
/// Host pins are never Service fields, even when supplied as reset attempts.
pub(super) fn check_service_patch(input: &Value) -> Result<(), &'static str> {
    if input["changes"].as_object().is_some_and(|changes| {
        changes.keys().any(|key| {
            key.starts_with("accounts.native_claude_")
                || key.starts_with("runtime_restrictions.")
                || matches!(
                    key.as_str(),
                    "accounts.antigravity_admitted"
                        | "accounts.antigravity_orchestrator_grants"
                        | "accounts.hold_after_restore"
                        | "accounts.machine_browser"
                        | "browsers.standalone"
                        | "provider_runtime_machines"
                        | "runtime_restrictions"
                        | "auth.pinned_custody_allowed"
                )
        })
    }) {
        return Err("owner_only_preference");
    }
    Ok(())
}

pub(super) async fn dispatch_configuration(
    state: &Arc<AppState>,
    parent: &SessionMeta,
    name: &str,
    input: &Value,
    auth: &web::AuthenticatedProductRequest,
) -> Result<Value, String> {
    if name == "configuration.service" {
        only_keys(input, &[])?;
        return crate::config::editable(crate::config::Scope::Service, &state.service_config_path)
            .map_err(|_| "configuration_unavailable".into());
    }
    if auth.principal.role != crate::admin::AdminRole::Owner {
        return Err("permission_denied".into());
    }
    check_service_patch(input)?;
    only_keys(input, &["expected_revision", "changes"])?;
    let expected = arg_str(input, "expected_revision")?.to_owned();
    let path = state.service_config_path.clone();
    let changes = input["changes"].clone();
    let (effect_state, effect_parent, effect_auth) =
        (Arc::clone(state), parent.clone(), auth.clone());
    let runtime = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        crate::config::patch_checked(
            crate::config::Scope::Service,
            &path,
            &expected,
            &changes,
            || {
                runtime
                    .block_on(current_identity(
                        &effect_state,
                        &effect_parent,
                        &effect_auth,
                    ))
                    .map_err(anyhow::Error::msg)
            },
        )
    })
    .await
    .map_err(|_| "unavailable")?
    .map_err(|error| match error.to_string().as_str() {
        "revision_conflict" => "revision_conflict",
        "permission_denied" => "permission_denied",
        "operator_only_setting" => "operator_only_setting",
        _ => "invalid_configuration",
    })?;
    Ok(
        json!({"status":"committed","activation":"Service watcher reloads live fields; restart fields await restart. Read configuration.read('service') to observe activation."}),
    )
}
