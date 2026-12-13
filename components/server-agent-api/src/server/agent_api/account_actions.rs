//! Account actions whose input needs its own shape.
use super::actions::{account_owner, document_operation};
use super::*;
use serde::Deserialize;

fn success(value: Value) -> Value {
    json!({"schema":1,"state":"ok","value":value})
}

/// Cancel any discovered owner login by its account and request.
pub(super) async fn cancel_request(
    state: &Arc<AppState>,
    meta: &SessionMeta,
    args: Value,
) -> Result<Value, ActionError> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Reference {
        account_id: crate::provider_account::ProviderAccountId,
        request_id: String,
    }
    let input: Reference = serde_json::from_value(args).map_err(ActionError::from)?;
    let owner = account_owner(state, meta).await?;
    Ok(success(
        super::super::provider_accounts::login::continue_request(
            &state.accounts,
            &owner,
            &input.account_id,
            &input.request_id,
            true,
        )
        .await?,
    ))
}

async fn promotion_owner(state: &AppState, meta: &SessionMeta) -> Result<String, &'static str> {
    let owner = account_owner(state, meta).await?;
    let user = state
        .store
        .as_ref()
        .ok_or("unavailable")?
        .user_by_id(&owner)
        .await
        .map_err(|_| "unavailable")?
        .ok_or("permission_denied")?;
    if super::super::product_principal(&state.hub, &user).role != crate::admin::AdminRole::Owner {
        return Err("permission_denied");
    }
    Ok(owner)
}

pub(super) async fn login_receipt(
    state: &Arc<AppState>,
    meta: &SessionMeta,
    domain: &str,
    operation: &str,
) -> Result<Value, &'static str> {
    let operation = super::actions::document_operation(&meta.id, operation);
    let value = if domain == "promotions" {
        let owner = promotion_owner(state, meta).await?;
        super::super::provider_accounts::portable::promotion::receipt(
            &state.accounts,
            &owner,
            &operation,
        )
        .await?
    } else {
        let owner = account_owner(state, meta).await?;
        super::super::provider_accounts::login::operation_receipt(
            &state.accounts,
            &owner,
            &operation,
        )
        .await?
    };
    Ok(success(value))
}

pub(super) async fn execute(
    state: &Arc<AppState>,
    meta: &SessionMeta,
    action: &str,
    args: Value,
    operation: &str,
) -> Result<Value, ActionError> {
    match action {
        "accounts.transition_plan"
        | "accounts.revoke"
        | "accounts.login_start"
        | "accounts.promote_native_login" => Err("owner_only_preference".into()),
        "accounts.transition_reconcile" => {
            only_keys(&args, &[]).map_err(ActionError::validation)?;
            let owner = account_owner(state, meta).await?;
            Ok(success(
                super::super::provider_accounts::transitions::reconcile(
                    &state.accounts,
                    &owner,
                    &document_operation(&meta.id, operation),
                )
                .await?,
            ))
        }
        "accounts.reconcile" => {
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Resume {
                account_id: Option<crate::provider_account::ProviderAccountId>,
            }
            let input: Resume = serde_json::from_value(args).map_err(ActionError::from)?;
            let owner = account_owner(state, meta).await?;
            if let Some(account) = input.account_id {
                return Ok(success(
                    super::super::provider_accounts::lifecycle::resume(
                        &state.accounts,
                        &owner,
                        &account,
                    )
                    .await?,
                ));
            }
            Ok(success(
                super::super::provider_accounts::reconcile(
                    &state.accounts,
                    &owner,
                    &document_operation(&meta.id, operation),
                )
                .await?,
            ))
        }
        "accounts.login_cancel_request" => cancel_request(state, meta, args).await,
        "accounts.login_cancel" => {
            only_keys(&args, &[]).map_err(ActionError::validation)?;
            let owner = account_owner(state, meta).await?;
            Ok(success(
                super::super::provider_accounts::login::cancel_operation(
                    &state.accounts,
                    &owner,
                    &document_operation(&meta.id, operation),
                )
                .await?,
            ))
        }
        "accounts.update" => {
            let input: crate::store::provider_accounts::Mutation =
                serde_json::from_value(args).map_err(ActionError::from)?;
            if super::super::provider_accounts::requires_person(&input) {
                return Err("owner_only_preference".into());
            }
            let owner = account_owner(state, meta).await?;
            let value = super::super::provider_accounts::update_value(
                &state.accounts,
                &owner,
                &document_operation(&meta.id, operation),
                &input,
            )
            .await?;
            if value.get("error").is_some() {
                Ok(json!({"state":"error","error":value["error"],"current":value["current"]}))
            } else {
                Ok(success(value))
            }
        }
        _ => Err("unknown_operation".into()),
    }
}

