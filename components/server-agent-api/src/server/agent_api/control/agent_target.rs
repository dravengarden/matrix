//! Normalize before checking placement, delegation policy or Tools inheritance.
use super::*;
use crate::session_folders::defaults::DefaultKey;

/// The safe, typed refusal: its code and the Account label, never a credential.
fn denied(refusal: web::agents::Refusal) -> ActionError {
    ActionError::with_detail(refusal.code, refusal.message())
}

/// Everything reaching this module is agent-initiated: refuse a `deny`
/// Account before any session, worker or credential exists.
async fn gate(
    state: &AppState,
    owner: &str,
    binding: &web::agents::Binding,
) -> Result<(), ActionError> {
    web::agents::agent_initiated_allowed(
        &state.accounts,
        owner,
        &binding.provider,
        &binding.account,
        web::agents::CallerKind::AgentInitiated,
    )
    .await
    .map_err(denied)
}

pub(super) async fn select(
    state: &AppState,
    parent: &SessionMeta,
    principal: &crate::product_auth::ProductPrincipal,
    name: &str,
    input: &mut Value,
) -> Result<Option<(web::agents::Binding, bool, Value)>, ActionError> {
    let owner = principal.user_id.as_str();
    let delegate = name == "sessions.delegate";
    if !delegate && name != "sessions.create" {
        let target = match name {
            "sessions.context_set" => input.pointer_mut("/body/next_agent"),
            "sessions.duplicate" | "sessions.fork" => input.get_mut("body"),
            _ => None,
        };
        if let Some(target) = target
            && let Some(id) = target.get("agent_id").and_then(Value::as_str)
        {
            let binding = web::agents::resolve_pinned(
                state,
                owner,
                id,
                target["agent_revision"].as_i64(),
                &target["overrides"],
                false,
            )
            .await?;
            gate(state, owner, &binding).await?;
            let overrides = target["overrides"].clone();
            project(target, &binding, &overrides, name != "sessions.duplicate")?;
        }
        return Ok(None);
    }
    if !delegate && input.get("body").is_none() && input.get("agent").is_some() {
        *input = json!({"body":input.take()});
    }
    let body = if delegate { input } else { &mut input["body"] };
    let fields = body.as_object_mut().ok_or("invalid_argument")?;
    // Leave explicit folder placement to the creation handler. A remote
    // caller must still satisfy placement_stays_on before dispatch.
    if !delegate
        && !fields.contains_key("machine_id")
        && let Ok(defaults) = web::folder_defaults::resolve(
            state,
            principal,
            fields.get("folder_id").and_then(Value::as_str),
        )
        && web::folder_defaults::value(&defaults, DefaultKey::Machine).is_none()
    {
        let machine = execution_machine(parent).ok_or("machine_scope_denied")?;
        fields.insert("machine_id".into(), json!(machine));
        if !state.colocated_machines.contains(&machine) {
            fields
                .entry("runtime_machine_id")
                .or_insert_with(|| json!(parent.machine_id));
        }
        if !fields.contains_key("folder_id")
            && !fields.contains_key("cwd")
            && let Some(workspace) = delegate::execution_workspace(parent)
        {
            fields.insert("cwd".into(), json!(workspace));
        }
    }
    let selector = fields.remove("agent").or_else(|| fields.remove("agent_id"));
    let overrides = fields.remove("overrides").unwrap_or_default();
    let legacy = selector.is_none();
    let binding = if let Some(id) = selector {
        if fields.contains_key("provider")
            || fields.contains_key("provider_account_id")
            || fields.contains_key("preset")
        {
            return Err("invalid_argument".into());
        }
        let id = id.as_str().ok_or("invalid_argument")?;
        if id.starts_with('@') {
            web::agents::routes::select(state, parent, owner, id, &overrides, &json!(fields))
                .await?
        } else {
            web::agents::resolve_pinned(
                state,
                owner,
                id,
                fields.get("agent_revision").and_then(Value::as_i64),
                &overrides,
                false,
            )
            .await?
        }
    } else {
        if !overrides.is_null() {
            return Err("invalid_argument".into());
        }
        let preset = fields.get("preset").and_then(Value::as_str);
        let provider = fields
            .get("provider")
            .and_then(Value::as_str)
            .or_else(|| preset.and_then(|p| p.split_once('/').map(|v| v.0)));
        let Some(provider) = provider else {
            return Ok(None);
        };
        let account = fields.get("provider_account_id").and_then(Value::as_str);
        web::agents::named_preset(state, owner, provider, account, preset).await?
    };
    gate(state, owner, &binding).await?;
    if delegate {
        if let Some(route) = &binding.route {
            fields.insert("role".into(), route["role"].clone());
        }
        fields.remove("provider_account_id");
        fields.remove("provider");
        fields.insert(
            "preset".into(),
            json!(binding.preset.as_deref().ok_or("invalid_preset")?),
        );
    }
    Ok(Some((binding, legacy, overrides)))
}

