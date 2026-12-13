use super::*;

pub(super) async fn select_agent(
    state: &AppState,
    meta: &SessionMeta,
    action: &str,
    args: &mut Value,
) -> Result<Option<(crate::server::agents::Binding, bool)>, &'static str> {
    use crate::server::agents;
    if action != "calls.start" {
        return Ok(None);
    }
    let map = args.as_object_mut().ok_or("invalid_argument")?;
    let selector = map.remove("agent");
    let legacy = selector.is_none();
    if map.contains_key("child_session_id") {
        if !legacy || map.contains_key("provider_account_id") {
            return Err("invalid_contract");
        }
        return Ok(None);
    }
    let provider = map
        .get("provider")
        .and_then(Value::as_str)
        .unwrap_or("auto");
    if legacy && provider == "auto" {
        return Ok(None);
    }
    let owner = account_owner(state, meta).await?;
    let b = if let Some(id) = selector {
        if map.contains_key("provider")
            || map.contains_key("preset")
            || map.contains_key("provider_account_id")
        {
            return Err("invalid_argument");
        }
        let overrides = map.remove("overrides").unwrap_or_default();
        agents::resolve(
            state,
            &owner,
            id.as_str().ok_or("invalid_argument")?,
            &overrides,
            false,
        )
        .await?
    } else {
        let account = map.get("provider_account_id").and_then(Value::as_str);
        let preset = map.get("preset").and_then(Value::as_str);
        agents::legacy(state, &owner, provider, account, preset).await?
    };
    agents::agent_initiated_allowed(
        &state.accounts,
        &owner,
        &b.provider,
        &b.account,
        agents::CallerKind::AgentInitiated,
    )
    .await
    .map_err(|refusal| refusal.code)?;
    map.remove("provider_account_id");
    map.insert("provider".into(), json!(b.provider));
    map.insert(
        "preset".into(),
        json!(
            b.preset
                .as_deref()
                .and_then(|p| p.split_once('/').map(|v| v.1))
        ),
    );
    Ok(Some((b, legacy)))
}
