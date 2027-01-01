//! Product login, sessions, passkeys, OIDC, device authorization and API
//! tokens: the /api/auth handlers and the principal resolution they share.

use super::*;

mod login;
pub use login::*;
mod oidc;
pub use oidc::*;
mod cardea_passkey;
pub use cardea_passkey::*;
mod passkeys;
pub use passkeys::*;
mod devices;
pub use devices::*;
mod credentials;
pub use credentials::*;
mod read_credentials;
pub use read_credentials::*;
use read_credentials::{
    bearer_with_reads, me_with_reads, resolve_request_with_reserved_reads, session_for_token,
};

/// Bind both cookie validators to the same immutable Service selection before
/// cloning the Store or accepting requests.
pub fn select_cardea_profile(
    hub: &Hub,
    store: Option<&mut Store>,
    authentication: &crate::auth_plugins::ProductAuthentication,
) {
    let provider = authentication.provider("cardea");
    hub.select_admin_cardea_issuer(provider.map(|p| p.issuer()));
    if let Some(store) = store {
        store.select_cardea_profile(
            provider.and_then(|p| p.v4().map(|profile| (p.issuer(), profile.subject()))),
        );
    }
}

pub fn product_auth_router(state: ProductAuthState) -> Router {
    Router::new()
        .route("/api/auth/status", get(api_auth_status))
        .route("/api/auth/setup", post(api_auth_setup))
        .route("/api/auth/register", post(api_auth_register))
        .route("/api/auth/login", post(api_auth_login))
        .route("/api/auth/oidc/start", get(api_auth_oidc_start))
        .route(
            "/api/auth/oidc/callback",
            get(api_auth_oidc_callback).post(api_auth_oidc_callback_form),
        )
        .merge(oidc::native_router())
        .merge(cardea_passkey::router())
        .route(
            "/api/auth/providers/{provider_id}/start",
            get(api_auth_oidc_start),
        )
        .route(
            "/api/auth/providers/{provider_id}/callback",
            get(api_auth_oidc_callback).post(api_auth_oidc_callback_form),
        )
        .route(
            "/api/auth/providers/{provider_id}/native/exchange",
            post(api_auth_oidc_native_exchange),
        )
        .route(
            "/api/auth/providers/{provider_id}/native/poll",
            post(api_auth_oidc_native_poll),
        )
        .route(
            "/api/auth/providers/{provider_id}/native/events",
            get(api_auth_oidc_native_events),
        )
        .route(
            "/api/auth/providers/{provider_id}/native/cancel",
            post(api_auth_oidc_native_cancel),
        )
        .route(
            "/api/auth/providers/{provider_id}/backchannel-logout",
            post(api_auth_oidc_backchannel_logout),
        )
        .route("/api/auth/logout", post(api_auth_logout))
        .route("/api/auth/logout/complete", get(api_auth_logout_complete))
        .route("/api/auth/me", get(api_auth_me))
        .route(
            "/api/auth/automation/credentials",
            post(api_auth_create_automation_credential),
        )
        .route(
            "/api/auth/device/authorizations",
            post(api_auth_device_authorization_start),
        )
        .route(
            "/api/auth/device/authorizations/inspect",
            post(api_auth_device_authorization_inspect),
        )
        .route(
            "/api/auth/device/authorizations/approve",
            post(api_auth_device_authorization_approve),
        )
        .route(
            "/api/auth/device/authorizations/deny",
            post(api_auth_device_authorization_deny),
        )
        .route(
            "/api/auth/device/authorizations/events",
            get(api_auth_device_authorization_events),
        )
        .route("/api/auth/device/exchange", post(api_auth_device_exchange))
        .route(
            "/api/auth/device/cardea",
            get(api_auth_cardea_device_configuration).post(api_auth_cardea_device_exchange),
        )
        .route("/api/auth/device/refresh", post(api_auth_device_refresh))
        .route("/api/auth/sessions", get(api_auth_list_sessions))
        .route("/api/auth/sessions/{id}", delete(api_auth_delete_session))
        .route(
            "/api/auth/active-clients/{id}",
            delete(api_auth_release_active_client),
        )
        .route("/api/auth/devices", get(api_auth_list_devices))
        .route("/api/auth/devices/{id}", delete(api_auth_delete_device))
        .route(
            "/api/auth/tokens",
            get(api_auth_list_tokens).post(api_auth_create_token),
        )
        .route("/api/auth/tokens/{id}", delete(api_auth_delete_token))
        .route("/api/auth/passkeys", get(api_auth_list_passkeys))
        .route(
            "/api/auth/passkeys/register/options",
            post(api_auth_passkey_register_options),
        )
        .route(
            "/api/auth/passkeys/register/complete",
            post(api_auth_passkey_register_complete),
        )
        .route(
            "/api/auth/passkeys/assert/options",
            post(api_auth_passkey_assert_options),
        )
        .route(
            "/api/auth/passkeys/assert/complete",
            post(api_auth_passkey_assert_complete),
        )
        .route(
            "/api/auth/passkeys/external/start",
            post(api_auth_passkey_external_start),
        )
        .route(
            "/api/auth/passkeys/external/options",
            post(api_auth_passkey_external_options),
        )
        .route(
            "/api/auth/passkeys/external/complete",
            post(api_auth_passkey_external_complete),
        )
        .route(
            "/api/auth/passkeys/external/fail",
            post(api_auth_passkey_external_fail),
        )
        .route(
            "/api/auth/passkeys/external/events",
            get(api_auth_passkey_external_events),
        )
        .route(
            "/api/auth/passkeys/external/finalize",
            post(api_auth_passkey_external_finalize),
        )
        .route("/api/auth/passkeys/reauth", put(api_auth_passkey_reauth))
        .route("/api/auth/passkeys/{id}", delete(api_auth_delete_passkey))
        .route(
            "/api/admin/users",
            get(api_admin_users).post(api_admin_create_user),
        )
        .route(
            "/api/admin/users/{id}/disable",
            post(api_admin_disable_user),
        )
        .route(
            "/api/admin/users/{id}/password",
            post(api_admin_set_password),
        )
        .route("/api/admin/auth", get(api_admin_auth))
        .route("/api/admin/auth/setup", post(api_admin_setup))
        .route("/api/admin/auth/bootstrap", post(api_admin_bootstrap))
        .route("/api/admin/auth/login", post(api_admin_login))
        .route("/api/admin/auth/logout", post(api_admin_logout))
        .route(
            "/api/admin/accounts",
            get(api_admin_accounts).post(api_admin_create_account),
        )
        .route("/api/admin/overview", get(api_admin_overview))
        .route("/api/admin/sessions", get(api_admin_sessions))
        .route("/api/admin/machines", get(api_admin_machines))
        .route(
            "/api/admin/registration",
            get(api_admin_registration).put(api_admin_registration_put),
        )
        .route(
            "/api/admin/registration/tokens",
            post(api_admin_registration_token),
        )
        .route(
            "/api/admin/registration/tokens/{id}",
            delete(api_admin_registration_token_delete),
        )
        .route(
            "/api/admin/permissions",
            get(api_admin_permissions).put(api_admin_permissions_put),
        )
        .route(
            "/api/admin/session-limits",
            get(api_admin_session_limits).put(api_admin_session_limits_put),
        )
        .route("/api/admin/providers", get(api_admin_providers))
        .route("/api/admin/plugins", get(api_admin_plugins))
        .route("/api/admin/passkeys", get(api_admin_list_passkeys))
        .route(
            "/api/admin/passkeys/register/options",
            post(api_admin_passkey_register_options),
        )
        .route(
            "/api/admin/passkeys/register/complete",
            post(api_admin_passkey_register_complete),
        )
        .route(
            "/api/admin/passkeys/assert/options",
            post(api_admin_passkey_assert_options),
        )
        .route(
            "/api/admin/passkeys/assert/complete",
            post(api_admin_passkey_assert_complete),
        )
        .route("/api/admin/passkeys/reauth", put(api_admin_passkey_reauth))
        .route("/api/admin/passkeys/{id}", delete(api_admin_delete_passkey))
        .route(
            "/api/admin/providers/refresh",
            post(api_admin_providers_refresh),
        )
        .route(
            "/api/admin/plugins/refresh",
            post(api_admin_plugins_refresh),
        )
        .with_state(state)
}

