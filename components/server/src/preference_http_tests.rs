//! Use the product cookie middleware, registered preference routes, live
//! Cardea consumer transport, and the normal preference writer.
use crate::server::{
    AppState, Arc, SocketAddr, StatusCode, Store, enforce_product_api, header, middleware,
    preferences::commit_value,
};
use crate::store::preferences::PreferenceChange;
use crate::{
    oidc::passkey_fixture,
    store::{
        ProductUser, ProductUserSession,
        provider_accounts::{Change, Mutation, MutationResult},
    },
};
use base64::Engine as _;
use serde_json::{Value, json};

const OWNER: &str = "dddddddddddddddddddddddddddddddd";
const ORIGIN: &str = "https://cowboy.example";

async fn browser(store: &Store, issuer: &str, token: &str) -> anyhow::Result<()> {
    let now = chrono::Utc::now().timestamp_millis();
    store
        .insert_user_session(&ProductUserSession {
            token_hash: crate::admin::hex_sha256(token.as_bytes()),
            session_id: token.into(),
            user_id: OWNER.into(),
            client_kind: "browser".into(),
            principal_class: "human".into(),
            created_at_ms: now,
            expires_at_ms: now + 600_000,
            last_seen_at_ms: now,
            user_agent: None,
            passkey_verified_at_ms: None,
            primary_authenticated_at_ms: now,
            primary_auth_method: None,
            revoked_at_ms: None,
            revoke_reason: None,
            auth_provider_id: Some("cardea".into()),
            auth_issuer: Some(issuer.into()),
            auth_subject: Some("draven".into()),
            auth_sid: None,
            id_token_ciphertext: None,
        })
        .await
}
async fn references(store: &Store) -> anyhow::Result<Value> {
    let MutationResult::Applied(created) = store
        .mutate_provider_accounts(
            OWNER,
            "create-codex",
            &Mutation {
                expected_revision: store.provider_accounts(OWNER).await?.revision,
                change: Change::Create {
                    provider_id: "codex".into(),
                    label: "Translation".into(),
                },
            },
        )
        .await?
    else {
        anyhow::bail!("account setup failed")
    };
    let enrollment = store.create_machine_enrollment("ovh", "OVH", 60).await?;
    let key = base64::engine::general_purpose::STANDARD.encode([29u8; 32]);
    store
        .consume_machine_enrollment(&enrollment, &format!("ssh-ed25519 {key}"), &key)
        .await?;
    Ok(
        json!({"account_id":created.account_id.as_str(),"machine_id":"ovh","base_url":"https://translation.example"}),
    )
}

async fn send(
    app: &str,
    token: &str,
    path: &str,
    body: Option<&Value>,
    expected: StatusCode,
) -> Value {
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let url = format!("{app}{path}");
    let request = match body {
        Some(value) => client.put(url).json(value),
        None => client.get(url),
    };
    let response = request
        .header(
            header::COOKIE,
            crate::product_auth::session_cookie(token, true, 600),
        )
        .header(header::ORIGIN, ORIGIN)
        .send()
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.bytes().await.unwrap();
    assert_eq!(
        status,
        expected,
        "{path} {}",
        String::from_utf8_lossy(&bytes)
    );
    serde_json::from_slice(&bytes).unwrap()
}

