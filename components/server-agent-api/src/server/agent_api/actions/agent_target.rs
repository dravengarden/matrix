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
        let id = id.as_str().ok_or("invalid_argument")?;
        if id.starts_with('@') {
            let b =
                agents::routes::select(state, meta, &owner, id, &overrides, &json!(map)).await?;
            let role = b.route.as_ref().ok_or("invalid_route")?["role"].clone();
            if map.get("role").is_some_and(|v| v != &role) {
                return Err("invalid_route");
            }
            let purpose = if role == "reviewer" {
                "review"
            } else {
                "analysis"
            };
            if map.get("purpose").is_some_and(|v| v != purpose) {
                return Err("invalid_route");
            }
            map.insert("purpose".into(), json!(purpose));
            map.insert("role".into(), role);
            b
        } else {
            agents::resolve(state, &owner, id, &overrides, false).await?
        }
    } else {
        let account = map.get("provider_account_id").and_then(Value::as_str);
        let preset = map.get("preset").and_then(Value::as_str);
        agents::named_preset(state, &owner, provider, account, preset).await?
    };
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

#[tokio::test]
async fn calls_start_preserves_the_archived_preset_after_restart() {
    use crate::server::{agents, capability_exposure::test_support::Fixture};
    let fixture = Fixture::new(Arc::new(super::super::Bridge)).await;
    let state = &fixture.state;
    let (account, alias, preset) = agents::tests_support::legacy_variant(state).await.unwrap();
    let parent = fixture.add("caller", "claude-code", false).await;
    use crate::admin::{AdminRole, PERMISSIONS_SETTING, PermissionPolicy};
    assert!(matches!(
        select_agent(
            state,
            &parent,
            "calls.start",
            &mut json!({"agent":"old-model"})
        )
        .await,
        Err("permission_denied")
    ));
    let mut policy = PermissionPolicy::default();
    policy.upsert_grant("owner", AdminRole::Operator);
    state
        .hub
        .set_setting(PERMISSIONS_SETTING.into(), json!(policy));
    for _ in 0..2 {
        agents::startup(state).await;
        for mut args in [
            json!({"provider":"codex","provider_account_id":account,"preset":preset.id}),
            json!({"agent":alias}),
            json!({"agent":"old-model"}),
        ] {
            let (b, _) = select_agent(state, &parent, "calls.start", &mut args)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(b.alias.as_ref(), Some(&alias));
            assert_ne!(b.id, alias);
            assert_eq!(b.account.as_str(), account);
            assert_eq!(args["preset"], preset.id);
        }
    }
}