pub fn product_me(hub: &Hub, username: &str) -> ProductMe {
    ProductMe {
        account: username.to_owned(),
        user_id: None,
        role: permission_policy(hub).role_for(username),
        passkey_count: 0,
        passkey_reauth_enabled: false,
        passkey_reauth_required: false,
        passkey_reauth_after_ms: crate::passkey::DEFAULT_PASSKEY_REAUTH_AFTER_MS,
        passkey_reauth_due_at_ms: None,
        passkey_reauth_warn_at_ms: None,
        primary_reauth_due_at_ms: None,
        primary_reauth_warn_at_ms: None,
        session_idle_due_at_ms: None,
        session_expires_at_ms: None,
        session_server_now_ms: None,
        session_reauth_kind: None,
        primary_auth_method: None,
    }
}

pub fn product_session_deadlines(
    server: crate::auth_plugins::SessionServerPolicy,
    policy: &crate::passkey::PasskeyPolicy,
    passkey_refresh_enabled: bool,
    session: &crate::store::ProductUserSession,
    now_ms: i64,
) -> ProductSessionDeadlines {
    let primary_hard_due = session
        .primary_authenticated_at_ms
        .saturating_add(server.primary_max_age_ms);
    let primary_due_at_ms = primary_hard_due.min(session.expires_at_ms);
    let primary_warn_at_ms = primary_due_at_ms.saturating_sub(server.primary_warning_ms);
    let idle_due_at_ms = server.activity_sliding_enabled.then(|| {
        session
            .last_seen_at_ms
            .saturating_add(server.idle_timeout_ms)
    });
    let passkey_eligible = passkey_refresh_enabled && policy.reauth_eligible();
    let passkey_due_at_ms = if passkey_eligible {
        session.passkey_verified_at_ms.map(|verified_at| {
            verified_at.saturating_add(policy.reauth_after_ms.min(server.passkey_max_age_ms))
        })
    } else {
        None
    };
    let passkey_warn_at_ms =
        passkey_due_at_ms.map(|due_at| due_at.saturating_sub(server.passkey_warning_ms));
    let required_kind = if primary_due_at_ms <= now_ms {
        Some(ProductSessionReauthKind::Primary)
    } else if passkey_due_at_ms.is_some_and(|due_at| due_at <= now_ms)
        || idle_due_at_ms.is_some_and(|due_at| due_at <= now_ms)
    {
        Some(if passkey_eligible {
            ProductSessionReauthKind::Passkey
        } else {
            ProductSessionReauthKind::Primary
        })
    } else {
        None
    };
    ProductSessionDeadlines {
        idle_due_at_ms,
        passkey_due_at_ms,
        passkey_warn_at_ms,
        primary_due_at_ms,
        primary_warn_at_ms,
        required_kind,
    }
}

pub fn product_me_for_user_with_policy(
    hub: &Hub,
    authentication: &crate::auth_plugins::ProductAuthentication,
    user: &crate::store::ProductUser,
    session: Option<&crate::store::ProductUserSession>,
    policy: &crate::passkey::PasskeyPolicy,
) -> ProductMe {
    let mut me = product_me(hub, &user.username);
    me.user_id = Some(user.id.clone());
    let passkey_refresh_enabled =
        authentication.passkeys.enabled && authentication.passkeys.session_refresh_enabled;
    me.passkey_count = policy.passkey_count;
    me.passkey_reauth_enabled = passkey_refresh_enabled && policy.enabled;
    me.passkey_reauth_after_ms = policy
        .reauth_after_ms
        .min(authentication.session.passkey_max_age_ms);
    if let Some(session) = session {
        me.primary_auth_method = session.primary_auth_method.clone();
        let now = auth_now_ms();
        let deadlines = product_session_deadlines(
            authentication.session,
            policy,
            passkey_refresh_enabled,
            session,
            now,
        );
        me.passkey_reauth_due_at_ms = deadlines.passkey_due_at_ms;
        me.passkey_reauth_warn_at_ms = deadlines.passkey_warn_at_ms;
        me.passkey_reauth_required =
            deadlines.required_kind == Some(ProductSessionReauthKind::Passkey);
        me.primary_reauth_due_at_ms = Some(deadlines.primary_due_at_ms);
        me.primary_reauth_warn_at_ms = Some(deadlines.primary_warn_at_ms);
        me.session_idle_due_at_ms = deadlines.idle_due_at_ms;
        me.session_expires_at_ms = Some(session.expires_at_ms);
        me.session_server_now_ms = Some(now);
        me.session_reauth_kind = deadlines.required_kind;
    }
    me
}

