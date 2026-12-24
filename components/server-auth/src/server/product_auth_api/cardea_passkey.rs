//! Cardea consumer Passkey sign-in: challenge options and assertion verify.

use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CardeaPasskeyVerifyRequest {
    response: serde_json::Value,
}

pub fn router() -> Router<ProductAuthState> {
    Router::new()
        .route(
            "/api/auth/oidc/passkey/options",
            post(api_auth_oidc_passkey_options),
        )
        .route(
            "/api/auth/oidc/passkey/verify",
            post(api_auth_oidc_passkey_verify),
        )
        .route(
            "/api/auth/providers/{provider_id}/passkey/options",
            post(api_auth_oidc_passkey_options),
        )
        .route(
            "/api/auth/providers/{provider_id}/passkey/verify",
            post(api_auth_oidc_passkey_verify),
        )
}

fn json_with_cookies(status: StatusCode, body: serde_json::Value, cookies: &[&str]) -> Response {
    let mut response = (status, Json(body)).into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        header::HeaderValue::from_static("nosniff"),
    );
    for cookie in cookies {
        if let Ok(value) = cookie.parse() {
            response.headers_mut().append(header::SET_COOKIE, value);
        }
    }
    response
}

pub async fn api_auth_oidc_passkey_options(
    State(state): State<ProductAuthState>,
    peer: ConnectInfo<SocketAddr>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    if !state.product_auth_enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    let provider_id = authentication_provider_id(uri.path(), "passkey/options").unwrap_or("cardea");
    let Some(provider) = state
        .product_authentication
        .provider(provider_id)
        .map(AsRef::as_ref)
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let peer = peer_addr(peer);
    if let Some(rejected) = reject_bad_origin(&headers, peer, &state.public_origins) {
        return rejected;
    }
    let provider =
        super::oidc::provider_for_request(provider, &state.public_origins, peer, &headers);
    let provider = provider.as_ref();
    if provider.admin_account().is_some()
        && let Some(rejected) = reject_insecure_admin(&headers, peer)
    {
        return rejected;
    }
    match instance_needs_setup(&state).await {
        Ok(false) => {}
        Ok(true) => {
            return json_with_cookies(
                StatusCode::CONFLICT,
                serde_json::json!({ "error": "setup_required" }),
                &[],
            );
        }
        Err(error) => return product_session_policy_unavailable(error),
    }
    let Some(store) = durable_store(&state.store) else {
        return missing_store();
    };
    match store.user_by_username(provider.account()).await {
        Ok(Some(user)) if user.disabled_at_ms.is_none() => {}
        Ok(_) => return StatusCode::UNAUTHORIZED.into_response(),
        Err(error) => {
            tracing::error!(%error, "oidc_passkey_account_lookup");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    }
    if !provider.cardea_consumer_passkey_available() {
        return json_with_cookies(
            StatusCode::CONFLICT,
            serde_json::json!({ "error": "passkey_unavailable" }),
            &[],
        );
    }
    let source_ip = crate::product_auth::client_ip(&headers, peer);
    let rate_key = format!("oidc:{provider_id}:passkey-options");
    apply_rate_limit(&state, &rate_key, &source_ip.to_string()).await;
    let secure = crate::product_auth::request_is_https(&headers);
    match state
        .oidc_transactions
        .begin_cardea_passkey(provider, source_ip)
        .await
    {
        Ok(crate::oidc::CardeaPasskeyOptionsOutcome::Ready {
            public_key,
            expires_in,
            cookie_token,
        }) => {
            state.rate_limits.reset(&rate_key, &source_ip.to_string());
            let set_cookie =
                crate::oidc::passkey_transaction_cookie(&cookie_token, secure, expires_in);
            json_with_cookies(
                StatusCode::OK,
                serde_json::json!({
                    "publicKey": public_key,
                    "expires_in": expires_in,
                }),
                &[&set_cookie],
            )
        }
        Ok(crate::oidc::CardeaPasskeyOptionsOutcome::Unavailable) => json_with_cookies(
            StatusCode::CONFLICT,
            serde_json::json!({ "error": "passkey_unavailable" }),
            &[],
        ),
        Err(error) => {
            tracing::info!(%error, provider_id, "oidc_passkey_options_failed");
            json_with_cookies(
                StatusCode::SERVICE_UNAVAILABLE,
                serde_json::json!({ "error": "cardea_unavailable" }),
                &[],
            )
        }
    }
}

pub async fn api_auth_oidc_passkey_verify(
    State(state): State<ProductAuthState>,
    peer: ConnectInfo<SocketAddr>,
    uri: Uri,
    headers: HeaderMap,
    Json(request): Json<CardeaPasskeyVerifyRequest>,
) -> Response {
    let secure = crate::product_auth::request_is_https(&headers);
    let clear_cookie = crate::oidc::clear_passkey_transaction_cookie(secure);
    if !state.product_auth_enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    let provider_id = authentication_provider_id(uri.path(), "passkey/verify").unwrap_or("cardea");
    let Some(provider) = state
        .product_authentication
        .provider(provider_id)
        .map(AsRef::as_ref)
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let peer = peer_addr(peer);
    if let Some(rejected) = reject_bad_origin(&headers, peer, &state.public_origins) {
        return rejected;
    }
    let provider =
        super::oidc::provider_for_request(provider, &state.public_origins, peer, &headers);
    let provider = provider.as_ref();
    if provider.admin_account().is_some()
        && let Some(rejected) = reject_insecure_admin(&headers, peer)
    {
        return rejected;
    }
    match instance_needs_setup(&state).await {
        Ok(false) => {}
        Ok(true) => {
            return json_with_cookies(
                StatusCode::CONFLICT,
                serde_json::json!({ "error": "setup_required" }),
                &[&clear_cookie],
            );
        }
        Err(error) => return product_session_policy_unavailable(error),
    }
    let Some(store) = durable_store(&state.store).cloned() else {
        return missing_store();
    };
    let source_ip = crate::product_auth::client_ip(&headers, peer).to_string();
    let rate_key = format!("oidc:{provider_id}:passkey-verify");
    apply_rate_limit(&state, &rate_key, &source_ip).await;

    let cookie_header = headers.get(header::COOKIE).and_then(|v| v.to_str().ok());
    let Ok(Some(cookie_token)) = crate::oidc::extract_passkey_cookie(cookie_header, secure) else {
        state.rate_limits.record_failure(&rate_key, &source_ip);
        return json_with_cookies(
            StatusCode::UNAUTHORIZED,
            serde_json::json!({ "error": "invalid_passkey_state" }),
            &[&clear_cookie],
        );
    };
    let identity = match state
        .oidc_transactions
        .complete_cardea_passkey(provider, &cookie_token, &request.response)
        .await
    {
        Ok(identity) => identity,
        Err(error) => {
            state.rate_limits.record_failure(&rate_key, &source_ip);
            tracing::info!(%error, provider_id, "oidc_passkey_verify_rejected");
            return json_with_cookies(
                StatusCode::UNAUTHORIZED,
                serde_json::json!({ "error": "passkey_rejected" }),
                &[&clear_cookie],
            );
        }
    };
    let user = match store.user_by_username(provider.account()).await {
        Ok(Some(user)) if user.disabled_at_ms.is_none() => user,
        Ok(_) => {
            state.rate_limits.record_failure(&rate_key, &source_ip);
            return json_with_cookies(
                StatusCode::UNAUTHORIZED,
                serde_json::json!({ "error": "account_unavailable" }),
                &[&clear_cookie],
            );
        }
        Err(error) => {
            tracing::error!(%error, "oidc_passkey_account_lookup");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let _admission_guard = state.oidc_native_handoffs.admission_guard().await;
    if !oidc_admin_account_available(&state, provider) {
        return json_with_cookies(
            StatusCode::SERVICE_UNAVAILABLE,
            serde_json::json!({ "error": "admin_session_unavailable" }),
            &[&clear_cookie],
        );
    }
    let mut response = issue_product_session(
        &state,
        &store,
        &user,
        &headers,
        provider_id,
        Some(&identity),
    )
    .await;
    if let Ok(value) = clear_cookie.parse() {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
    if !response.status().is_success() {
        return response;
    }
    let admin_cookie = match oidc_admin_session_cookie(&state, provider, &headers) {
        Ok(cookie) => cookie,
        Err(error) => {
            tracing::error!(%error, "oidc_passkey_admin_session_issue");
            return json_with_cookies(
                StatusCode::SERVICE_UNAVAILABLE,
                serde_json::json!({ "error": "admin_session_unavailable" }),
                &[&clear_cookie],
            );
        }
    };
    if let Some(cookie) = admin_cookie
        && let Ok(value) = cookie.parse()
    {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
    state.rate_limits.reset(&rate_key, &source_ip);
    tracing::info!(
        provider_id,
        username = user.username,
        issuer = identity.issuer,
        subject = identity.subject,
        ok = true,
        "product_oidc_passkey_login"
    );
    response
}