#[tokio::test]
async fn account_action_caller_matrix() {
    use super::super::capability_exposure::test_support::{Fixture, OWNER_ID};
    use crate::store::provider_accounts::{Change, Mutation};
    let fixture = Fixture::new(Arc::new(super::Bridge)).await;
    let state = &fixture.state;
    let meta = fixture.add("parent", "codex", false).await;
    state.hub.set_setting(
        crate::admin::PERMISSIONS_SETTING.into(),
        json!({"default_role":"owner"}),
    );
    let store = state.store.as_ref().unwrap();
    store
        .mutate_provider_accounts(
            OWNER_ID,
            "seed",
            &Mutation {
                expected_revision: 0,
                change: Change::Create {
                    provider_id: "claude-code".into(),
                    label: "Claude".into(),
                },
            },
        )
        .await
        .unwrap();
    let registry = store.provider_accounts(OWNER_ID).await.unwrap();
    let id = &registry.accounts[0].id;
    let call = |action, args| execute(state, &meta, action, args, "test");
    for action in [
        "accounts.revoke",
        "accounts.transition_plan",
        "accounts.login_start",
        "accounts.promote_native_login",
    ] {
        let args = json!({"account_id":id,"machine_id":"hawk","target_login_operation":"login","expected_revision":registry.revision});
        assert_eq!(
            call(action, args).await.map_err(|e| e.code),
            Err("owner_only_preference")
        );
    }
    for change in [
        json!({"type":"create","provider_id":"claude-code","label":"New"}),
        json!({"type":"set_default","provider_id":"claude-code","id":id}),
        json!({"type":"set_enabled","id":id,"enabled":true}),
        json!({"type":"set_browser_enabled","id":id,"enabled":true}),
        json!({"type":"set_agent_initiated_use","id":id,"value":"allow"}),
        json!({"type":"create_browser_share","label":"share"}),
        json!({"type":"rename_browser_share","share_id":"s","label":"new"}),
        json!({"type":"delete_browser_share","share_id":"s"}),
        json!({"type":"set_browser_share","member":{"account_id":id},"share_id":"s"}),
        json!({"type":"set_browser_share","member":{"account_id":id},"share_id":null}),
    ] {
        for revision in [registry.revision, registry.revision - 1] {
            let result = call(
                "accounts.update",
                json!({"expected_revision":revision,"change":change}),
            )
            .await;
            assert_eq!(
                result.map_err(|e| e.code),
                Err("owner_only_preference"),
                "{change}"
            );
        }
    }
    let operation = document_operation(&meta.id, "test");
    assert!(
        store
            .provider_account_receipt(OWNER_ID, &operation)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .provider_login_receipt(OWNER_ID, &operation)
            .await
            .unwrap()
            .is_none()
    );
    for (action, args) in [
        ("accounts.transition_reconcile", json!({})),
        ("accounts.reconcile", json!({})),
        ("accounts.login_cancel", json!({})),
        (
            "accounts.login_cancel_request",
            json!({"account_id":id,"request_id":"request"}),
        ),
    ] {
        assert_ne!(
            call(action, args).await.err().map(|e| e.code),
            Some("owner_only_preference")
        );
    }
    let status =
        super::super::provider_accounts::transitions::status(&state.accounts, OWNER_ID, &operation)
            .await
            .unwrap();
    assert_eq!(status["stage"], "unknown");
    for change in [
        json!({"type":"rename","id":id,"label":"New"}),
        json!({"type":"set_browser_enabled","id":id,"enabled":false}),
        json!({"type":"set_enabled","id":id,"enabled":false}),
    ] {
        let revision = store.provider_accounts(OWNER_ID).await.unwrap().revision;
        let value = execute(
            state,
            &meta,
            "accounts.update",
            json!({"expected_revision":revision,"change":change}),
            change["type"].as_str().unwrap(),
        )
        .await
        .map_err(|e| e.code)
        .unwrap();
        assert_eq!(value["state"], "ok", "{value}");
    }
    let read = super::super::provider_accounts::read_value(&state.accounts, OWNER_ID)
        .await
        .unwrap();
    assert_eq!(read["registry"]["accounts"][0]["label"], "New");
    assert_eq!(read["registry"]["accounts"][0]["enabled"], false);
}