pub fn product_session_policy_unavailable(error: anyhow::Error) -> Response {
    tracing::error!(%error, "product_session_policy_unavailable");
    (
        StatusCode::SERVICE_UNAVAILABLE,
        "session protection is temporarily unavailable",
    )
        .into_response()
}

pub async fn product_user_from_cookie(
    state: &ProductAuthState,
    headers: &HeaderMap,
) -> Option<crate::store::ProductUser> {
    product_user_from_store_cookie(state.store.as_ref()?, headers).await
}

pub async fn product_session_and_user_from_cookie(
    state: &ProductAuthState,
    headers: &HeaderMap,
) -> Option<(crate::store::ProductUserSession, crate::store::ProductUser)> {
    product_session_and_user_from_store_cookie(state.store.as_ref()?, headers).await
}

pub(super) async fn try_product_session_and_user_from_cookie(
    state: &ProductAuthState,
    headers: &HeaderMap,
) -> anyhow::Result<Option<(crate::store::ProductUserSession, crate::store::ProductUser)>> {
    let Some(store) = state.store.as_ref() else {
        return Ok(None);
    };
    session_and_user_with_reads(&store.control_reads(), headers).await
}

#[cfg(test)]
pub async fn resolve_product_principal(
    product_auth_enabled: bool,
    store: Option<&Store>,
    hub: &Hub,
    headers: &HeaderMap,
) -> Option<ProductPrincipal> {
    resolve_product_request_principal(product_auth_enabled, store, hub, headers)
        .await
        .map(|(principal, _)| principal)
}

pub async fn resolve_product_api_request_principal(
    state: ProductRequestAuth<'_>,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
) -> Result<Option<AuthenticatedProductRequest>, StatusCode> {
    if !state.product_auth_enabled {
        return Ok(Some(AuthenticatedProductRequest {
            principal: crate::product_auth::local_product_principal(),
            caller: crate::prompt_origin::RequestCaller::Person,
            cookie_session: None,
            device_identity: None,
            permissions: None,
        }));
    }
    let bearer = crate::product_auth::bearer_token(headers);
    if bearer.as_deref().is_some_and(|token| {
        token.starts_with(crate::client_auth::ACCESS_TOKEN_PREFIX)
            || token.starts_with(crate::client_auth::AUTOMATION_ACCESS_TOKEN_PREFIX)
    }) {
        let path_and_query = uri
            .path_and_query()
            .map_or(uri.path(), axum::http::uri::PathAndQuery::as_str);
        let identity = state
            .device_access
            .authenticate(headers, method, path_and_query, auth_now_ms())
            .map_err(|error| {
                tracing::info!(%error, "device_access_rejected");
                StatusCode::UNAUTHORIZED
            })?
            .ok_or(StatusCode::UNAUTHORIZED)?;
        if identity.is_automation()
            && (!state.product_authentication.automation.enabled
                || !automation_route_allowed(&identity, method, uri.path()))
        {
            tracing::info!(
                credential_id = identity.device_id,
                method = %method,
                path = uri.path(),
                "automation_access_scope_rejected"
            );
            return Err(StatusCode::UNAUTHORIZED);
        }
        let Some(store) = state.store else {
            return Ok(None);
        };
        let reads = store.control_reads();
        let user = reads
            .user_by_id(&identity.user_id)
            .await
            .map_err(|error| {
                tracing::error!(%error, "device_access_user_lookup");
                StatusCode::SERVICE_UNAVAILABLE
            })?
            .filter(|user| user.disabled_at_ms.is_none());
        let Some(user) = user else {
            state.device_access.revoke_device(&identity.device_id);
            return Ok(None);
        };
        if !identity.is_automation() {
            let active = reads
                .list_user_devices_for_user(&identity.user_id)
                .await
                .map_err(|error| {
                    tracing::warn!(%error, "device_access_device_lookup_unavailable");
                    StatusCode::SERVICE_UNAVAILABLE
                })?
                .into_iter()
                .any(|device| device.id == identity.device_id && device.revoked_at_ms.is_none());
            if !active {
                state.device_access.revoke_device(&identity.device_id);
                return Ok(None);
            }
            let store = store.clone();
            let device_id = identity.device_id.clone();
            tokio::spawn(async move {
                let _ = store
                    .touch_user_device_last_used(&device_id, auth_now_ms())
                    .await;
            });
        }
        let caller = if identity.is_automation() {
            crate::prompt_origin::RequestCaller::Automation
        } else {
            crate::prompt_origin::RequestCaller::Person
        };
        return AuthenticatedProductRequest {
            principal: product_principal(state.hub, &user),
            caller,
            cookie_session: None,
            device_identity: Some(identity),
            permissions: None,
        }
        .observe_permissions(state.hub)
        .map(Some)
        .map_err(|error| {
            tracing::debug!(?error, "device_access_permission_observation_rejected");
            StatusCode::UNAUTHORIZED
        });
    }
    resolve_request_with_reserved_reads(state.product_auth_enabled, state.store, state.hub, headers)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "product_auth_control_read_unavailable");
            StatusCode::SERVICE_UNAVAILABLE
        })?
        .map(|(principal, cookie_session)| {
            let caller = match cookie_session.as_ref() {
                Some(session) if session.principal_class == "human" => {
                    crate::prompt_origin::RequestCaller::Person
                }
                _ => crate::prompt_origin::RequestCaller::Automation,
            };
            AuthenticatedProductRequest {
                principal,
                caller,
                cookie_session,
                device_identity: None,
                permissions: None,
            }
            .observe_permissions(state.hub)
        })
        .transpose()
        .map_err(|error| {
            tracing::debug!(?error, "product_auth_permission_observation_rejected");
            StatusCode::UNAUTHORIZED
        })
}