async fn write(app: &str, path: &str, mut input: Value) -> Value {
    let token = "1".repeat(64);
    let refused = send(
        app,
        &token,
        path,
        Some(&input),
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await;
    assert_eq!(refused["error"]["code"], "step_up_required");
    input["step_up"] = json!({"action":"begin"});
    let options = send(
        app,
        &token,
        path,
        Some(&input),
        StatusCode::PRECONDITION_REQUIRED,
    )
    .await;
    let assertion = passkey_fixture::assertion(options["publicKey"]["challenge"].as_str().unwrap());
    input["step_up"] =
        json!({"action":"confirm","challenge":options["challenge"],"assertion":assertion});
    let mut swapped = input.clone();
    swapped["operation"] = "different".into();
    let mut changed = input.clone();
    changed["changes"] = json!({"enabled":false});
    for (browser, request) in [
        (token.clone(), &swapped),
        (token.clone(), &changed),
        ("2".repeat(64), &input),
    ] {
        let refused = send(
            app,
            &browser,
            path,
            Some(request),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
        assert_eq!(refused["error"]["code"], "step_up_required");
    }
    let result = send(app, &token, path, Some(&input), StatusCode::OK).await;
    assert_eq!(result["status"], "committed");
    let replay = send(
        app,
        &token,
        path,
        Some(&input),
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await;
    assert_eq!(replay["error"]["code"], "step_up_required");
    result["preferences"].clone()
}

async fn contract(capture: bool) -> anyhow::Result<()> {
    let data = tempfile::tempdir()?;
    let store = Store::connect("sqlite::memory:", data.path().join("artifacts")).await?;
    store.migrate().await?;
    let mut fixture = crate::session_task_stop_tests::app_state(store.clone(), data.path()).await;
    let state = Arc::get_mut(&mut fixture).unwrap();
    let (provider, server) = passkey_fixture::issuer().await?;
    store
        .insert_user(&ProductUser {
            id: OWNER.into(),
            username: "draven".into(),
            password_algo: "none".into(),
            password_hash: "unavailable".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
            disabled_at_ms: None,
        })
        .await?;
    for token in ["1".repeat(64), "2".repeat(64)] {
        browser(&store, provider.issuer(), &token).await?;
    }
    state.hub.set_setting(
        crate::admin::PERMISSIONS_SETTING.into(),
        json!({"default_role":"owner"}),
    );
    state.public_origins = Arc::new(vec![ORIGIN.into()]);
    state.product_auth_enabled = true;
    state.product_authentication = Arc::new(
        crate::auth_plugins::ProductAuthentication::test_default(Some(Arc::new(provider))),
    );
    let changes = references(&store).await?;
    if capture {
        store
            .start_capture(
                cowboy::portolan::mirror::validate_projection,
                crate::server::agent_tools::previous_group,
                Some(OWNER),
                false,
            )
            .await?;
    }
    if capture {
        reject_unresolved_blueprint(state).await?;
    }
    let state = fixture;
    let router = matrix_server_routes::preference_routes()
        .layer(middleware::from_fn_with_state(
            state.clone(),
            enforce_product_api,
        ))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let app = format!("http://{}", listener.local_addr()?);
    let api = tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    let path = "/api/preferences/doc_translation";
    let read = send(&app, &"1".repeat(64), path, None, StatusCode::OK).await;
    let dataset = &read["dataset"]["dataset_id"];
    let saved=write(&app,path,json!({"operation":"card-only","dataset":dataset,"scope":"doc_translation","expected_revision":0,"changes":changes})).await;
    for key in ["machine_id", "account_id", "base_url"] {
        assert_eq!(saved["values"][key], changes[key]);
    }
    let trash=write(&app,"/api/preferences",json!({"operation":"reduce","dataset":dataset,"scope":"trash","expected_revision":0,"changes":{"retention_days":1}})).await;
    assert_eq!(trash["values"]["retention_days"], 1);
    for (scope, changes) in [
        ("skills", json!({"review":null})),
        ("context_rollover", json!({"min_context_tokens":8000})),
    ] {
        let prefs=write(&app,"/api/preferences",json!({"operation":scope,"dataset":dataset,"scope":scope,"expected_revision":0,"changes":changes})).await;
        assert_eq!(prefs["revision"], 1);
    }
    let history = store.portolan_history().await?;
    assert_eq!(history.len(), if capture { 4 } else { 0 });
    for row in history {
        assert!(row.privileged);
        for key in [
            "machine_id",
            "account_id",
            "base_url",
            "translation.example",
        ] {
            assert!(!row.projection.contains(key));
        }
    }
    api.abort();
    assert!(api.await.unwrap_err().is_cancelled());
    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());
    Ok(())
}
#[tokio::test]
async fn preferences_http_cardea_without_capture() -> anyhow::Result<()> {
    contract(false).await
}
#[tokio::test]
async fn preferences_http_cardea_with_capture() -> anyhow::Result<()> {
    contract(true).await
}

/// Exercise the second check at writer admission independently of the planner.
/// Present a verified passkey and a syntactically valid, but unadmitted model.
async fn reject_unresolved_blueprint(state: &AppState) -> anyhow::Result<()> {
    use crate::store::portolan::{
        BlueprintCommit, Confirmation,
        authorization::{Purpose, Request, authorized},
    };
    let provider = state.product_authentication.provider("cardea").unwrap();
    let crate::oidc::CardeaPasskeyOptionsOutcome::Ready {
        public_key,
        cookie_token,
        ..
    } = state
        .oidc_transactions
        .begin_cardea_passkey(provider, "127.0.0.1".parse()?)
        .await?
    else {
        anyhow::bail!("challenge not issued")
    };
    let assertion = passkey_fixture::assertion(public_key["challenge"].as_str().unwrap());
    let identity = state
        .oidc_transactions
        .complete_cardea_passkey(provider, &cookie_token, &assertion)
        .await?;
    let store = state.store.as_ref().unwrap();
    let session = store
        .user_session_by_token_hash(&crate::admin::hex_sha256("1".repeat(64).as_bytes()))
        .await?
        .unwrap();
    assert_eq!(session.auth_subject.as_ref(), Some(&identity.subject));
    assert_eq!(session.auth_issuer.as_ref(), Some(&identity.issuer));
    let change = PreferenceChange {
        scope: "doc_translation".into(),
        expected_revision: 0,
        changes: json!({"model":"other-model"}),
    };
    let digest = crate::admin::hex_sha256(&serde_json::to_vec(&change)?);
    let expires_ms = chrono::Utc::now().timestamp_millis() + 30_000;
    let hub = state.hub.clone();
    let permissions = hub.observe_product_permissions("draven").unwrap();
    let request = Request {
        purpose: Purpose::Blueprint,
        session: session.clone(),
        digest: digest.clone(),
        proof: Some(crate::admin::hex_sha256(cookie_token.as_bytes())),
        proof_expires_ms: Some(expires_ms),
        registry_revision: None,
        current: Box::new(move || permissions.current(&hub, "draven")),
    };
    let commit = BlueprintCommit {
        base: 0,
        digest: &digest,
        confirmation: Some(Confirmation {
            owner: OWNER,
            digest: &digest,
            session: &session,
            expires_ms,
        }),
    };
    assert_eq!(
        authorized(
            request,
            commit_value(
                state,
                OWNER,
                "unresolved-model",
                &change,
                None,
                Some(commit)
            )
        )
        .await,
        Err("unresolved_preference_authority")
    );
    assert!(
        store
            .preference_receipt(OWNER, "unresolved-model")
            .await?
            .is_none()
    );
    Ok(())
}