pub(super) fn project(
    body: &mut Value,
    b: &web::agents::Binding,
    overrides: &Value,
    runtime: bool,
) -> Result<(), ActionError> {
    if body
        .get("agent_revision")
        .is_some_and(|r| !r.is_null() && (b.alias.is_some() || r != b.revision))
    {
        return Err("agent_conflict".into());
    }
    body["provider"] = json!(b.provider);
    body["provider_account_id"] = json!(b.account);
    body["preset"] = json!(b.preset);
    if let Some(alias) = &b.alias {
        body["agent_id"] = json!(alias);
        body.as_object_mut()
            .ok_or("invalid_argument")?
            .remove("agent_revision");
    } else {
        body["agent_id"] = json!(b.id);
        body["agent_revision"] = json!(b.revision);
    }
    body["overrides"] = overrides.clone();
    if runtime && let Some(pin) = &b.pin {
        if !body["runtime_machine_id"].is_null() && body["runtime_machine_id"] != *pin {
            return Err("runtime_policy".into());
        }
        body["runtime_machine_id"] = json!(pin);
    }
    Ok(())
}

// Keep legacy validation, workspace and quota refusals ahead of the lookup.
// A successful admission still requires exactly one matching immutable target.
pub(super) async fn legacy_delegation(
    state: &AppState,
    owner: &str,
    input: &mut Value,
) -> Result<web::agents::Binding, Value> {
    let body = &mut input["body"];
    let refused = |code: &str| json!({"status":"rejected","error":code});
    let provider = body["provider"]
        .as_str()
        .ok_or_else(|| refused("invalid_preset"))?;
    let binding = web::agents::named_preset(
        state,
        owner,
        provider,
        body["provider_account_id"].as_str(),
        body["preset"].as_str(),
    )
    .await
    .map_err(refused)?;
    gate(state, owner, &binding).await.map_err(|error| {
        let mut refusal = refused(error.code);
        refusal["message"] = json!(String::from(error));
        refusal
    })?;
    project(body, &binding, &Value::Null, true).map_err(|error| refused(error.code))?;
    Ok(binding)
}

#[cfg(test)]
mod tests {
    use super::*;
    use web::capability_exposure::test_support::{Fixture, OWNER_ID};

    #[tokio::test]
    async fn delegation_preserves_the_archived_preset_after_restart() {
        let fixture = Fixture::new(Arc::new(super::super::super::Bridge)).await;
        let state = &fixture.state;
        let (account, alias, preset) = web::agents::tests_support::legacy_variant(state)
            .await
            .unwrap();
        let parent = fixture.add("caller", "claude-code", false).await;
        let user = identity(state, &parent, true).await.unwrap().principal;
        let full = format!("codex/{}", preset.id);
        for _ in 0..2 {
            web::agents::startup(state).await;
            let mut body =
                json!({"body":{"provider":"codex","provider_account_id":account,"preset":full}});
            let b = legacy_delegation(state, OWNER_ID, &mut body).await.unwrap();
            assert_eq!(b.alias.as_ref(), Some(&alias));
            assert_ne!(b.id, alias);
            assert_eq!(body["body"]["preset"], full);
            assert_eq!(body["body"]["agent_id"], alias);
            assert!(body["body"].get("agent_revision").is_none());
            let mut args = json!({"agent":"old-model"});
            let (named, _, _) = select(state, &parent, &user, "sessions.delegate", &mut args)
                .await
                .map_err(|e| e.code)
                .unwrap()
                .unwrap();
            assert_eq!(named.id, b.id);
            assert_eq!(named.alias, b.alias);
            assert_eq!(args["preset"], full);
            let mut receipt = json!({"status":"accepted"});
            super::super::apply::annotate(&mut receipt, Some(b), true);
            assert_eq!(
                receipt["alias_warning"],
                json!({"alias":alias,"canonical_id":named.id})
            );
            assert!(receipt["deprecation"].is_string());
        }
    }

    #[tokio::test]
    async fn delegation_and_calls_accept_a_signed_preset_no_agent_used_yet() {
        let fixture = Fixture::new(Arc::new(super::super::super::Bridge)).await;
        let state = &fixture.state;
        let (account, _, _) = web::agents::tests_support::legacy_variant(state)
            .await
            .unwrap();
        let mut body = json!({"body":{"provider":"codex","provider_account_id":account,
            "preset":"codex/astra-6-3-max"}});
        let made = legacy_delegation(state, OWNER_ID, &mut body).await.unwrap();
        assert_eq!(body["body"]["preset"], "codex/astra-6-3-max");
        assert_eq!(body["body"]["agent_id"], made.id);
        // Session creation re-resolves the Agent by ID, also after a restart.
        let again = web::agents::resolve(state, OWNER_ID, &made.id, &Value::Null, false)
            .await
            .unwrap();
        assert_eq!(again.preset, made.preset);
    }

    #[tokio::test]
    async fn mcp_refusals_carry_the_typed_code_and_the_safe_account_label() {
        let fixture = Fixture::new(Arc::new(super::super::super::Bridge)).await;
        let state = &fixture.state;
        let account = web::agents::tests_support::deny_account(state).await;
        let binding = web::agents::Binding {
            pair: None,
            route: None,
            alias: None,
            id: "agent".into(),
            revision: 1,
            provider: "codex".into(),
            account,
            preset: None,
            pin: None,
        };
        let error = gate(state, OWNER_ID, &binding).await.unwrap_err();
        assert_eq!(error.code, "agent_initiated_use_denied");
        let text = String::from(error);
        assert!(
            text.contains("OpenAI API") && !text.contains("key-v1"),
            "{text}"
        );
    }
}