pub async fn product_user_from_store_cookie(
    store: &Store,
    headers: &HeaderMap,
) -> Option<crate::store::ProductUser> {
    product_session_and_user_from_store_cookie(store, headers)
        .await
        .map(|(_, user)| user)
}

pub fn product_principal(hub: &Hub, user: &crate::store::ProductUser) -> ProductPrincipal {
    ProductPrincipal {
        user_id: user.id.clone(),
        username: user.username.clone(),
        role: permission_policy(hub).role_for(&user.username),
    }
}

pub async fn enforce_product_api_with_state(
    state: ProductApiEnforcement<'_>,
    peer: SocketAddr,
    mut request: axum::extract::Request,
    next: Next,
) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    if internal_machine_refresh(&method, &path, peer, request.headers()) {
        return next.run(request).await;
    }
    match classify_route(&method, &path) {
        RouteAuth::Public | RouteAuth::MetricsScrape => return next.run(request).await,
        RouteAuth::AdminViewer => {
            if let Err(status) = require_admin_role(
                state.hub,
                request.headers(),
                crate::admin::AdminRole::Viewer,
            ) {
                return status.into_response();
            }
            return next.run(request).await;
        }
        RouteAuth::AdminOperator => {
            if let Err(status) = require_admin_role(
                state.hub,
                request.headers(),
                crate::admin::AdminRole::Operator,
            ) {
                return status.into_response();
            }
            if matches!(method, Method::POST | Method::PUT | Method::DELETE)
                && let Some(rejected) =
                    reject_bad_origin(request.headers(), peer, state.public_origins)
            {
                return rejected;
            }
            return next.run(request).await;
        }
        RouteAuth::AdminOwner => {
            if let Err(status) =
                require_admin_role(state.hub, request.headers(), crate::admin::AdminRole::Owner)
            {
                return status.into_response();
            }
            if matches!(method, Method::POST | Method::PUT | Method::DELETE)
                && let Some(rejected) =
                    reject_bad_origin(request.headers(), peer, state.public_origins)
            {
                return rejected;
            }
            return next.run(request).await;
        }
        RouteAuth::ProductOrAdminOperator
            if require_admin_role(
                state.hub,
                request.headers(),
                crate::admin::AdminRole::Operator,
            )
            .is_ok() =>
        {
            if matches!(method, Method::POST | Method::PUT | Method::DELETE)
                && crate::product_auth::bearer_token(request.headers()).is_none()
                && let Some(rejected) =
                    reject_bad_origin(request.headers(), peer, state.public_origins)
            {
                return rejected;
            }
            return next.run(request).await;
        }
        _ => {}
    }
    let resolved = match resolve_product_api_request_principal(
        state.auth(),
        &method,
        request.uri(),
        request.headers(),
    )
    .await
    {
        Ok(resolved) => resolved,
        Err(status) => return status.into_response(),
    };
    let Some(authenticated) = resolved else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let principal = authenticated.principal.clone();
    let cookie_session = authenticated.cookie_session.clone();
    // Let the WebSocket handler report an expired product session over the
    // authenticated protocol before closing with 4001. Rejecting the HTTP
    // upgrade here surfaces as an opaque 1006 in browsers and is
    // indistinguishable from a network outage. `handle_ws` performs the same
    // freshness check before sending any bootstrap or session data.
    if enforce_product_session_freshness_before_dispatch(&path)
        && let (Some(store), Some(session)) = (state.store, cookie_session.as_ref())
        && let Err(response) =
            ensure_request_product_session_fresh(store, session, state.product_authentication).await
    {
        return response;
    }
    let via_cookie = state.product_auth_enabled
        && crate::product_auth::user_cookie_token(request.headers()).is_some()
        && crate::product_auth::bearer_token(request.headers()).is_none();
    if via_cookie
        && (path == "/ws" || matches!(method, Method::POST | Method::PUT | Method::DELETE))
        && let Some(rejected) = reject_bad_origin(request.headers(), peer, state.public_origins)
    {
        return rejected;
    }
    match classify_route(&method, &path) {
        RouteAuth::ProductOperator | RouteAuth::ProductOrAdminOperator
            if !principal.role.at_least(crate::admin::AdminRole::Operator) =>
        {
            return StatusCode::FORBIDDEN.into_response();
        }
        RouteAuth::ProductOperator if creates_session(&method, &path) => {
            if let Some(reason) = state.hub.every_session_held() {
                return (StatusCode::SERVICE_UNAVAILABLE, reason).into_response();
            }
        }
        RouteAuth::ProductSessionSee | RouteAuth::ProductSessionMutate => {
            if let Err(status) = authorize_session_route(state.hub, &principal, &method, &path) {
                return session_refusal(state.hub, status, &path);
            }
            if matches!(
                classify_route(&method, &path),
                RouteAuth::ProductSessionMutate
            ) && let Some(raw) = session_id_from_path(&path)
                && let Ok(id) = percent_encoding::percent_decode_str(raw).decode_utf8()
                && let Err(error) = state.hub.ensure_resident(&id, "http_mutation").await
            {
                tracing::warn!(%error, "session mutation hydration failed");
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            }
        }
        _ => {}
    }
    request.extensions_mut().insert(authenticated);
    next.run(request).await
}

pub fn enforce_product_session_freshness_before_dispatch(path: &str) -> bool {
    path != "/ws"
}

