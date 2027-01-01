//! OIDC browser and native sign-in: start, callback, native handoff exchange,
//! events, polling and completion.

use super::*;

/// Both public HTTPS hosts may serve the same Controller during transition.
/// Consult only a trusted local proxy and the configured public allow-list;
/// the browser-supplied Origin/Referer and callback query cannot choose the
/// IdP redirect. Each transaction retains the exact selected redirect URI.
pub(super) fn provider_for_request<'a>(
    provider: &'a crate::oidc::OidcProvider,
    public_origins: &[String],
    peer: SocketAddr,
    headers: &HeaderMap,
) -> std::borrow::Cow<'a, crate::oidc::OidcProvider> {
    if !peer.ip().is_loopback() || !crate::product_auth::request_is_https(headers) {
        return std::borrow::Cow::Borrowed(provider);
    }
    let host = headers
        .get("x-forwarded-host")
        .or_else(|| headers.get(header::HOST))
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next())
        .map(str::trim);
    if let Some(host) = host
        && let Some(origin) = url::Url::parse(&format!("https://{host}"))
            .ok()
            .filter(|url| {
                url.username().is_empty()
                    && url.password().is_none()
                    && url.path() == "/"
                    && url.query().is_none()
                    && url.fragment().is_none()
            })
            .map(|url| url.origin().ascii_serialization())
        && public_origins.contains(&origin)
    {
        return provider.for_public_origin(&origin);
    }
    std::borrow::Cow::Borrowed(provider)
}

fn registered_route(
    provider: &crate::oidc::OidcProvider,
    origins: &[String],
    peer: SocketAddr,
    headers: &HeaderMap,
    uri: &Uri,
    route: &str,
) -> bool {
    let Some(profile) = provider.v4() else {
        return true;
    };
    let name = if headers.contains_key("x-forwarded-host") {
        "x-forwarded-host"
    } else {
        "host"
    };
    let mut values = headers.get_all(name).iter();
    let Some(host) = values.next().and_then(|h| h.to_str().ok()) else {
        return false;
    };
    let origin = format!("https://{host}");
    peer.ip().is_loopback()
        && crate::product_auth::request_is_https(headers)
        && values.next().is_none()
        && origins.contains(&origin)
        && profile.callback() == format!("{origin}/api/auth/providers/cardea/callback")
        && uri.path() == format!("/api/auth/providers/cardea/{route}")
}

async fn exchange(
    state: &ProductAuthState,
    provider: &crate::oidc::OidcProvider,
    tx: &crate::oidc::OidcTransaction,
    code: &str,
) -> anyhow::Result<crate::oidc::VerifiedIdentity> {
    match provider.v4() {
        Some(v4) => {
            v4.exchange(state.store.as_ref().context("missing store")?, tx, code)
                .await
        }
        None => provider.exchange(tx, code).await,
    }
}

