//! configuration.service_set: the everyday file of the Service, with the
//! rights of the old Matrix. The limits in it are the brake of the owner: a
//! session reads them and changes none, in no direction. The running Service
//! takes a valid change by itself.
use super::{
    Operation, Part, Write,
    errors::{Error, argument, only_keys, text},
    page,
    sessions::wrong,
    wide::everywhere,
};
use serde_json::{Value, json};
use service_core::host::mcp::reads::configuration;

pub(super) const PART: Part = Part {
    open: |door| door.root.acts_on_sessions(),
    operations: &[Operation {
        name: "configuration.service_set",
        write: true,
        input: "{expected_revision:string,changes:Record<string,unknown|null>}; owner role; expected_revision from configuration.service; dotted keys from configuration.schema('service'), only plugins.auto_update_idle_*; null restores default; they apply within seconds. The limits (accounts.max_*, calls.max_*) and sessions.hibernate_after can be read, but only a person changes them, in config/matrix-service.toml on the host of the Service (owner_only_preference). Account admission, native Claude switches and browser gates require a person (owner_only_preference); capability selectors and legacy delegation.* are operator-owned",
    }],
    answer: |write| Box::pin(async move { change(&write).await.unwrap_or_else(|refusal| refusal) }),
};

/// What only a person decides, also as an attempt to reset it.
fn person_only(key: &str) -> bool {
    key.starts_with("accounts.native_claude_")
        || key.starts_with("runtime_restrictions.")
        || matches!(
            key,
            "accounts.antigravity_admitted"
                | "accounts.antigravity_orchestrator_grants"
                | "accounts.hold_after_restore"
                | "accounts.machine_browser"
                | "browsers.standalone"
                | "provider_runtime_machines"
                | "runtime_restrictions"
                | "auth.pinned_custody_allowed"
        )
}

/// A setting that is read here and that only a person changes. Nothing is
/// stored under the number of such an attempt.
fn limited(changes: &Value) -> Option<Error> {
    let mut keys = changes.as_object()?.keys();
    let key =
        keys.find(|key| configuration::reads_setting(key) && !configuration::takes_setting(key))?;
    Some(Error {
        code: "owner_only_preference".into(),
        detail: Some(format!(
            "{key} is changed by a person only, in config/matrix-service.toml on the host of the Service. Nothing was changed"
        )),
    })
}

/// The refusal of the whole change because of one of its keys.
fn closed(changes: &Value) -> Option<&'static str> {
    let keys = || changes.as_object().into_iter().flat_map(|all| all.keys());
    if keys().any(|key| person_only(key)) {
        return Some("owner_only_preference");
    }
    keys()
        .any(|key| key.starts_with("capabilities.") || key.starts_with("delegation."))
        .then_some("tools_widening_denied")
}

async fn change(write: &Write) -> Result<Value, Value> {
    let input = &write.input;
    if let Some(code) = closed(&input["changes"]) {
        return Err(write.refused(code.into()));
    }
    if let Some(error) = limited(&input["changes"]) {
        return Err(write.refused(error));
    }
    everywhere(write)?;
    page::owner(&write.door).map_err(|error| write.refused(error))?;
    only_keys(input, &["expected_revision", "changes"]).map_err(|error| wrong(write, error))?;
    let expected = text(input, "expected_revision")
        .map_err(|error| wrong(write, error))?
        .to_owned();
    let changes = input["changes"].clone();
    let unread = changes
        .as_object()
        .and_then(|all| all.keys().find(|key| !configuration::reads_setting(key)));
    if let Some(key) = unread {
        let key: String = key.chars().take(80).collect();
        return Err(wrong(
            write,
            argument(format!("{key} is not a setting of this Service")),
        ));
    }
    let mut order = write.order(json!({}));
    order.plain = true;
    let door = write.door.clone();
    let root = door.root.clone();
    if let Err(error) = root.begin(&order) {
        return Ok(write.settled(Some(error)));
    }
    // It may wait for the lock of another writer of the file.
    let done = tokio::task::spawn_blocking(move || {
        let sources = door.sources.clone();
        sources.change_service_file(&expected, &changes, || {
            let caller = &door.binding.launch.session_id;
            let may = page::owner(&door).is_ok()
                && door.root.controls(caller).unwrap_or(false)
                && door.root.reaches_all(caller).unwrap_or(false);
            anyhow::ensure!(may, "permission_denied");
            Ok(())
        })
    })
    .await;
    let receipt = &mut order.receipt;
    match done {
        Ok(Ok(())) => {
            receipt["status"] = json!("accepted");
            receipt["completion"] = json!("observe domain state");
            receipt["result"] = json!({"status":"committed","activation":"The Service reloads live fields by itself. Read configuration.read('service') to observe activation."});
        }
        Ok(Err(error)) => {
            let text = error.to_string();
            let code = [
                "revision_conflict",
                "permission_denied",
                "operator_only_setting",
            ]
            .into_iter()
            .find(|code| *code == text)
            .unwrap_or("invalid_configuration");
            receipt["status"] = json!("rejected");
            receipt["error"] = json!(code);
            receipt["message"] = json!(super::errors::hint(code));
        }
        Err(_) => {
            receipt["status"] = json!("unknown");
            receipt["outcome"] = json!("unknown");
        }
    }
    Ok(write.settled(root.conclude(&order).err()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_person_decides_closes_the_whole_change() {
        for (key, code) in [
            ("accounts.native_claude_enabled", "owner_only_preference"),
            ("accounts.hold_after_restore", "owner_only_preference"),
            ("runtime_restrictions", "owner_only_preference"),
            ("capabilities.commands", "tools_widening_denied"),
            ("delegation.enabled", "tools_widening_denied"),
        ] {
            let changes = json!({"calls.max_per_hour":4,key:null});
            assert_eq!(closed(&changes), Some(code), "{key}");
        }
        assert_eq!(closed(&json!({"calls.max_per_hour":4})), None);
        assert_eq!(closed(&Value::Null), None);
    }

    #[test]
    fn no_limit_of_the_owner_is_changed_here() {
        let mut open = 0;
        for field in matrix_config::Scope::Service.fields() {
            if !configuration::reads_setting(field.key) {
                continue;
            }
            for value in [json!(1), json!(4096), Value::Null] {
                let changes = json!({"plugins.auto_update_idle_limit":1,(field.key):value});
                let error = limited(&changes);
                assert_eq!(
                    error.is_none(),
                    field.key.starts_with("plugins."),
                    "{}",
                    field.key
                );
                if let Some(error) = error {
                    assert_eq!(error.code, "owner_only_preference");
                    assert!(error.detail.is_some_and(|d| d.contains(field.key)));
                }
            }
            open += usize::from(configuration::takes_setting(field.key));
        }
        assert_eq!(open, 3);
    }

    /// No setting of the Service that this operation takes is one of them.
    #[test]
    fn every_setting_taken_here_is_an_everyday_one() {
        for field in matrix_config::Scope::Service.fields() {
            if configuration::reads_setting(field.key) {
                assert_eq!(closed(&json!({(field.key):1})), None, "{}", field.key);
            }
        }
    }
}