pub async fn issue_product_session(
    state: &ProductAuthState,
    store: &Store,
    user: &crate::store::ProductUser,
    headers: &HeaderMap,
    auth_method: &str,
    external_identity: Option<&crate::oidc::VerifiedIdentity>,
) -> Response {
    let previous_token_hash = crate::product_auth::user_cookie_token(headers)
        .map(|token| crate::admin::hex_sha256(token.as_bytes()));
    let previous_session = if let Some(token_hash) = previous_token_hash.as_deref() {
        match store.user_session_by_token_hash(token_hash).await {
            Ok(session) => session,
            Err(error) => {
                return (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response();
            }
        }
    } else {
        None
    };
    if let Some(previous) = previous_session.as_ref()
        && let Some(rejected) =
            validate_previous_session(previous, user, auth_method, external_identity)
    {
        return rejected;
    }
    let password_login = auth_method == crate::auth_plugins::PASSWORD_LOGIN_METHOD;
    if password_login != external_identity.is_none() {
        tracing::error!(auth_method, "product session identity binding mismatch");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    if let Some(rejected) =
        validate_external_identity_for_session(state, auth_method, external_identity)
    {
        return rejected;
    }
    let token = match crate::product_auth::new_session_token() {
        Ok(token) => token,
        Err(error) => {
            return (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response();
        }
    };
    let now = auth_now_ms();
    let primary_authenticated_at_ms = resolve_primary_authenticated_at_ms(external_identity, now);
    let session_ttl_ms = state.product_authentication.session.primary_max_age_ms;
    let session_id = match previous_session.as_ref() {
        Some(previous) => previous.session_id.clone(),
        None => match crate::product_auth::new_user_id() {
            Ok(session_id) => session_id,
            Err(error) => {
                return (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response();
            }
        },
    };
    let session = crate::store::ProductUserSession {
        token_hash: crate::admin::hex_sha256(token.as_bytes()),
        session_id,
        user_id: user.id.clone(),
        client_kind: previous_session.as_ref().map_or_else(
            || "browser".to_owned(),
            |session| session.client_kind.clone(),
        ),
        principal_class: "human".to_owned(),
        created_at_ms: now,
        expires_at_ms: now.saturating_add(session_ttl_ms),
        last_seen_at_ms: now,
        user_agent: headers
            .get(header::USER_AGENT)
            .and_then(|value| value.to_str().ok())
            .map(ToOwned::to_owned),
        passkey_verified_at_ms: None,
        primary_authenticated_at_ms,
        primary_auth_method: Some(auth_method.to_owned()),
        revoked_at_ms: None,
        revoke_reason: None,
        auth_provider_id: (auth_method != crate::auth_plugins::PASSWORD_LOGIN_METHOD)
            .then(|| auth_method.to_owned()),
        auth_issuer: external_identity.map(|identity| identity.issuer.clone()),
        auth_subject: external_identity.map(|identity| identity.subject.clone()),
        auth_sid: external_identity.and_then(|identity| identity.session_id.clone()),
        id_token_ciphertext: previous_session
            .as_ref()
            .and_then(|session| session.id_token_ciphertext.clone()),
    };
    let persisted = if let (Some(previous), Some(previous_token_hash)) =
        (previous_session.as_ref(), previous_token_hash.as_deref())
    {
        debug_assert_eq!(previous.user_id, session.user_id);
        store
            .replace_user_session(previous_token_hash, &session)
            .await
            .map(|()| None)
    } else {
        store
            .admit_user_session(
                &session,
                state
                    .product_authentication
                    .capacity
                    .signed_in_sessions_per_user,
                state.product_authentication.capacity.enforcement
                    == crate::auth_plugins::CapacityEnforcement::Enforce,
                state.product_authentication.capacity.single_session_mode
                    == crate::auth_plugins::SingleSessionMode::NewestWins,
            )
            .await
            .map(Some)
    };
    let admission = match persisted {
        Ok(admission) => admission,
        Err(error) => {
            return (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response();
        }
    };
    match admission {
        Some(crate::store::ProductSessionAdmission::CapacityFull {
            active_sessions,
            limit,
        }) => {
            return (
                StatusCode::CONFLICT,
                Json(serde_json::json!({
                    "code": "signed_in_session_capacity_full",
                    "active": active_sessions,
                    "limit": limit,
                    "retryable": true,
                })),
            )
                .into_response();
        }
        Some(crate::store::ProductSessionAdmission::Admitted {
            observed_overflow,
            revoked_session_ids,
            ..
        }) => {
            if observed_overflow {
                tracing::warn!(
                    user_id = user.id,
                    "signed-in session capacity exceeded in observation mode"
                );
            }
            for revoked_session_id in revoked_session_ids {
                tracing::info!(
                    user_id = user.id,
                    session_id = revoked_session_id,
                    "product_session_replaced"
                );
            }
            state.capacity_runtime.notify_changed();
        }
        None => {}
    }
    if let Some(rejected) = reject_concurrently_revoked_session(
        state,
        store,
        auth_method,
        external_identity,
        &session.token_hash,
    )
    .await
    {
        return rejected;
    }
    let me = match product_me_for_user(
        Some(store),
        &state.hub,
        &state.product_authentication,
        user,
        Some(&session),
    )
    .await
    {
        Ok(me) => me,
        Err(error) => return product_session_policy_unavailable(error),
    };
    (
        [(
            header::SET_COOKIE,
            crate::product_auth::session_cookie(
                &token,
                crate::product_auth::request_is_https(headers),
                session_ttl_ms / 1_000,
            ),
        )],
        Json(me),
    )
        .into_response()
}

pub async fn api_auth_logout(
    State(state): State<ProductAuthState>,
    peer: ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    request: Option<Json<LogoutRequest>>,
) -> Response {
    let peer = peer_addr(peer);
    if crate::product_auth::user_cookie_token(&headers).is_some()
        && let Some(rejected) = reject_bad_origin(&headers, peer, &state.public_origins)
    {
        return rejected;
    }
    let request = request.map_or_else(LogoutRequest::default, |Json(request)| request);
    let secure = crate::product_auth::request_is_https(&headers);
    let Some(store) = state.store.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "authentication storage is unavailable",
        )
            .into_response();
    };
    let Some(token) = crate::product_auth::user_cookie_token(&headers) else {
        return (
            [(
                header::SET_COOKIE,
                crate::product_auth::clear_session_cookie(secure),
            )],
            Json(serde_json::json!({
                "ok": true,
                "scope": request.scope,
                "revoked_sessions": 0,
                "provider_logout_url": null,
            })),
        )
            .into_response();
    };
    let session = match store
        .user_session_by_token_hash(&crate::admin::hex_sha256(token.as_bytes()))
        .await
    {
        Ok(session) => session,
        Err(error) => {
            tracing::error!(%error, "product_logout_session_lookup_failed");
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                "authentication storage is unavailable",
            )
                .into_response();
        }
    };
    let Some(session) = session else {
        return (
            [(
                header::SET_COOKIE,
                crate::product_auth::clear_session_cookie(secure),
            )],
            Json(serde_json::json!({
                "ok": true,
                "scope": request.scope,
                "revoked_sessions": 0,
                "provider_logout_url": null,
            })),
        )
            .into_response();
    };
    let provider_id = session.auth_provider_id.as_deref();
    let offer_provider_logout = match state.product_authentication.logout.provider_logout {
        crate::auth_plugins::ProviderLogoutPolicy::Never => false,
        crate::auth_plugins::ProviderLogoutPolicy::Offer => request.provider_logout,
        crate::auth_plugins::ProviderLogoutPolicy::Always => provider_id.is_some(),
    };
    let provider_logout_url = offer_provider_logout
        .then_some(provider_id)
        .flatten()
        .and_then(|provider_id| {
            oidc::provider_logout_location(&state, provider_id, peer, &headers)
        });
    let effective_scope =
        if provider_logout_url.is_some() && matches!(request.scope, LogoutScope::Current) {
            LogoutScope::Provider
        } else {
            request.scope
        };
    if matches!(effective_scope, LogoutScope::Provider | LogoutScope::All)
        && !product_session_has_recent_step_up(&session, auth_now_ms())
    {
        return (
            StatusCode::PRECONDITION_REQUIRED,
            "Recent login or Passkey verification required",
        )
            .into_response();
    }
    let revoked_sessions = match effective_scope {
        LogoutScope::Current => store
            .delete_user_session(&session.token_hash)
            .await
            .map(|()| 1),
        LogoutScope::All => store.delete_user_sessions_for_user(&session.user_id).await,
        LogoutScope::Provider => {
            let Some(provider_id) = provider_id else {
                return (
                    StatusCode::BAD_REQUEST,
                    "the current session does not belong to an external provider",
                )
                    .into_response();
            };
            store
                .revoke_user_sessions_for_provider(
                    &session.user_id,
                    provider_id,
                    "provider_logout",
                    auth_now_ms(),
                )
                .await
        }
    };
    let revoked_sessions = match revoked_sessions {
        Ok(revoked_sessions) => revoked_sessions,
        Err(error) => {
            tracing::error!(%error, "product_logout_failed");
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                "authentication storage is unavailable",
            )
                .into_response();
        }
    };
    if let Err(error) = store
        .remove_web_push_subscriptions_of_session(&session.session_id)
        .await
    {
        tracing::warn!(%error, "removing Web Push subscriptions at logout");
    }
    state.capacity_runtime.notify_changed();
    tracing::info!(
        user_id = session.user_id,
        ?effective_scope,
        revoked_sessions,
        provider_logout = provider_logout_url.is_some(),
        "product_logout"
    );
    (
        [(
            header::SET_COOKIE,
            crate::product_auth::clear_session_cookie(secure),
        )],
        Json(serde_json::json!({
            "ok": true,
            "scope": effective_scope,
            "revoked_sessions": revoked_sessions,
            "provider_logout_url": provider_logout_url,
        })),
    )
        .into_response()
}

pub async fn api_auth_logout_complete() -> Response {
    (
        StatusCode::SEE_OTHER,
        [
            (header::LOCATION, "/".to_owned()),
            (header::CACHE_CONTROL, "no-store".to_owned()),
        ],
    )
        .into_response()
}

pub async fn api_auth_oidc_backchannel_logout(
    State(state): State<ProductAuthState>,
    peer: ConnectInfo<SocketAddr>,
    uri: Uri,
    Form(request): Form<OidcBackchannelLogoutRequest>,
) -> Response {
    if !state.product_auth_enabled || !state.product_authentication.logout.backchannel_logout {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Some(provider_id) = authentication_provider_id(uri.path(), "backchannel-logout") else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(provider) = state.product_authentication.provider(provider_id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let source_ip = peer_addr(peer).ip().to_string();
    let rate_name = format!("oidc:logout:{provider_id}");
    apply_rate_limit(&state, &rate_name, &source_ip).await;
    let now_ms = auth_now_ms();
    let Some(verified) = provider
        .verify_logout_token(
            &request.logout_token,
            u64::try_from(now_ms.div_euclid(1_000)).unwrap_or_default(),
        )
        .await
    else {
        state.rate_limits.record_failure(&rate_name, &source_ip);
        tracing::warn!(provider_id, "oidc_backchannel_logout_rejected");
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Some(store) = state.store.as_ref() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let expires_at_ms = i64::try_from(verified.expires_at)
        .unwrap_or(i64::MAX)
        .saturating_mul(1_000);
    let _logout_guard = state.oidc_native_handoffs.logout_guard().await;
    state.oidc_native_handoffs.record_backchannel_logout(
        provider_id,
        &verified.issuer,
        verified.subject.as_deref(),
        verified.session_id.as_deref(),
        verified.issued_at,
    );
    match store
        .apply_oidc_backchannel_logout(
            provider_id,
            &verified.issuer,
            verified.subject.as_deref(),
            verified.session_id.as_deref(),
            &verified.token_id,
            expires_at_ms,
            now_ms,
        )
        .await
    {
        Ok(crate::store::OidcBackchannelLogout::Applied { revoked_sessions }) => {
            state.rate_limits.reset(&rate_name, &source_ip);
            state.capacity_runtime.notify_changed();
            tracing::info!(
                provider_id,
                issued_at = verified.issued_at,
                revoked_sessions,
                "oidc_backchannel_logout_applied"
            );
            StatusCode::OK.into_response()
        }
        Ok(crate::store::OidcBackchannelLogout::Replay) => {
            state.rate_limits.record_failure(&rate_name, &source_ip);
            tracing::warn!(provider_id, "oidc_backchannel_logout_replay");
            StatusCode::BAD_REQUEST.into_response()
        }
        Err(error) => {
            tracing::error!(provider_id, %error, "oidc_backchannel_logout_failed");
            StatusCode::SERVICE_UNAVAILABLE.into_response()
        }
    }
}

pub async fn api_auth_me(
    State(state): State<ProductAuthState>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    if !state.product_auth_enabled {
        return Json(serde_json::json!({
            "account": "local",
            "user_id": crate::product_auth::local_product_principal().user_id,
            "role": "owner",
            "auth_enabled": false,
        }))
        .into_response();
    }
    let authenticated = match authenticated {
        Some(Extension(authenticated)) => authenticated,
        None => match resolve_product_api_request_principal(
            ProductRequestAuth::from(&state),
            &method,
            &uri,
            &headers,
        )
        .await
        {
            Ok(Some(authenticated)) => authenticated,
            Ok(None) => return StatusCode::UNAUTHORIZED.into_response(),
            Err(status) => return status.into_response(),
        },
    };
    let principal = authenticated.principal;
    let cookie_session = authenticated.cookie_session;
    let user = match state.store.as_ref() {
        Some(store) => match store.user_by_id(&principal.user_id).await {
            Ok(user) => user,
            Err(error) => return product_session_policy_unavailable(error),
        },
        None => None,
    };
    match user {
        Some(user) => match product_me_for_user(
            state.store.as_ref(),
            &state.hub,
            &state.product_authentication,
            &user,
            cookie_session.as_ref(),
        )
        .await
        {
            Ok(me) => no_store_json(StatusCode::OK, me),
            Err(error) => product_session_policy_unavailable(error),
        },
        None => {
            let mut me = product_me(&state.hub, &principal.username);
            me.user_id = Some(principal.user_id);
            no_store_json(StatusCode::OK, me)
        }
    }
}

fn validate_previous_session(
    previous: &crate::store::ProductUserSession,
    user: &crate::store::ProductUser,
    auth_method: &str,
    external_identity: Option<&crate::oidc::VerifiedIdentity>,
) -> Option<Response> {
    if previous.user_id != user.id {
        return Some(
            (
                StatusCode::CONFLICT,
                "Sign out before changing the account for this browser session.",
            )
                .into_response(),
        );
    }
    if previous
        .primary_auth_method
        .as_deref()
        .is_some_and(|method| method != auth_method)
    {
        return Some(
            (
                StatusCode::CONFLICT,
                "Sign out before switching this browser session's sign-in method.",
            )
                .into_response(),
        );
    }
    if let Some(identity) = external_identity
        && (previous
            .auth_issuer
            .as_deref()
            .is_some_and(|issuer| issuer != identity.issuer)
            || previous
                .auth_subject
                .as_deref()
                .is_some_and(|subject| subject != identity.subject))
    {
        return Some(
            (
                StatusCode::CONFLICT,
                "Sign out before changing this browser session's external identity.",
            )
                .into_response(),
        );
    }
    None
}

fn validate_external_identity_for_session(
    state: &ProductAuthState,
    auth_method: &str,
    external_identity: Option<&crate::oidc::VerifiedIdentity>,
) -> Option<Response> {
    let identity = external_identity?;
    let Some(provider) = state.product_authentication.provider(auth_method) else {
        return Some(StatusCode::UNAUTHORIZED.into_response());
    };
    if !provider.accepts_identity(identity) {
        tracing::warn!(auth_method, "product session external identity mismatch");
        return Some(StatusCode::UNAUTHORIZED.into_response());
    }
    if state
        .oidc_native_handoffs
        .is_identity_revoked(auth_method, identity)
    {
        tracing::info!(auth_method, "product session external identity revoked");
        return Some(StatusCode::UNAUTHORIZED.into_response());
    }
    None
}

fn resolve_primary_authenticated_at_ms(
    external_identity: Option<&crate::oidc::VerifiedIdentity>,
    now: i64,
) -> i64 {
    let Some(identity) = external_identity else {
        return now;
    };
    match identity
        .authenticated_at
        .and_then(|secs| i64::try_from(secs).ok())
        .and_then(|secs| secs.checked_mul(1_000))
    {
        Some(auth_time_ms)
            if auth_time_ms <= now.saturating_add(60_000)
                && auth_time_ms.saturating_add(PASSKEY_MANAGEMENT_STEP_UP_MAX_AGE_MS) > now =>
        {
            auth_time_ms.min(now)
        }
        _ => now.saturating_sub(PASSKEY_MANAGEMENT_STEP_UP_MAX_AGE_MS),
    }
}

async fn reject_concurrently_revoked_session(
    state: &ProductAuthState,
    store: &Store,
    auth_method: &str,
    external_identity: Option<&crate::oidc::VerifiedIdentity>,
    token_hash: &str,
) -> Option<Response> {
    let identity = external_identity?;
    if !state
        .oidc_native_handoffs
        .is_identity_revoked(auth_method, identity)
    {
        return None;
    }
    let _ = store.delete_user_session(token_hash).await;
    state.capacity_runtime.notify_changed();
    tracing::info!(
        auth_method,
        "product session revoked by concurrent back-channel logout"
    );
    Some(StatusCode::UNAUTHORIZED.into_response())
}

pub fn product_session_has_recent_step_up(
    session: &crate::store::ProductUserSession,
    now_ms: i64,
) -> bool {
    let verified_at = match session.passkey_verified_at_ms {
        Some(verified_at) => verified_at,
        None if session.auth_provider_id.is_some() => session.primary_authenticated_at_ms,
        None => session.created_at_ms,
    };
    verified_at <= now_ms.saturating_add(60_000)
        && verified_at.saturating_add(PASSKEY_MANAGEMENT_STEP_UP_MAX_AGE_MS) > now_ms
}

pub fn product_machine_is_visible(
    machine: &crate::store::MachineRecord,
    product_auth_enabled: bool,
) -> bool {
    !machine.revoked && (!product_auth_enabled || machine.fingerprint.is_some())
}

pub fn product_session_owner(
    product_auth_enabled: bool,
    principal: &ProductPrincipal,
) -> Option<crate::supervisor::SessionOwner<'_>> {
    product_auth_enabled.then_some(crate::supervisor::SessionOwner {
        user_id: &principal.user_id,
        username: Some(&principal.username),
    })
}

pub fn product_auth_deadline_instant(due_at_ms: i64) -> tokio::time::Instant {
    const MAX_DELAY_MS: u64 = 91 * 24 * 60 * 60 * 1_000;
    let delay_ms = (due_at_ms.saturating_sub(auth_now_ms()).max(1) as u64).min(MAX_DELAY_MS);
    tokio::time::Instant::now() + std::time::Duration::from_millis(delay_ms)
}

pub async fn product_auth_session_message_for(
    store: Option<&Store>,
    hub: &Hub,
    product_authentication: &crate::auth_plugins::ProductAuthentication,
    cookie_token: &str,
) -> Option<ProductAuthSessionSnapshot> {
    try_product_auth_session_message_for(store, hub, product_authentication, cookie_token)
        .await
        .ok()
        .flatten()
}

pub async fn try_product_auth_session_message_for(
    store: Option<&Store>,
    hub: &Hub,
    product_authentication: &crate::auth_plugins::ProductAuthentication,
    cookie_token: &str,
) -> anyhow::Result<Option<ProductAuthSessionSnapshot>> {
    let Some(store) = store else { return Ok(None) };
    let reads = store.control_reads();
    let Some((session, user)) = session_for_token(&reads, cookie_token).await? else {
        return Ok(None);
    };
    let user_id = user.id.clone();
    let me = me_with_reads(
        Some(&reads),
        hub,
        product_authentication,
        &user,
        Some(&session),
    )
    .await?;
    let valid = me.session_reauth_kind.is_none();
    let next_due_at_ms = [
        me.primary_reauth_due_at_ms,
        me.passkey_reauth_due_at_ms,
        me.session_idle_due_at_ms,
    ]
    .into_iter()
    .flatten()
    .min()
    .context("missing authentication deadline")?;
    let session = serde_json::to_value(me)?;
    Ok(Some(ProductAuthSessionSnapshot {
        message: Outbound::AuthSession { session },
        valid,
        user_id,
        next_due_at_ms,
    }))
}

pub async fn principal_still_valid_for(
    state: ProductRequestAuth<'_>,
    via_cookie: bool,
    cookie_token: Option<&str>,
    bearer: Option<&str>,
    device_identity: Option<&crate::client_auth::DeviceAccessIdentity>,
    expected: &ProductPrincipal,
) -> bool {
    try_principal_still_valid_for(
        state,
        via_cookie,
        cookie_token,
        bearer,
        device_identity,
        expected,
    )
    .await
    .unwrap_or(false)
}

pub async fn try_principal_still_valid_for(
    state: ProductRequestAuth<'_>,
    via_cookie: bool,
    cookie_token: Option<&str>,
    bearer: Option<&str>,
    device_identity: Option<&crate::client_auth::DeviceAccessIdentity>,
    expected: &ProductPrincipal,
) -> anyhow::Result<bool> {
    if !state.product_auth_enabled {
        return Ok(true);
    }
    let Some(store) = state.store else {
        return Ok(false);
    };
    let reads = store.control_reads();
    let current = if let Some(identity) = device_identity {
        let Some(token) = bearer else {
            return Ok(false);
        };
        if !state
            .device_access
            .token_still_valid(token, identity, auth_now_ms())
        {
            return Ok(false);
        }
        if !identity.is_automation()
            && !reads
                .list_user_devices_for_user(&identity.user_id)
                .await?
                .iter()
                .any(|device| device.id == identity.device_id && device.revoked_at_ms.is_none())
        {
            state.device_access.revoke_device(&identity.device_id);
            return Ok(false);
        }
        match reads.user_by_id(&identity.user_id).await? {
            Some(user) if user.disabled_at_ms.is_none() => {
                Some(product_principal(state.hub, &user))
            }
            _ => None,
        }
    } else if via_cookie {
        let Some(token) = cookie_token else {
            return Ok(false);
        };
        // The socket already pins the expected identity. Fetch independent
        // facts concurrently and require the session to match that identity.
        let hash = crate::admin::hex_sha256(token.as_bytes());
        let user_reads = store.control_reads();
        let policy_reads = store.control_reads();
        let (session, user, policy) = tokio::try_join!(
            reads.user_session_by_token_hash(&hash),
            user_reads.user_by_id(&expected.user_id),
            policy_reads.user_passkey_policy(&expected.user_id)
        )?;
        let (Some(session), Some(user), Some(policy)) = (session, user, policy) else {
            return Ok(false);
        };
        let auth = state.product_authentication;
        let now = auth_now_ms();
        if session.user_id != expected.user_id
            || session.expires_at_ms <= now
            || user.disabled_at_ms.is_some()
            || product_session_deadlines(
                auth.session,
                &policy,
                auth.passkeys.enabled && auth.passkeys.session_refresh_enabled,
                &session,
                now,
            )
            .required_kind
            .is_some()
        {
            return Ok(false);
        }
        Some(product_principal(state.hub, &user))
    } else if let Some(token) = bearer {
        bearer_with_reads(store, &reads, state.hub, token).await?
    } else {
        None
    };
    Ok(current.is_some_and(|principal| {
        principal.user_id == expected.user_id && !principal.username.is_empty()
    }))
}