async fn start_oidc_authorization(
    state: &ProductAuthState,
    peer: SocketAddr,
    headers: &HeaderMap,
    provider_id: &str,
    provider: &crate::oidc::OidcProvider,
    target: crate::oidc::AuthorizationTarget,
) -> Response {
    let provider = provider_for_request(provider, &state.public_origins, peer, headers);
    let provider = provider.as_ref();
    let Some(store) = durable_store(&state.store) else {
        return missing_store();
    };
    match instance_needs_setup(state).await {
        Ok(false) => {}
        Ok(true) => {
            return (StatusCode::CONFLICT, "complete Matrix account setup first").into_response();
        }
        Err(error) => return product_session_policy_unavailable(error),
    }
    let user = match store.user_by_username(provider.account()).await {
        Ok(Some(user)) if user.disabled_at_ms.is_none() => user,
        Ok(_) => return StatusCode::UNAUTHORIZED.into_response(),
        Err(error) => {
            tracing::error!(%error, "oidc_account_lookup");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    if let Some(admin_account) = provider.admin_account()
        && !admin_identities(&state.hub)
            .accounts
            .iter()
            .any(|account| account.account == admin_account)
    {
        tracing::error!(admin_account, "oidc_admin_mapping_unavailable");
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let source_ip = crate::product_auth::client_ip(headers, peer);
    let rate_key = format!("oidc:{provider_id}:start");
    let secure = crate::product_auth::request_is_https(headers);
    if provider.requires_cross_site_post_cookie() && !secure {
        return (
            StatusCode::BAD_REQUEST,
            "form_post authentication requires HTTPS",
        )
            .into_response();
    }
    apply_rate_limit(state, &rate_key, &source_ip.to_string()).await;
    let started = match state
        .oidc_transactions
        .begin(provider, source_ip, target.clone())
        .await
    {
        Ok(started) => started,
        Err(error) => {
            tracing::info!(%error, user_id = user.id, "oidc_start_rejected");
            return (StatusCode::TOO_MANY_REQUESTS, "try again later").into_response();
        }
    };
    if let crate::oidc::AuthorizationTarget::BrowserShell {
        code_challenge,
        handoff_challenge,
    } = &target
        && let Err(error) =
            state
                .oidc_native_handoffs
                .begin_browser(provider_id, code_challenge, handoff_challenge)
    {
        state.oidc_transactions.cancel(&started.cookie_token);
        tracing::info!(%error, "oidc_browser_handoff_rejected");
        return (StatusCode::BAD_REQUEST, "invalid OIDC client request").into_response();
    }
    state.rate_limits.reset(&rate_key, &source_ip.to_string());
    (
        StatusCode::SEE_OTHER,
        [
            (header::LOCATION, started.location),
            (header::CACHE_CONTROL, "no-store".to_owned()),
            (
                header::SET_COOKIE,
                crate::oidc::transaction_cookie_for_path(
                    &started.cookie_token,
                    &provider.callback_path(),
                    secure,
                    provider.requires_cross_site_post_cookie(),
                ),
            ),
        ],
    )
        .into_response()
}

pub async fn api_auth_oidc_start(
    State(state): State<ProductAuthState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    uri: Uri,
    headers: HeaderMap,
    Query(query): Query<OidcStartQuery>,
) -> Response {
    if !state.product_auth_enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    let provider_id = authentication_provider_id(uri.path(), "start").unwrap_or("cardea");
    let Some(provider) = state
        .product_authentication
        .provider(provider_id)
        .map(AsRef::as_ref)
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !registered_route(
        provider,
        &state.public_origins,
        peer,
        &headers,
        &uri,
        "start",
    ) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let target = match (
        query.client.as_deref(),
        query.code_challenge,
        query.handoff_challenge,
        query.callback_scheme.as_deref(),
    ) {
        (None, None, None, None) => crate::oidc::AuthorizationTarget::Browser,
        (Some("macos-manager"), Some(code_challenge), None, callback_scheme) => {
            let callback = match callback_scheme {
                None => crate::oidc::NativeCallbackScheme::default(),
                Some(scheme) => {
                    let Some(callback) = crate::oidc::NativeCallbackScheme::parse(scheme) else {
                        return (StatusCode::BAD_REQUEST, "invalid OIDC callback scheme")
                            .into_response();
                    };
                    callback
                }
            };
            crate::oidc::AuthorizationTarget::MacOs {
                code_challenge,
                callback,
            }
        }
        (Some("browser-shell"), Some(code_challenge), Some(handoff_challenge), None) => {
            crate::oidc::AuthorizationTarget::BrowserShell {
                code_challenge,
                handoff_challenge,
            }
        }
        _ => return (StatusCode::BAD_REQUEST, "invalid OIDC client request").into_response(),
    };
    start_oidc_authorization(&state, peer, &headers, provider_id, provider, target).await
}

/// Idempotent browser launch entry point for IdP app launchers (e.g. Cardea):
/// returns straight to `/` when the browser already holds a valid, fresh
/// product session, and otherwise starts the provider's OIDC login flow.
pub async fn api_auth_oidc_launch(
    State(state): State<ProductAuthState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    uri: Uri,
    headers: HeaderMap,
    Query(query): Query<OidcStartQuery>,
) -> Response {
    if !state.product_auth_enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    let provider_id = authentication_provider_id(uri.path(), "launch").unwrap_or("cardea");
    let Some(provider) = state
        .product_authentication
        .provider(provider_id)
        .map(AsRef::as_ref)
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !registered_route(
        provider,
        &state.public_origins,
        peer,
        &headers,
        &uri,
        "launch",
    ) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if query.client.is_some()
        || query.code_challenge.is_some()
        || query.handoff_challenge.is_some()
        || query.callback_scheme.is_some()
    {
        return (StatusCode::BAD_REQUEST, "invalid OIDC client request").into_response();
    }
    let has_fresh_session = if let Some((session, user)) =
        product_session_and_user_from_cookie(&state, &headers).await
    {
        user.disabled_at_ms.is_none()
            && match state.store.as_ref() {
                Some(store) => {
                    ensure_product_session_fresh(store, &session, &state.product_authentication)
                        .await
                        .is_ok()
                }
                None => false,
            }
    } else {
        false
    };
    if headers.contains_key(crate::browser_device::HEADER) {
        let redirect = if has_fresh_session {
            "/".to_owned()
        } else if uri.path() == "/api/auth/oidc/launch" {
            "/api/auth/oidc/start".to_owned()
        } else {
            format!("/api/auth/providers/{provider_id}/start")
        };
        return no_store_json(StatusCode::OK, serde_json::json!({ "redirect": redirect }));
    }
    if has_fresh_session {
        return (
            StatusCode::SEE_OTHER,
            [
                (header::LOCATION, "/".to_owned()),
                (header::CACHE_CONTROL, "no-store".to_owned()),
            ],
        )
            .into_response();
    }
    start_oidc_authorization(
        &state,
        peer,
        &headers,
        provider_id,
        provider,
        crate::oidc::AuthorizationTarget::Browser,
    )
    .await
}

const MAX_OIDC_CALLBACK_FORM_BYTES: usize = 16 * 1_024;

fn parse_oidc_callback_pairs(raw: &[u8]) -> Result<OidcCallbackQuery, ()> {
    let mut query = OidcCallbackQuery::default();
    for (key, value) in url::form_urlencoded::parse(raw) {
        let slot = match key.as_ref() {
            "code" => &mut query.code,
            "state" => &mut query.state,
            "iss" => &mut query.iss,
            "error" => &mut query.error,
            "error_description" => &mut query.error_description,
            "user" => &mut query.user,
            _ => return Err(()),
        };
        if slot.is_some() {
            return Err(());
        }
        *slot = Some(value.into_owned());
    }
    Ok(query)
}

pub async fn api_auth_oidc_callback(
    State(state): State<ProductAuthState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let secure = crate::product_auth::request_is_https(&headers);
    let Ok(query) = parse_oidc_callback_pairs(uri.query().unwrap_or_default().as_bytes()) else {
        return oidc_callback_error_for_path(StatusCode::BAD_REQUEST, uri.path(), secure, false);
    };
    api_auth_oidc_callback_inner(state, peer, uri, headers, query).await
}

pub async fn api_auth_oidc_callback_form(
    State(state): State<ProductAuthState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    uri: Uri,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let secure = crate::product_auth::request_is_https(&headers);
    let form_content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value.split(';').next().is_some_and(|media| {
                media
                    .trim()
                    .eq_ignore_ascii_case("application/x-www-form-urlencoded")
            })
        });
    if uri.query().is_some()
        || state
            .product_authentication
            .provider(authentication_provider_id(uri.path(), "callback").unwrap_or("cardea"))
            .is_some_and(|p| p.v4().is_some())
        || !form_content_type
        || body.len() > MAX_OIDC_CALLBACK_FORM_BYTES
    {
        return oidc_callback_error_for_path(StatusCode::BAD_REQUEST, uri.path(), secure, true);
    }
    let Ok(query) = parse_oidc_callback_pairs(&body) else {
        return oidc_callback_error_for_path(StatusCode::BAD_REQUEST, uri.path(), secure, true);
    };
    api_auth_oidc_callback_inner(state, peer, uri, headers, query).await
}

fn consume_transaction(
    state: &ProductAuthState,
    provider_id: &str,
    provider: &crate::oidc::OidcProvider,
    headers: &HeaderMap,
    returned_state: Option<&str>,
) -> Result<crate::oidc::OidcTransaction, ()> {
    let cookie =
        crate::product_auth::cookie_value(headers, crate::oidc::TRANSACTION_COOKIE).ok_or(())?;
    let transaction = state
        .oidc_transactions
        .consume(provider_id, &cookie, returned_state.ok_or(())?)
        .map_err(|error| {
            tracing::info!(%error, "oidc_callback_rejected");
        })?;
    if !transaction.matches_redirect(provider) {
        return Err(());
    }
    Ok(transaction)
}

pub(super) fn provider_logout_location(
    state: &ProductAuthState,
    provider_id: &str,
    peer: SocketAddr,
    headers: &HeaderMap,
) -> Option<String> {
    let provider = state.product_authentication.provider(provider_id)?;
    provider_for_request(provider, &state.public_origins, peer, headers).rp_logout_location()
}

pub async fn api_auth_oidc_callback_inner(
    state: ProductAuthState,
    peer: SocketAddr,
    uri: Uri,
    headers: HeaderMap,
    query: OidcCallbackQuery,
) -> Response {
    let secure = crate::product_auth::request_is_https(&headers);
    if !state.product_auth_enabled {
        return oidc_callback_error_for_path(StatusCode::NOT_FOUND, uri.path(), secure, false);
    }
    let provider_id = authentication_provider_id(uri.path(), "callback").unwrap_or("cardea");
    let Some(provider) = state
        .product_authentication
        .provider(provider_id)
        .map(AsRef::as_ref)
    else {
        return oidc_callback_error_for_path(StatusCode::NOT_FOUND, uri.path(), secure, false);
    };
    if !registered_route(
        provider,
        &state.public_origins,
        peer,
        &headers,
        &uri,
        "callback",
    ) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let provider =
        provider_for_request(provider, &state.public_origins, peer, &headers).into_owned();
    let callback_path = provider.callback_path();
    let cross_site_post = provider.requires_cross_site_post_cookie();
    let Ok(transaction) = consume_transaction(
        &state,
        provider_id,
        &provider,
        &headers,
        query.state.as_deref(),
    ) else {
        return oidc_callback_error_for_path(
            StatusCode::UNAUTHORIZED,
            &callback_path,
            secure,
            cross_site_post,
        );
    };
    let target = transaction.target().clone();
    let completion = complete_oidc_callback(
        state.clone(),
        provider_id.to_owned(),
        provider,
        transaction,
        headers,
        query,
        secure,
    );
    if !matches!(
        target,
        crate::oidc::AuthorizationTarget::BrowserShell { .. }
    ) {
        return completion.await;
    }
    // The signed-in client waits on the handoff, not on this window. The code
    // is already single-use here, so closing the window mid-exchange must not
    // drop the work and leave that client pending until the handoff expires.
    match tokio::spawn(completion).await {
        Ok(response) => response,
        Err(error) => {
            tracing::error!(%error, "oidc_browser_handoff_task");
            oidc_callback_target_error(
                &state,
                provider_id,
                &callback_path,
                cross_site_post,
                StatusCode::INTERNAL_SERVER_ERROR,
                secure,
                &target,
            )
        }
    }
}

fn callback_issuer_valid(expected: &str, returned: Option<&str>) -> bool {
    match returned {
        Some(issuer) => issuer == expected,
        None => expected != crate::oidc::cardea_v4::V1_ISSUER,
    }
}

#[test]
fn cardea_v1_requires_exactly_one_issuer() {
    let issuer = crate::oidc::cardea_v4::V1_ISSUER;
    for (raw, valid) in [
        ("state=s".to_string(), false),
        ("iss=wrong".into(), false),
        (format!("iss={issuer}"), true),
        (format!("iss={issuer}&iss={issuer}"), false),
    ] {
        assert_eq!(
            parse_oidc_callback_pairs(raw.as_bytes())
                .is_ok_and(|q| callback_issuer_valid(issuer, q.iss.as_deref())),
            valid
        );
    }
}

/// Finish a callback whose transaction has already been consumed.
async fn complete_oidc_callback(
    state: ProductAuthState,
    provider_id: String,
    provider: crate::oidc::OidcProvider,
    transaction: crate::oidc::OidcTransaction,
    headers: HeaderMap,
    query: OidcCallbackQuery,
    secure: bool,
) -> Response {
    let provider_id = provider_id.as_str();
    let provider = &provider;
    let callback_path = provider.callback_path();
    let cross_site_post = provider.requires_cross_site_post_cookie();
    let target = transaction.target().clone();
    if !callback_issuer_valid(provider.issuer(), query.iss.as_deref()) {
        tracing::info!(provider_id, "oidc_callback_issuer_mismatch");
        return oidc_callback_target_error(
            &state,
            provider_id,
            &callback_path,
            cross_site_post,
            StatusCode::UNAUTHORIZED,
            secure,
            &target,
        );
    }
    if query
        .user
        .as_ref()
        .is_some_and(|user| provider.v4().is_some() || user.len() > 8_192)
    {
        return oidc_callback_target_error(
            &state,
            provider_id,
            &callback_path,
            cross_site_post,
            StatusCode::BAD_REQUEST,
            secure,
            &target,
        );
    }
    if query.error.is_some() || query.error_description.is_some() {
        tracing::info!("oidc_authorization_denied");
        return oidc_callback_target_error(
            &state,
            provider_id,
            &callback_path,
            cross_site_post,
            StatusCode::UNAUTHORIZED,
            secure,
            &target,
        );
    }
    let Some(code) = query.code.as_deref() else {
        return oidc_callback_target_error(
            &state,
            provider_id,
            &callback_path,
            cross_site_post,
            StatusCode::UNAUTHORIZED,
            secure,
            &target,
        );
    };
    let identity = match exchange(&state, provider, &transaction, code).await {
        Ok(identity) => identity,
        Err(error) => {
            tracing::info!(%error, "oidc_exchange_rejected");
            return oidc_callback_target_error(
                &state,
                provider_id,
                &callback_path,
                cross_site_post,
                StatusCode::UNAUTHORIZED,
                secure,
                &target,
            );
        }
    };
    let Some(store) = durable_store(&state.store).cloned() else {
        return oidc_callback_target_error(
            &state,
            provider_id,
            &callback_path,
            cross_site_post,
            StatusCode::SERVICE_UNAVAILABLE,
            secure,
            &target,
        );
    };
    let user = match store.user_by_username(provider.account()).await {
        Ok(Some(user)) if user.disabled_at_ms.is_none() => user,
        Ok(_) => {
            return oidc_callback_target_error(
                &state,
                provider_id,
                &callback_path,
                cross_site_post,
                StatusCode::UNAUTHORIZED,
                secure,
                &target,
            );
        }
        Err(error) => {
            tracing::error!(%error, "oidc_account_lookup");
            return oidc_callback_target_error(
                &state,
                provider_id,
                &callback_path,
                cross_site_post,
                StatusCode::INTERNAL_SERVER_ERROR,
                secure,
                &target,
            );
        }
    };
    tracing::info!(
        provider_id,
        username = user.username,
        ok = true,
        "product_oidc_login"
    );
    finalize_oidc_callback(
        &state,
        &store,
        provider_id,
        provider,
        &user,
        &headers,
        &identity,
        &target,
        &callback_path,
        secure,
        cross_site_post,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn finalize_oidc_callback(
    state: &ProductAuthState,
    store: &Store,
    provider_id: &str,
    provider: &crate::oidc::OidcProvider,
    user: &crate::store::ProductUser,
    headers: &HeaderMap,
    identity: &crate::oidc::VerifiedIdentity,
    target: &crate::oidc::AuthorizationTarget,
    callback_path: &str,
    secure: bool,
    cross_site_post: bool,
) -> Response {
    match target {
        crate::oidc::AuthorizationTarget::MacOs {
            code_challenge,
            callback,
        } => {
            let handoff = match state.oidc_native_handoffs.issue_for_callback(
                provider_id,
                &user.id,
                code_challenge,
                identity,
                *callback,
            ) {
                Ok(handoff) => handoff,
                Err(error) => {
                    tracing::error!(%error, "oidc_native_handoff_issue");
                    return oidc_callback_error_for_path(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        callback_path,
                        secure,
                        cross_site_post,
                    );
                }
            };
            return (
                StatusCode::SEE_OTHER,
                [
                    (header::LOCATION, handoff.location),
                    (
                        header::SET_COOKIE,
                        crate::oidc::clear_transaction_cookie_for_path(
                            callback_path,
                            secure,
                            cross_site_post,
                        ),
                    ),
                ],
            )
                .into_response();
        }
        crate::oidc::AuthorizationTarget::BrowserShell {
            handoff_challenge, ..
        } => {
            if let Err(error) = state.oidc_native_handoffs.complete_browser(
                provider_id,
                handoff_challenge,
                &user.id,
                identity,
            ) {
                tracing::error!(%error, "oidc_browser_handoff_complete");
                return oidc_callback_error_for_path(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    callback_path,
                    secure,
                    cross_site_post,
                );
            }
            return oidc_browser_shell_completion_response(callback_path, secure, cross_site_post);
        }
        crate::oidc::AuthorizationTarget::Browser => {}
    }
    let _admission_guard = state.oidc_native_handoffs.admission_guard().await;
    if !oidc_admin_account_available(state, provider) {
        return oidc_callback_error_for_path(
            StatusCode::SERVICE_UNAVAILABLE,
            callback_path,
            secure,
            cross_site_post,
        );
    }
    let mut response =
        issue_product_session(state, store, user, headers, provider_id, Some(identity)).await;
    if let Ok(value) =
        crate::oidc::clear_transaction_cookie_for_path(callback_path, secure, cross_site_post)
            .parse()
    {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
    if !response.status().is_success() {
        return response;
    }
    let admin_cookie = match oidc_admin_session_cookie(state, provider, headers) {
        Ok(cookie) => cookie,
        Err(error) => {
            tracing::error!(%error, "oidc_admin_session_issue");
            return oidc_callback_error_for_path(
                StatusCode::SERVICE_UNAVAILABLE,
                callback_path,
                secure,
                cross_site_post,
            );
        }
    };
    *response.status_mut() = StatusCode::SEE_OTHER;
    response
        .headers_mut()
        .insert(header::LOCATION, header::HeaderValue::from_static("/"));
    if let Some(cookie) = admin_cookie
        && let Ok(value) = cookie.parse()
    {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
    response
}

pub fn oidc_callback_target_error(
    state: &ProductAuthState,
    provider_id: &str,
    callback_path: &str,
    cross_site_post: bool,
    status: StatusCode,
    secure: bool,
    target: &crate::oidc::AuthorizationTarget,
) -> Response {
    if let crate::oidc::AuthorizationTarget::MacOs { callback, .. } = target {
        return (
            StatusCode::SEE_OTHER,
            [
                (header::LOCATION, callback.error_location().to_owned()),
                (
                    header::SET_COOKIE,
                    crate::oidc::clear_transaction_cookie_for_path(
                        callback_path,
                        secure,
                        cross_site_post,
                    ),
                ),
            ],
        )
            .into_response();
    }
    if let crate::oidc::AuthorizationTarget::BrowserShell {
        handoff_challenge, ..
    } = target
    {
        if let Err(error) = state
            .oidc_native_handoffs
            .fail_browser(provider_id, handoff_challenge)
        {
            tracing::info!(%error, "oidc_browser_handoff_fail");
        }
        return oidc_browser_shell_completion_response(callback_path, secure, cross_site_post);
    }
    oidc_callback_error_for_path(status, callback_path, secure, cross_site_post)
}

pub fn oidc_browser_shell_completion_response(
    callback_path: &str,
    secure: bool,
    cross_site_post: bool,
) -> Response {
    (
        StatusCode::SEE_OTHER,
        [
            (
                header::LOCATION,
                "/api/auth/oidc/native/complete".to_owned(),
            ),
            (
                header::SET_COOKIE,
                crate::oidc::clear_transaction_cookie_for_path(
                    callback_path,
                    secure,
                    cross_site_post,
                ),
            ),
        ],
    )
        .into_response()
}

pub fn oidc_admin_account_available(
    state: &ProductAuthState,
    provider: &crate::oidc::OidcProvider,
) -> bool {
    let Some(account) = provider.admin_account() else {
        return true;
    };
    admin_identities(&state.hub)
        .accounts
        .iter()
        .any(|entry| entry.account == account)
}

pub fn oidc_admin_session_cookie(
    state: &ProductAuthState,
    provider: &crate::oidc::OidcProvider,
    headers: &HeaderMap,
) -> anyhow::Result<Option<String>> {
    let Some(account) = provider.admin_account() else {
        return Ok(None);
    };
    let mut identities = admin_identities(&state.hub);
    let token =
        identities.login_federated(account, provider.id(), provider.issuer(), auth_now_ms())?;
    persist_admin_identities(&state.hub, &identities);
    Ok(Some(crate::admin::session_cookie(
        &token,
        crate::product_auth::request_is_https(headers),
    )))
}

pub async fn api_auth_oidc_native_exchange(
    State(state): State<ProductAuthState>,
    peer: ConnectInfo<SocketAddr>,
    uri: Uri,
    headers: HeaderMap,
    Json(request): Json<OidcNativeExchangeRequest>,
) -> Response {
    if !state.product_auth_enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    let provider_id = authentication_provider_id(uri.path(), "native/exchange").unwrap_or("cardea");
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
    if provider.admin_account().is_some()
        && let Some(rejected) = reject_insecure_admin(&headers, peer)
    {
        return rejected;
    }
    let Some(store) = durable_store(&state.store).cloned() else {
        return missing_store();
    };
    let source_ip = crate::product_auth::client_ip(&headers, peer).to_string();
    apply_rate_limit(&state, "oidc:native", &source_ip).await;
    let _admission_guard = state.oidc_native_handoffs.admission_guard().await;
    let (user_id, identity) =
        match state
            .oidc_native_handoffs
            .consume(provider_id, &request.code, &request.code_verifier)
        {
            Ok(handoff) => handoff,
            Err(error) => {
                state.rate_limits.record_failure("oidc:native", &source_ip);
                tracing::info!(%error, "oidc_native_exchange_rejected");
                return (StatusCode::UNAUTHORIZED, "native authorization failed").into_response();
            }
        };
    let user = match store.user_by_id(&user_id).await {
        Ok(Some(user)) if user.disabled_at_ms.is_none() && user.username == provider.account() => {
            user
        }
        Ok(_) => {
            state.rate_limits.record_failure("oidc:native", &source_ip);
            return (StatusCode::UNAUTHORIZED, "native authorization failed").into_response();
        }
        Err(error) => {
            tracing::error!(%error, "oidc_native_account_lookup");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    if !oidc_admin_account_available(&state, provider) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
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
    if !response.status().is_success() {
        return response;
    }
    let admin_cookie = match oidc_admin_session_cookie(&state, provider, &headers) {
        Ok(cookie) => cookie,
        Err(error) => {
            tracing::error!(%error, "oidc_native_admin_session_issue");
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
    };
    if let Some(cookie) = admin_cookie
        && let Ok(value) = cookie.parse()
    {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
    state.rate_limits.reset("oidc:native", &source_ip);
    tracing::info!(username = user.username, ok = true, "oidc_native_exchange");
    response
}

pub async fn api_auth_oidc_native_events(
    State(state): State<ProductAuthState>,
    peer: ConnectInfo<SocketAddr>,
    uri: Uri,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if !state.product_auth_enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    let provider_id = authentication_provider_id(uri.path(), "native/events")
        .unwrap_or("cardea")
        .to_owned();
    let Some(provider) = state.product_authentication.provider(&provider_id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let peer = peer_addr(peer);
    if let Some(rejected) = reject_bad_origin(&headers, peer, &state.public_origins) {
        return rejected;
    }
    if provider.admin_account().is_some()
        && let Some(rejected) = reject_insecure_admin(&headers, peer)
    {
        return rejected;
    }
    ws.max_message_size(4 * 1_024)
        .max_frame_size(4 * 1_024)
        .on_upgrade(move |socket| handle_oidc_native_events(socket, state, provider_id))
}

pub async fn handle_oidc_native_events(
    mut socket: WebSocket,
    state: ProductAuthState,
    provider_id: String,
) {
    let request =
        match tokio::time::timeout(OIDC_NATIVE_EVENTS_HANDSHAKE_TIMEOUT, socket.recv()).await {
            Ok(Some(Ok(Message::Text(text)))) => {
                serde_json::from_str::<OidcNativePollRequest>(text.as_str()).ok()
            }
            _ => None,
        };
    let Some(request) = request else {
        let _ = socket.close().await;
        return;
    };
    let mut events = match state.oidc_native_handoffs.subscribe_browser(
        &provider_id,
        &request.handoff_token,
        &request.code_verifier,
    ) {
        Ok(events) => events,
        Err(error) => {
            tracing::info!(%error, "oidc_browser_handoff_events_rejected");
            let _ = send_json(
                &mut socket,
                &OidcNativeEventStatus {
                    status: "unavailable",
                },
            )
            .await;
            let _ = socket.close().await;
            return;
        }
    };
    let deadline = tokio::time::sleep(OIDC_NATIVE_EVENTS_TTL);
    tokio::pin!(deadline);
    let mut heartbeat = tokio::time::interval(OIDC_NATIVE_EVENTS_HEARTBEAT);
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    heartbeat.tick().await;

    loop {
        let status = *events.borrow_and_update();
        let terminal = match status {
            crate::oidc::BrowserHandoffEvent::Pending => None,
            crate::oidc::BrowserHandoffEvent::Ready => Some("ready"),
            crate::oidc::BrowserHandoffEvent::Failed => Some("failed"),
        };
        if let Some(status) = terminal {
            let _ = send_json(&mut socket, &OidcNativeEventStatus { status }).await;
            let _ = socket.close().await;
            return;
        }

        tokio::select! {
            changed = events.changed() => {
                if changed.is_err() {
                    let _ = send_json(
                        &mut socket,
                        &OidcNativeEventStatus { status: "unavailable" },
                    ).await;
                    let _ = socket.close().await;
                    return;
                }
            }
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                Some(Ok(Message::Ping(payload))) => {
                    if socket.send(Message::Pong(payload)).await.is_err() {
                        return;
                    }
                }
                Some(Ok(Message::Pong(_))) => {}
                Some(Ok(_)) => {
                    let _ = socket.close().await;
                    return;
                }
            },
            _ = heartbeat.tick() => {
                if socket.send(Message::Ping(Vec::new().into())).await.is_err() {
                    return;
                }
            }
            () = &mut deadline => {
                let _ = send_json(
                    &mut socket,
                    &OidcNativeEventStatus { status: "unavailable" },
                ).await;
                let _ = socket.close().await;
                return;
            }
        }
    }
}

pub async fn api_auth_oidc_native_poll(
    State(state): State<ProductAuthState>,
    peer: ConnectInfo<SocketAddr>,
    uri: Uri,
    headers: HeaderMap,
    Json(request): Json<OidcNativePollRequest>,
) -> Response {
    if !state.product_auth_enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    let provider_id = authentication_provider_id(uri.path(), "native/poll").unwrap_or("cardea");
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
    if provider.admin_account().is_some()
        && let Some(rejected) = reject_insecure_admin(&headers, peer)
    {
        return rejected;
    }
    let Some(store) = durable_store(&state.store).cloned() else {
        return missing_store();
    };
    let _admission_guard = state.oidc_native_handoffs.admission_guard().await;
    let (user_id, identity) = match state.oidc_native_handoffs.poll_browser(
        provider_id,
        &request.handoff_token,
        &request.code_verifier,
    ) {
        Ok(crate::oidc::BrowserHandoffPoll::Pending) => {
            return (
                StatusCode::ACCEPTED,
                Json(OidcNativePollPending { status: "pending" }),
            )
                .into_response();
        }
        Ok(crate::oidc::BrowserHandoffPoll::Ready { user_id, identity }) => (user_id, identity),
        Ok(crate::oidc::BrowserHandoffPoll::Failed) => {
            return (StatusCode::GONE, "external authorization failed").into_response();
        }
        Err(error) => {
            tracing::info!(%error, "oidc_browser_handoff_poll_rejected");
            return (StatusCode::UNAUTHORIZED, "native authorization failed").into_response();
        }
    };
    let user = match store.user_by_id(&user_id).await {
        Ok(Some(user)) if user.disabled_at_ms.is_none() && user.username == provider.account() => {
            user
        }
        Ok(_) => {
            return (StatusCode::UNAUTHORIZED, "native authorization failed").into_response();
        }
        Err(error) => {
            tracing::error!(%error, "oidc_browser_handoff_account_lookup");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    if !oidc_admin_account_available(&state, provider) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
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
    if !response.status().is_success() {
        return response;
    }
    let admin_cookie = match oidc_admin_session_cookie(&state, provider, &headers) {
        Ok(cookie) => cookie,
        Err(error) => {
            tracing::error!(%error, "oidc_browser_handoff_admin_session_issue");
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
    };
    if let Some(cookie) = admin_cookie
        && let Ok(value) = cookie.parse()
    {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
    tracing::info!(
        username = user.username,
        ok = true,
        "oidc_browser_handoff_complete"
    );
    response
}

pub async fn api_auth_oidc_native_cancel(
    State(state): State<ProductAuthState>,
    peer: ConnectInfo<SocketAddr>,
    uri: Uri,
    headers: HeaderMap,
    Json(request): Json<OidcNativePollRequest>,
) -> Response {
    if !state.product_auth_enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    let provider_id = authentication_provider_id(uri.path(), "native/cancel").unwrap_or("cardea");
    let Some(provider) = state.product_authentication.provider(provider_id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let peer = peer_addr(peer);
    if let Some(rejected) = reject_bad_origin(&headers, peer, &state.public_origins) {
        return rejected;
    }
    if provider.admin_account().is_some()
        && let Some(rejected) = reject_insecure_admin(&headers, peer)
    {
        return rejected;
    }
    match state.oidc_native_handoffs.cancel_browser(
        provider_id,
        &request.handoff_token,
        &request.code_verifier,
    ) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => {
            tracing::info!(%error, "oidc_browser_handoff_cancel_rejected");
            (StatusCode::UNAUTHORIZED, "native authorization failed").into_response()
        }
    }
}

pub async fn api_auth_oidc_native_complete() -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .header("referrer-policy", "no-referrer")
        .header("x-content-type-options", "nosniff")
        .header("x-frame-options", "DENY")
        .header("content-security-policy", NATIVE_COMPLETE_CSP.as_str())
        .body(Body::from(NATIVE_COMPLETE_PAGE.as_str()))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

pub fn oidc_callback_error_for_path(
    status: StatusCode,
    callback_path: &str,
    secure: bool,
    cross_site_post: bool,
) -> Response {
    (
        status,
        [(
            header::SET_COOKIE,
            crate::oidc::clear_transaction_cookie_for_path(callback_path, secure, cross_site_post),
        )],
        "External login could not be completed",
    )
        .into_response()
}

pub fn native_router() -> Router<ProductAuthState> {
    Router::new()
        .route("/api/auth/oidc/launch", get(api_auth_oidc_launch))
        .route(
            "/api/auth/providers/{provider_id}/launch",
            get(api_auth_oidc_launch),
        )
        .route(
            "/api/auth/oidc/native/exchange",
            post(api_auth_oidc_native_exchange),
        )
        .route(
            "/api/auth/oidc/native/poll",
            post(api_auth_oidc_native_poll),
        )
        .route(
            "/api/auth/oidc/native/events",
            get(api_auth_oidc_native_events),
        )
        .route(
            "/api/auth/oidc/native/cancel",
            post(api_auth_oidc_native_cancel),
        )
        .route(
            "/api/auth/oidc/native/complete",
            get(api_auth_oidc_native_complete),
        )
}

#[test]
fn cardea_v4_accepts_only_registered_tls_route_and_unambiguous_callback() {
    let root = tempfile::tempdir().unwrap();
    let provider = crate::server::cardea_grant::v4::cardea_v4_provider(root.path());
    let origins = vec![
        "https://matrix.stormbird.xyz".into(),
        "https://cowboy.stormbird.xyz".into(),
    ];
    let peer = "127.0.0.1:3333".parse().unwrap();
    let mut headers = HeaderMap::new();
    headers.insert("x-forwarded-proto", "https".parse().unwrap());
    headers.insert("x-forwarded-host", "matrix.stormbird.xyz".parse().unwrap());
    for route in ["launch", "start", "callback"] {
        let uri = format!("/api/auth/providers/cardea/{route}")
            .parse()
            .unwrap();
        assert!(registered_route(
            &provider, &origins, peer, &headers, &uri, route
        ));
        let legacy = format!("/api/auth/oidc/{route}").parse().unwrap();
        assert!(!registered_route(
            &provider, &origins, peer, &headers, &legacy, route
        ));
        let mut changed = headers.clone();
        changed.insert("x-forwarded-host", "cowboy.stormbird.xyz".parse().unwrap());
        assert!(!registered_route(
            &provider, &origins, peer, &changed, &uri, route
        ));
        changed.append("x-forwarded-host", "matrix.stormbird.xyz".parse().unwrap());
        assert!(!registered_route(
            &provider, &origins, peer, &changed, &uri, route
        ));
        assert!(!registered_route(
            &provider,
            &origins,
            "192.0.2.1:3333".parse().unwrap(),
            &headers,
            &uri,
            route
        ));
    }
    for name in ["code", "state", "iss"] {
        assert!(parse_oidc_callback_pairs(format!("{name}=a&{name}=a").as_bytes()).is_err());
    }
    assert!(!provider.matches_issuer("https://cardea.stormbird.xyz"));
    assert!(provider.matches_issuer(crate::oidc::cardea_v4::ISSUER));
}
