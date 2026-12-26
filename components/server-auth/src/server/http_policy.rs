//! Request policy shared by the HTTP handlers: route classification, origin
//! and rate checks, admin and product-user guards, session visibility and the
//! small auth persistence helpers.

use super::*;

pub fn registration_policy(hub: &Hub) -> crate::admin::RegistrationPolicy {
    crate::admin::RegistrationPolicy::from_setting(
        hub.settings_snapshot()
            .get(crate::admin::REGISTRATION_SETTING),
    )
}

pub fn permission_policy(hub: &Hub) -> crate::admin::PermissionPolicy {
    crate::admin::PermissionPolicy::from_setting(
        hub.settings_snapshot()
            .get(crate::admin::PERMISSIONS_SETTING),
    )
}

pub fn persist_admin_identities(hub: &Hub, identities: &crate::admin::AdminIdentities) {
    persist_admin_setting(hub, crate::admin::ADMIN_IDENTITIES_SETTING, identities);
}

pub fn persist_admin_setting(hub: &Hub, key: &str, value: &impl Serialize) {
    hub.set_setting(
        key.to_owned(),
        serde_json::to_value(value).unwrap_or_else(|_| serde_json::json!({})),
    );
}

pub async fn enrich_admin_status(
    store: Option<&Store>,
    identities: &crate::admin::AdminIdentities,
    mut status: crate::admin::AdminAuthStatus,
) -> crate::admin::AdminAuthStatus {
    let Some(account) = status.account.as_deref() else {
        return status;
    };
    let count = match store {
        Some(store) => store.count_admin_passkeys(account).await.unwrap_or(0),
        None => 0,
    };
    let policy = identities.passkey_policy(account, count);
    status.passkey_count = policy.passkey_count;
    status.passkey_reauth_enabled = policy.enabled;
    status.passkey_reauth_required = policy.reauth_eligible();
    status
}

pub fn auth_now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub fn peer_addr(ConnectInfo(peer): ConnectInfo<SocketAddr>) -> SocketAddr {
    peer
}

pub fn reject_bad_origin(
    headers: &HeaderMap,
    peer: SocketAddr,
    public_origins: &[String],
) -> Option<Response> {
    if crate::product_auth::origin_allowed(headers, peer, public_origins) {
        None
    } else {
        Some(StatusCode::FORBIDDEN.into_response())
    }
}

pub fn reject_insecure_admin(headers: &HeaderMap, peer: SocketAddr) -> Option<Response> {
    if !peer.ip().is_loopback() {
        return Some((StatusCode::FORBIDDEN, "admin login requires HTTPS").into_response());
    }
    if crate::product_auth::request_is_https(headers)
        || !crate::product_auth::has_forwarded_client_headers(headers)
    {
        return None;
    }
    Some((StatusCode::FORBIDDEN, "admin login requires HTTPS").into_response())
}

pub async fn apply_rate_limit(state: &ProductAuthState, username: &str, ip: &str) {
    if let Some(delay) = state.rate_limits.delay(username, ip) {
        tokio::time::sleep(delay).await;
    }
}

pub fn require_admin(
    state: &ProductAuthState,
    headers: &HeaderMap,
    minimum: crate::admin::AdminRole,
) -> Result<crate::admin::AdminPrincipal, StatusCode> {
    require_admin_role(&state.hub, headers, minimum)
}

pub fn require_admin_role(
    hub: &Hub,
    headers: &HeaderMap,
    minimum: crate::admin::AdminRole,
) -> Result<crate::admin::AdminPrincipal, StatusCode> {
    let Some(token) = crate::admin::cookie_token(headers) else {
        return Err(StatusCode::UNAUTHORIZED);
    };
    let Some(principal) = admin_identities(hub).principal(&token, auth_now_ms()) else {
        return Err(StatusCode::UNAUTHORIZED);
    };
    if principal.role.at_least(minimum) {
        Ok(principal)
    } else {
        Err(StatusCode::FORBIDDEN)
    }
}

fn is_draft_or_folder_route(path: &str) -> bool {
    path == "/api/drafts"
        || path.starts_with("/api/drafts/")
        || path == "/api/folders"
        || path.starts_with("/api/folders/")
        || path == "/api/trash/purge-plan"
        || path == "/api/pinned-docs"
        || path.starts_with("/api/pinned-docs/")
}

fn operator_diagnostics(path: &str) -> bool {
    matches!(
        path,
        "/api/metrics"
            | "/api/logs"
            | "/api/observability/incidents"
            | "/api/observability/overview"
            | "/api/observability/perf"
            | "/api/evals/exemplars"
            | "/api/evals/compare"
            | "/api/evals/drilldown"
            | "/api/evals/metric"
            | "/api/evals/overview"
            | "/api/evals/health"
            | "/api/evals/registry"
            | "/api/observability/ui-anomalies"
            | "/api/observability/signal-digest"
            | "/api/observability/signal-triage"
            | "/api/upgrades/overview"
    ) || path.starts_with("/api/logs/")
}

pub fn creates_session(method: &Method, path: &str) -> bool {
    matches!(path, "/api/sessions" | "/api/execution-sessions") && method == Method::POST
}

pub fn classify_route(method: &Method, path: &str) -> RouteAuth {
    if crate::store::machine_commands::ENABLED && path == crate::store::machine_commands::OWNER_PATH
    {
        return RouteAuth::Product;
    }
    if public_route(path) {
        return RouteAuth::Public;
    }
    if path == "/metrics" {
        return RouteAuth::MetricsScrape;
    }
    if path == "/api/telemetry/binding" || path.starts_with("/api/telemetry/binding/") {
        return RouteAuth::ProductOrAdminOperator;
    }
    if path == "/api/code/buffers"
        || path.starts_with("/api/code/buffers/")
        || path.starts_with("/api/code/buffer-synchronizations/")
        || path.starts_with("/api/code/navigations/")
    {
        return RouteAuth::ProductOperator;
    }
    if matches!(path, "/api/preferences" | "/api/cowboy-integration/skills")
        || path.starts_with("/api/preferences/")
        || path == "/api/superagent/activity"
    {
        return RouteAuth::Product;
    }
    if path.starts_with("/api/policy-profiles/")
        || path == "/api/agent-resources"
        || path == "/api/agents"
        || path.starts_with("/api/agents/")
    {
        return RouteAuth::ProductOperator;
    }
    if path == "/api/provider-accounts" || path.starts_with("/api/provider-accounts/") {
        return RouteAuth::ProductOperator;
    }
    // Standalone Machine browsers (chg-9c8gx3): owner product routes, like
    // the account browser routes, including the viewer upgrade.
    if matches!(path, "/api/browser-index" | "/api/browsers") || path.starts_with("/api/browsers/")
    {
        return RouteAuth::ProductOperator;
    }
    if is_draft_or_folder_route(path) {
        return if matches!(*method, Method::GET | Method::HEAD) {
            RouteAuth::Product
        } else {
            RouteAuth::ProductOperator
        };
    }
    if path == "/api/auth/tokens" {
        return if method == Method::POST {
            RouteAuth::ProductOperator
        } else {
            RouteAuth::Product
        };
    }
    if matches!(
        path,
        "/api/auth/automation/credentials" | "/api/cardea/v4/install"
    ) {
        return RouteAuth::ProductOperator;
    }
    if path == "/ws" || path.starts_with("/api/auth/tokens/") {
        return RouteAuth::Product;
    }
    if path == "/api/auth/sessions"
        || path.starts_with("/api/auth/sessions/")
        || path.starts_with("/api/auth/active-clients/")
    {
        return RouteAuth::Product;
    }
    if matches!(
        path,
        "/api/auth/device/authorizations"
            | "/api/auth/device/authorizations/inspect"
            | "/api/auth/device/authorizations/events"
            | "/api/auth/device/exchange"
            | "/api/auth/device/cardea"
            | "/api/auth/device/refresh"
    ) {
        return RouteAuth::Public;
    }
    if matches!(
        path,
        "/api/auth/device/authorizations/approve"
            | "/api/auth/device/authorizations/deny"
            | "/api/auth/devices"
    ) || path.starts_with("/api/auth/devices/")
    {
        return RouteAuth::Product;
    }
    if matches!(
        path,
        "/api/auth/passkeys/external/options"
            | "/api/auth/passkeys/external/complete"
            | "/api/auth/passkeys/external/fail"
    ) {
        return RouteAuth::Public;
    }
    if path.starts_with("/api/auth/passkeys") {
        return RouteAuth::Product;
    }
    if path.starts_with("/api/machine/") {
        return RouteAuth::Public;
    }
    // Refreshing republishes a Machine's read-only inventory. The Web and
    // Operators reach it signed in; host deployment checks reach it through
    // `internal_machine_refresh` before any principal is resolved.
    if method == Method::POST && machine_refresh_path(path) {
        return RouteAuth::ProductOrAdminOperator;
    }
    // Release transactions need a narrow, credential-free liveness signal on
    // both the Controller host and remote Machines. Keep the full inventory
    // protected; this endpoint exposes only connection state and the active
    // ACP generation required to prove a rollout.
    if method == Method::GET
        && path.starts_with("/api/machines/")
        && path.ends_with("/deployment-health")
    {
        return RouteAuth::Public;
    }
    if creates_session(method, path) {
        return RouteAuth::ProductOperator;
    }
    // Content-free durable-state counts of one Machine, for operators and AI
    // diagnosis. It exposes no Session, lineage or path.
    if matches!(*method, Method::GET | Method::HEAD)
        && path.starts_with("/api/machines/")
        && path.ends_with("/durable-state")
    {
        return RouteAuth::ProductOrAdminOperator;
    }
    if matches!(path, "/api/project-policies" | "/api/project-placements")
        || (path.starts_with("/api/machines/")
            && (path.ends_with("/projects") || path.ends_with("/project-policy")))
    {
        return if matches!(*method, Method::GET | Method::HEAD) {
            RouteAuth::Product
        } else {
            RouteAuth::ProductOperator
        };
    }
    if *method == Method::POST && path == "/api/cards/query" {
        return RouteAuth::Product;
    }
    if path == "/api/sessions/reconcile-project" {
        return RouteAuth::AdminOperator;
    }
    if path == "/api/artifacts" || path.starts_with("/api/artifacts/") {
        return RouteAuth::Product;
    }
    if session_id_from_path(path).is_some() {
        let card_read = *method == Method::POST
            && matches!(
                path.split('/').collect::<Vec<_>>().as_slice(),
                ["", "api", "sessions", _, "cards", "query"]
            );
        return if card_read || matches!(*method, Method::GET | Method::HEAD) {
            RouteAuth::ProductSessionSee
        } else {
            RouteAuth::ProductSessionMutate
        };
    }
    // Notification enrollment belongs to the signed-in product user. Leaving
    // these routes to the API fallback incorrectly requires an admin cookie.
    // Product authentication still enforces session freshness and mutation origin.
    if path == "/api/notifications/presence" {
        return RouteAuth::Product;
    }
    if (path == "/api/web-push/config" && matches!(*method, Method::GET | Method::HEAD))
        || (path == "/api/web-push/subscription" && matches!(*method, Method::PUT | Method::DELETE))
    {
        return RouteAuth::Product;
    }
    // Per-agent Tools defaults are a product Settings page. The API fallback
    // demanded an admin cookie, so every product user got 401. Saving a default
    // still requires the Owner role inside the handler.
    if path == "/api/agent-tools" || path.starts_with("/api/agent-tools/") {
        return if matches!(*method, Method::GET | Method::HEAD) {
            RouteAuth::Product
        } else {
            RouteAuth::ProductOperator
        };
    }
    // Document translation and review recognizers serve the signed-in product
    // reader. The API fallback demanded an admin cookie, so every product user
    // got 401 on every translated block. Translation spends only the owner's
    // own account; clearing the shared cache still requires an Operator.
    if is_translation_reader_route(path) || path == "/api/review-recognizers" {
        return RouteAuth::Product;
    }
    if path == "/api/doc-translation/cache" {
        return RouteAuth::ProductOperator;
    }
    if is_experiment_route(path) {
        return if matches!(*method, Method::GET | Method::HEAD) {
            RouteAuth::Product
        } else {
            RouteAuth::ProductOperator
        };
    }
    if let Some(auth) = classify_scoped_product_route(path, method) {
        return auth;
    }
    if is_simple_product_path(path) {
        return RouteAuth::Product;
    }
    // Manual and scheduled usage resets are driven from the product UI, so a
    // product operator must be able to reach them with the product cookie the
    // rest of that screen already uses. The legacy admin console keeps its own
    // path through the admin cookie.
    if path.starts_with("/api/usage/")
        && (path.ends_with("/reset")
            || path.ends_with("/reset/schedule")
            || (path.ends_with("/executor") && method == Method::PUT))
    {
        return RouteAuth::ProductOrAdminOperator;
    }
    if path.starts_with("/api/usage/") {
        return RouteAuth::Product;
    }
    if path.starts_with("/api/machines/") && path.ends_with("/maintenance") && method == Method::PUT
    {
        return RouteAuth::ProductOperator;
    }
    if path.starts_with("/api/machines/")
        && (path.ends_with("/events") || path.ends_with("/plugins"))
        && method == Method::GET
    {
        return RouteAuth::Product;
    }
    if path == "/api/machines/enrollment" {
        return RouteAuth::ProductOrAdminOperator;
    }
    if path.starts_with("/api/machines/") && path.ends_with("/revoke") {
        return RouteAuth::ProductOrAdminOperator;
    }
    if path.starts_with("/api/machines/")
        && (path.ends_with("/components/reconcile")
            || path.ends_with("/components/reconcile-one")
            || path.ends_with("/components/update-npm"))
    {
        return RouteAuth::AdminOperator;
    }
    if path.starts_with("/api/machines/") && path.contains("/providers/") {
        return RouteAuth::ProductOrAdminOperator;
    }
    if path.starts_with("/api/machines/") && path.contains("/plugins/") {
        return RouteAuth::ProductOrAdminOperator;
    }
    if path == "/api/plugins/catalog/refresh" {
        return RouteAuth::AdminOperator;
    }
    // Plugin RPC is a mutation surface: the Agent API catalog already requires
    // an Operator for the same command.
    if plugin_call_path(path) {
        return RouteAuth::ProductOperator;
    }
    if path == "/api/providers/catalog/refresh" {
        return RouteAuth::AdminOperator;
    }
    if provider_auth_path(path) {
        return RouteAuth::ProductOperator;
    }
    if operator_diagnostics(path) {
        return RouteAuth::ProductOrAdminOperator;
    }
    if is_public_auth_path(path) {
        return RouteAuth::Public;
    }
    if path == "/api/admin/permissions" || path.starts_with("/api/admin/accounts") {
        return if matches!(*method, Method::GET | Method::HEAD) {
            RouteAuth::AdminViewer
        } else {
            RouteAuth::AdminOwner
        };
    }
    if path.starts_with("/api/admin/users/") && path.ends_with("/password") {
        return RouteAuth::AdminOwner;
    }
    if path.starts_with("/api/admin/") {
        return if matches!(*method, Method::GET | Method::HEAD) {
            RouteAuth::AdminViewer
        } else {
            RouteAuth::AdminOperator
        };
    }
    if path.starts_with("/api/") {
        return RouteAuth::AdminOperator;
    }
    RouteAuth::Public
}

fn is_translation_reader_route(path: &str) -> bool {
    matches!(
        path,
        "/api/doc-translation/blocks"
            | "/api/doc-translation/cached"
            | "/api/doc-translation/stats"
    )
}

fn is_experiment_route(path: &str) -> bool {
    path == "/api/experiments" || path.starts_with("/api/experiments/")
}

fn is_simple_product_path(path: &str) -> bool {
    matches!(
        path,
        "/api/usage"
            | "/api/sync/dataset"
            | "/api/usage/logs"
            | "/api/workspaces"
            | "/api/execution-environments"
            | "/api/plugins"
            | "/api/providers"
            | "/api/machines"
            | "/api/session-maintenance"
            | "/api/observability/batches"
            | "/api/telemetry/v1/logs"
            | "/api/telemetry/v1/metrics"
            | "/api/telemetry/v1/traces"
            | "/api/telemetry/ui-logs"
    )
}

/// Closed product-scoped route classification for Cowboy Automations (`/api/automations/...`).
/// Matches ONLY mounted Automation routes; unknown subpaths fall through to
/// default-deny `AdminOperator`. Read endpoints accept any authenticated product
/// principal (owner-scoped in handler); mutations require `ProductOperator`
/// (with fresh step-up browser cookie verification enforced inside privileged handlers).
fn classify_automation_route(path: &str, method: &Method) -> Option<RouteAuth> {
    let rest = if path == "/api/automations" {
        ""
    } else {
        path.strip_prefix("/api/automations/")?
    };
    let segs: Vec<&str> = if rest.is_empty() {
        Vec::new()
    } else {
        rest.split('/').collect()
    };
    if segs.iter().any(|s| s.is_empty()) {
        return None;
    }
    match (method.as_str(), segs.as_slice()) {
        (
            "GET" | "HEAD",
            [] | ["triage"] | [_] | [_, "runs"] | [_, "runs", _] | [_, "intents", _],
        ) => Some(RouteAuth::Product),
        ("PUT", ["push-preferences"]) => Some(RouteAuth::ProductOperator),
        (
            "POST",
            [
                _,
                "stage" | "intents" | "challenges" | "approve" | "reject" | "pause" | "resume"
                | "archive" | "run-now",
            ]
            | [_, "runs", _, "seen" | "continue"],
        ) => Some(RouteAuth::ProductOperator),
        _ => None,
    }
}

fn classify_scoped_product_route(path: &str, method: &Method) -> Option<RouteAuth> {
    classify_automation_route(path, method)
        .or_else(|| classify_supply_route(path, method))
        .or_else(|| classify_admission_route(path, method))
}

/// Closed route classification for P10-C Admission Management endpoints
/// (`/api/admission/...`, `req-v2a106`, `req-v2a108`).
/// Unknown subpaths fall through to default-deny `AdminOperator`.
/// Owner-only endpoints additionally enforce `AdminRole::Owner` (and
/// `is_person()` / Cardea step-up for sovereign or widening actions) inside handlers.
fn classify_admission_route(path: &str, method: &Method) -> Option<RouteAuth> {
    let rest = path.strip_prefix("/api/admission/")?;
    let segs: Vec<&str> = rest.split('/').collect();
    if segs.iter().any(|s| s.is_empty()) {
        return None;
    }
    match (method.as_str(), segs.as_slice()) {
        ("GET" | "HEAD", ["grants", "visible"]) => Some(RouteAuth::Product),
        ("GET" | "HEAD", ["grants" | "profiles" | "metrics"])
        | ("GET" | "HEAD", ["profiles", _, _]) => Some(RouteAuth::ProductOperator),
        ("POST", ["grants"])
        | ("POST", ["grants", _, "revoke"])
        | ("PUT", ["profiles", _, _])
        | ("POST", ["profiles", _, _, "archive" | "bind"]) => Some(RouteAuth::ProductOperator),
        _ => None,
    }
}

/// Closed owner-only route classification for Model Supply endpoints (`/api/supply/...`).
/// Matches ONLY mounted Supply routes; unknown subpaths fall through to default-deny
/// `AdminOperator`. Handlers additionally require `AdminRole::Owner` and `is_person()`.
fn classify_supply_route(path: &str, method: &Method) -> Option<RouteAuth> {
    let rest = path.strip_prefix("/api/supply/")?;
    let segs: Vec<&str> = rest.split('/').collect();
    if segs.iter().any(|s| s.is_empty()) {
        return None;
    }
    match (method.as_str(), segs.as_slice()) {
        ("GET" | "HEAD", ["overview" | "passive-spend"]) => Some(RouteAuth::ProductOperator),
        ("POST", ["custom-endpoints" | "tool-grants" | "serving-host-pins"])
        | ("POST", ["tool-grants", _, "revoke"]) => Some(RouteAuth::ProductOperator),
        _ => None,
    }
}

fn is_public_auth_path(path: &str) -> bool {
    matches!(
        path,
        "/api/auth/setup"
            | "/api/auth/oidc/start"
            | "/api/auth/oidc/launch"
            | "/api/auth/oidc/callback"
            | "/api/auth/oidc/native/exchange"
            | "/api/auth/oidc/native/poll"
            | "/api/auth/oidc/native/events"
            | "/api/auth/oidc/native/cancel"
            | "/api/auth/oidc/native/complete"
            | "/api/auth/oidc/passkey/options"
            | "/api/auth/oidc/passkey/verify"
            | "/api/auth/logout"
            | "/api/auth/logout/complete"
            | "/api/admin/auth"
            | "/api/admin/auth/setup"
            | "/api/admin/auth/bootstrap"
            | "/api/admin/auth/login"
            | "/api/admin/auth/logout"
    ) || authentication_provider_id(path, "passkey/options").is_some()
        || authentication_provider_id(path, "passkey/verify").is_some()
        || authentication_provider_id(path, "start").is_some()
        || authentication_provider_id(path, "launch").is_some()
        || authentication_provider_id(path, "callback").is_some()
        || authentication_provider_id(path, "native/exchange").is_some()
        || authentication_provider_id(path, "native/poll").is_some()
        || authentication_provider_id(path, "native/events").is_some()
        || authentication_provider_id(path, "native/cancel").is_some()
        || authentication_provider_id(path, "backchannel-logout").is_some()
}

fn public_route(path: &str) -> bool {
    matches!(path, "/healthz" | "/version")
        || path.starts_with("/plugin-artifacts/")
        || path.starts_with("/provider-artifacts/")
        || !path.starts_with("/api/") && path != "/ws" && path != "/metrics"
}

pub fn plugin_call_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/api/plugins/") else {
        return false;
    };
    let mut segments = rest.split('/');
    let Some(plugin_id) = segments.next() else {
        return false;
    };
    crate::plugin_host::validate_plugin_id(plugin_id).is_ok()
        && segments.next() == Some("call")
        && segments.next().is_none()
}

pub fn session_id_from_path(path: &str) -> Option<&str> {
    for prefix in ["/api/sessions/", "/api/code/sessions/", "/api/history/"] {
        if let Some(rest) = path.strip_prefix(prefix) {
            let id = rest.split('/').next().unwrap_or_default();
            if !id.is_empty() && id != "reconcile-project" {
                return Some(id);
            }
        }
    }
    None
}

pub fn session_id_from_sync_state(state: &str) -> Option<&str> {
    state
        .strip_prefix("queue:")
        .or_else(|| state.strip_prefix("mobile-review:"))
        .filter(|id| !id.is_empty())
}

/// `/api/sessions/{id}/widgets/{widget}/interactions`,
/// `/api/sessions/{id}/widgets/{widget}/apps/{node}/messages` and every
/// `/api/sessions/{id}/mcp-apps/…` route: a signed view runs, calls tools and
/// confirms writes only for a person (docs/widget-apps-mcp.md §4).
fn human_only_session_route(path: &str) -> bool {
    let parts: Vec<&str> = path.trim_end_matches('/').split('/').collect();
    matches!(
        parts.as_slice(),
        ["", "api", "sessions", _, "pinned-docs"]
            | ["", "api", "sessions", _, "specs", "pin"]
            | ["", "api", "sessions", _, "widgets", _, "interactions"]
            | ["", "api", "sessions", _, "mcp-apps", ..]
            | ["", "api", "sessions", _, "queue", _, "wrap-up"]
            | [
                "",
                "api",
                "sessions",
                _,
                "widgets",
                _,
                "apps",
                _,
                "messages"
            ]
    )
}

pub fn automation_route_allowed(
    identity: &crate::client_auth::DeviceAccessIdentity,
    method: &Method,
    path: &str,
) -> bool {
    if !identity.is_automation() {
        return true;
    }
    if path == "/ws" {
        return identity.has_scope("websocket");
    }
    if matches!(*method, Method::GET | Method::HEAD)
        && identity.has_scope("api:read")
        && (matches!(path, "/api/auth/status" | "/api/auth/me")
            || (!path.starts_with("/api/auth/") && !path.starts_with("/api/admin/")))
    {
        return true;
    }
    // Human review pins, widget decisions and app messages speak for the
    // person who read them; no automation credential may author one.
    if human_only_session_route(path) {
        return false;
    }
    identity.has_scope("sessions:write")
        && ((method == Method::POST && matches!(path, "/api/sessions" | "/api/execution-sessions"))
            || session_id_from_path(path).is_some()
            || path == "/api/artifacts"
            || path.starts_with("/api/artifacts/"))
}

#[expect(
    clippy::result_large_err,
    reason = "HTTP rejection is an owned Axum response returned directly by its handler"
)]
pub async fn ensure_product_session_fresh(
    store: &Store,
    session: &crate::store::ProductUserSession,
    authentication: &crate::auth_plugins::ProductAuthentication,
) -> Result<(), Response> {
    ensure_session_fresh_with_reads(&store.primary_control_reads(), session, authentication).await
}

/// Request/WS admission only; login, renewal and other explicit policy
/// checks continue to use ensure_product_session_fresh's main-pool path.
#[expect(
    clippy::result_large_err,
    reason = "HTTP rejection is an owned Axum response returned directly by its handler"
)]
pub async fn ensure_request_product_session_fresh(
    store: &Store,
    session: &crate::store::ProductUserSession,
    authentication: &crate::auth_plugins::ProductAuthentication,
) -> Result<(), Response> {
    ensure_session_fresh_with_reads(&store.control_reads(), session, authentication).await
}

#[expect(
    clippy::result_large_err,
    reason = "HTTP rejection is an owned Axum response returned directly by its handler"
)]
async fn ensure_session_fresh_with_reads(
    reads: &crate::store::ControlReads<'_>,
    session: &crate::store::ProductUserSession,
    authentication: &crate::auth_plugins::ProductAuthentication,
) -> Result<(), Response> {
    let policy = reads
        .user_passkey_policy(&session.user_id)
        .await
        .map_err(|error| {
            tracing::error!(%error, user_id = session.user_id, "passkey_policy_lookup");
            StatusCode::SERVICE_UNAVAILABLE.into_response()
        })?;
    let policy = policy.unwrap_or(crate::passkey::PasskeyPolicy {
        enabled: false,
        reauth_after_ms: crate::passkey::DEFAULT_PASSKEY_REAUTH_AFTER_MS,
        last_step_up_at_ms: None,
        passkey_count: 0,
    });
    let deadlines = product_session_deadlines(
        authentication.session,
        &policy,
        authentication.passkeys.enabled && authentication.passkeys.session_refresh_enabled,
        session,
        auth_now_ms(),
    );
    if let Some(kind) = deadlines.required_kind {
        let kind = match kind {
            ProductSessionReauthKind::Passkey => "passkey",
            ProductSessionReauthKind::Primary => "primary",
        };
        Err((
            StatusCode::PRECONDITION_REQUIRED,
            Json(serde_json::json!({
                "code": "session_reauthentication_required",
                "kind": kind,
            })),
        )
            .into_response())
    } else {
        Ok(())
    }
}

/// Strict per-session visibility check: Automation run sessions are NEVER
/// exposed via the Owner-role `sees_every_session()` fast path and are visible
/// strictly to their exact `owner_user_id`.
#[must_use]
pub fn principal_can_see_session_meta(
    principal: &ProductPrincipal,
    meta: &crate::core::SessionMeta,
) -> bool {
    if meta
        .execution_binding
        .as_ref()
        .is_some_and(|b| b.automation_run().is_some())
    {
        return meta.owner_user_id.as_deref() == Some(principal.user_id.as_str());
    }
    principal.can_see(meta.owner_user_id.as_deref())
}

pub fn visible_session_ids(
    hub: &Hub,
    principal: &ProductPrincipal,
) -> std::collections::HashSet<String> {
    hub.session_list_filtered(|_| true)
        .into_iter()
        .filter(|meta| {
            // Exclude automation run sessions from ordinary human folders/lists
            // and enforce strict exact-owner isolation.
            meta.execution_binding
                .as_ref()
                .is_none_or(|b| b.automation_run().is_none())
                && principal_can_see_session_meta(principal, meta)
        })
        .map(|meta| meta.id)
        .collect()
}

pub fn session_is_visible(hub: &Hub, principal: &ProductPrincipal, session_id: &str) -> bool {
    hub.session_info(session_id)
        .is_some_and(|info| principal_can_see_session_meta(principal, &info.meta))
}

/// Ownership of the session a route names, on the identity its handler will
/// see. Axum percent-decodes `Path`, so authorizing the raw segment would let
/// `%73ess-5` miss here and reach handlers that trust this check. Only code
/// routes admit other IDs: they also address workspace contexts, which are not
/// Sessions and are authorized by `code_reads::Authority`.
pub fn authorize_session_route(
    hub: &Hub,
    principal: &ProductPrincipal,
    method: &Method,
    path: &str,
) -> Result<(), StatusCode> {
    let Some(raw) = session_id_from_path(path) else {
        return Ok(());
    };
    let session_id = percent_encoding::percent_decode_str(raw)
        .decode_utf8()
        .map_err(|_| StatusCode::NOT_FOUND)?;
    let Some(info) = hub.session_info(&session_id) else {
        let left_out = hub.left_out_row(&session_id);
        return if left_out.is_some_and(|meta| principal_can_see_session_meta(principal, &meta)) {
            Err(StatusCode::SERVICE_UNAVAILABLE)
        } else if path.starts_with("/api/code/sessions/") {
            Ok(())
        } else {
            Err(StatusCode::NOT_FOUND)
        };
    };
    let owner = info.meta.owner_user_id.as_deref();
    if !principal_can_see_session_meta(principal, &info.meta) {
        return Err(StatusCode::NOT_FOUND);
    }
    if matches!(
        classify_route(method, path),
        RouteAuth::ProductSessionMutate
    ) {
        if !principal.can_mutate(owner) {
            return Err(StatusCode::FORBIDDEN);
        }
        // It can be read, and its actor is not there to take anything.
        if hub.is_left_out(&session_id) {
            return Err(StatusCode::SERVICE_UNAVAILABLE);
        }
    }
    Ok(())
}

/// The answer to a refused request about a session. Only somebody who may see
/// the session gets `SERVICE_UNAVAILABLE`, so the reason tells nobody else that
/// it exists.
pub fn session_refusal(hub: &Hub, status: StatusCode, path: &str) -> Response {
    let reason = (status == StatusCode::SERVICE_UNAVAILABLE)
        .then(|| {
            let raw = session_id_from_path(path)?;
            let id = percent_encoding::percent_decode_str(raw).decode_utf8();
            hub.left_out_reason(&id.ok()?)
        })
        .flatten();
    match reason {
        Some(reason) => (status, reason).into_response(),
        None => status.into_response(),
    }
}

pub async fn hash_product_password(password: String) -> Result<String, String> {
    tokio::task::spawn_blocking(move || crate::product_auth::hash_password(&password))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

pub fn user_json(hub: &Hub, user: &crate::store::ProductUser) -> serde_json::Value {
    serde_json::json!({
        "id": user.id,
        "username": user.username,
        "created_at_ms": user.created_at_ms,
        "updated_at_ms": user.updated_at_ms,
        "disabled_at_ms": user.disabled_at_ms,
        "role": permission_policy(hub).role_for(&user.username),
    })
}

/// Whether nobody owns this instance yet. A Store that does not answer is an
/// error and never a new instance: otherwise whoever has the setup token could
/// become its owner.
pub async fn instance_needs_setup(state: &ProductAuthState) -> anyhow::Result<bool> {
    match durable_store(&state.store) {
        Some(store) => Ok(store.list_users().await?.is_empty()),
        None => Ok(true),
    }
}

pub fn authentication_provider_id<'a>(path: &'a str, suffix: &str) -> Option<&'a str> {
    let middle = path.strip_prefix("/api/auth/providers/")?;
    let provider_id = middle.strip_suffix(&format!("/{suffix}"))?;
    (!provider_id.is_empty()
        && !provider_id.contains('/')
        && provider_id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'))
    .then_some(provider_id)
}

#[expect(
    clippy::result_large_err,
    reason = "HTTP rejection is an owned Axum response returned directly by its handler"
)]
pub async fn require_product_user(
    state: &ProductAuthState,
    headers: &HeaderMap,
) -> Result<crate::store::ProductUser, Response> {
    product_user_from_cookie(state, headers)
        .await
        .ok_or_else(|| StatusCode::UNAUTHORIZED.into_response())
}

#[expect(
    clippy::result_large_err,
    reason = "HTTP rejection is an owned Axum response returned directly by its handler"
)]
pub async fn require_fresh_product_user(
    state: &ProductAuthState,
    headers: &HeaderMap,
) -> Result<crate::store::ProductUser, Response> {
    let Some(store) = state.store.as_ref() else {
        return Err(missing_store());
    };
    let Some((session, user)) = product_session_and_user_from_store_cookie(store, headers).await
    else {
        return Err(StatusCode::UNAUTHORIZED.into_response());
    };
    ensure_product_session_fresh(store, &session, &state.product_authentication).await?;
    Ok(user)
}

#[expect(
    clippy::result_large_err,
    reason = "HTTP rejection is an owned Axum response returned directly by its handler"
)]
pub async fn require_recent_product_user(
    state: &ProductAuthState,
    headers: &HeaderMap,
) -> Result<crate::store::ProductUser, Response> {
    let Some(store) = state.store.as_ref() else {
        return Err(missing_store());
    };
    let Some((session, user)) = product_session_and_user_from_store_cookie(store, headers).await
    else {
        return Err(StatusCode::UNAUTHORIZED.into_response());
    };
    ensure_product_session_fresh(store, &session, &state.product_authentication).await?;
    if !product_session_has_recent_step_up(&session, auth_now_ms()) {
        return Err((
            StatusCode::PRECONDITION_REQUIRED,
            "Recent login or Passkey verification required",
        )
            .into_response());
    }
    Ok(user)
}

pub async fn restore_external_passkey_ceremony(
    state: &ProductAuthState,
    transaction_id: &str,
) -> anyhow::Result<()> {
    if state.passkeys.external_record(transaction_id).is_ok() {
        return Ok(());
    }
    let transaction_hash = crate::passkey::external_transaction_hash(transaction_id)?;
    let store = state
        .store
        .as_ref()
        .context("product store is unavailable")?;
    let record = store
        .external_passkey_ceremony(&transaction_hash, auth_now_ms())
        .await?
        .context("external passkey ceremony expired")?;
    state.passkeys.restore_external_record(&record)
}

pub async fn persist_external_passkey_ceremony(
    state: &ProductAuthState,
    transaction_id: &str,
) -> anyhow::Result<()> {
    let store = state
        .store
        .as_ref()
        .context("product store is unavailable")?;
    let record = state.passkeys.external_record(transaction_id)?;
    store.upsert_external_passkey_ceremony(&record).await
}

pub fn external_passkey_error_response(error: &anyhow::Error) -> Response {
    let detail = error.to_string();
    let (status, code, message) = if detail.contains("expired") {
        (
            StatusCode::GONE,
            "passkey_transaction_expired",
            "Passkey verification expired. Try again.",
        )
    } else if detail.contains("session mismatch") {
        (
            StatusCode::UNAUTHORIZED,
            "passkey_session_changed",
            "This Matrix session changed. Start Passkey verification again.",
        )
    } else if detail.contains("PKCE mismatch") {
        (
            StatusCode::BAD_REQUEST,
            "passkey_transaction_mismatch",
            "Passkey verification could not be matched to this request.",
        )
    } else if detail.contains("unavailable") || detail.contains("type mismatch") {
        (
            StatusCode::CONFLICT,
            "passkey_transaction_unavailable",
            "Passkey verification is no longer active. Try again.",
        )
    } else {
        (
            StatusCode::BAD_REQUEST,
            "passkey_transaction_invalid",
            "Passkey verification did not complete. Try again.",
        )
    };
    tracing::info!(%error, code, "external_passkey_transaction_rejected");
    (
        status,
        Json(serde_json::json!({
            "code": code,
            "message": message,
        })),
    )
        .into_response()
}

#[cfg(test)]
pub async fn persist_fixture_device(store: &Store, user: &str, device: &str, public: &str) {
    let now = auth_now_ms();
    store
        .insert_user_device(
            &crate::store::ProductDevice {
                id: device.into(),
                user_id: user.into(),
                name: "fixture".into(),
                public_key: public.into(),
                created_at_ms: now,
                last_used_at_ms: Some(now),
                revoked_at_ms: None,
            },
            &crate::store::ProductDeviceRefreshToken {
                token_hash: format!("fixture-{device}"),
                device_id: device.into(),
                family_id: device.into(),
                created_at_ms: now,
                expires_at_ms: now + 60000,
                used_at_ms: None,
                revoked_at_ms: Some(now),
            },
        )
        .await
        .unwrap();
}

pub fn refresh_bearer(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    let token = value
        .strip_prefix("Bearer ")
        .or_else(|| value.strip_prefix("bearer "))?
        .trim();
    token
        .starts_with(crate::client_auth::REFRESH_TOKEN_PREFIX)
        .then(|| token.to_owned())
}

pub async fn revoke_replayed_device(
    state: &ProductAuthState,
    store: &Store,
    device_id: &str,
    now: i64,
) {
    if let Err(error) = store.revoke_user_device(device_id, now).await {
        tracing::error!(%error, device_id, "device_replay_revoke_failed");
    }
    state.device_access.revoke_device(device_id);
}

pub fn session_public_json(
    session: crate::store::ProductUserSession,
    current_session_id: Option<&str>,
) -> serde_json::Value {
    serde_json::json!({
        "id": session.session_id,
        "current": current_session_id.is_some_and(|id| id == session.session_id),
        "client_kind": session.client_kind,
        "principal_class": session.principal_class,
        "created_at_ms": session.created_at_ms,
        "expires_at_ms": session.expires_at_ms,
        "last_seen_at_ms": session.last_seen_at_ms,
        "user_agent": session.user_agent,
        "primary_auth_method": session.primary_auth_method,
        "provider_id": session.auth_provider_id,
    })
}

pub fn token_public_json(token: &crate::store::ProductApiToken) -> serde_json::Value {
    serde_json::json!({
        "id": token.id,
        "name": token.name,
        "token_prefix": token.token_prefix,
        "created_at_ms": token.created_at_ms,
        "expires_at_ms": token.expires_at_ms,
        "last_used_at_ms": token.last_used_at_ms,
    })
}

/// A trashed session is read-only until restored: it takes no work, no
/// configuration and never wakes. Deletion, cancel, open and rename stay
/// allowed, as does releasing a queue-edit hold: the Composer releases its hold
/// when it unmounts right after the user trashes the session, and refusing it
/// would raise an error toast and incident for the user's own action.
pub fn allowed_on_trashed_session(cmd: &Inbound) -> bool {
    matches!(
        cmd,
        Inbound::DeleteSession { .. }
            | Inbound::Cancel { .. }
            | Inbound::CancelSubagent { .. }
            | Inbound::CancelSubmitted { .. }
            | Inbound::OpenSession { .. }
            | Inbound::RenameSession { .. }
            | Inbound::SetQueueEditing { id: None, .. }
    )
}

pub fn is_admin_console_path(requested: &str) -> bool {
    requested == "admin" || requested.starts_with("admin/")
}

#[cfg(test)]
#[test]
fn card_queries_use_session_visibility_even_on_post() {
    assert!(matches!(
        classify_route(&Method::POST, "/api/cards/query"),
        RouteAuth::Product
    ));
    assert!(!matches!(
        classify_route(&Method::GET, "/api/cards/query"),
        RouteAuth::Product
    ));
    assert!(!matches!(
        classify_route(&Method::POST, "/api/cards/query/other"),
        RouteAuth::Product
    ));
    let path = "/api/sessions/sess-0123abcd/cards/query";
    assert!(matches!(
        classify_route(&Method::POST, path),
        RouteAuth::ProductSessionSee
    ));
    assert!(matches!(
        classify_route(&Method::DELETE, path),
        RouteAuth::ProductSessionMutate
    ));
    assert!(matches!(
        classify_route(&Method::POST, &format!("{path}/other")),
        RouteAuth::ProductSessionMutate
    ));
}
#[cfg(test)]
#[test]
fn pinned_docs_use_the_product_and_session_route_boundaries() {
    for path in ["/api/pinned-docs", "/api/pinned-docs/doc-0123abcd"] {
        assert!(matches!(
            classify_route(&Method::GET, path),
            RouteAuth::Product
        ));
        assert!(matches!(
            classify_route(&Method::DELETE, path),
            RouteAuth::ProductOperator
        ));
    }
    assert!(matches!(
        classify_route(&Method::POST, "/api/pinned-docs/doc-0123abcd/reload"),
        RouteAuth::ProductOperator
    ));
    assert!(matches!(
        classify_route(&Method::GET, "/api/sessions/sess-0123abcd/pinned-docs"),
        RouteAuth::ProductSessionSee
    ));
    assert!(matches!(
        classify_route(&Method::POST, "/api/sessions/sess-0123abcd/pinned-docs"),
        RouteAuth::ProductSessionMutate
    ));
    assert!(human_only_session_route(
        "/api/sessions/sess-0123abcd/pinned-docs"
    ));
    assert!(human_only_session_route(
        "/api/sessions/sess-0123abcd/specs/pin"
    ));
}

#[cfg(test)]
#[test]
fn skills_directory_is_authenticated_product_route() {
    assert!(matches!(
        classify_route(&Method::GET, "/api/cowboy-integration/skills"),
        RouteAuth::Product
    ));
}

#[cfg(test)]
mod observability_policy_tests {
    use super::*;

    #[tokio::test]
    async fn observability_and_upgrade_overview_routes_require_product_or_admin_operator() {
        use crate::admin::{AdminAccount, AdminIdentities, AdminRole, AdminSessionRecord};
        use crate::store::{ProductApiToken, ProductUser};
        let paths = [
            "/api/observability/overview",
            "/api/evals/exemplars",
            "/api/evals/compare",
            "/api/evals/drilldown",
            "/api/evals/metric",
            "/api/evals/overview",
            "/api/evals/health",
            "/api/evals/registry",
            "/api/observability/ui-anomalies",
            "/api/observability/signal-digest",
            "/api/upgrades/overview",
        ];
        for path in paths {
            assert_eq!(
                classify_route(&Method::GET, path),
                RouteAuth::ProductOrAdminOperator
            );
        }
        let dir = tempfile::tempdir().unwrap();
        let store = Store::connect(
            &format!("sqlite://{}", dir.path().join("fixture.sqlite3").display()),
            dir.path().join("artifacts"),
        )
        .await
        .unwrap();
        store.migrate().await.unwrap();
        let hub = Hub::new();
        let now = auth_now_ms();
        for (user, id, token_id) in [
            ("viewer", "a".repeat(32), "c".repeat(32)),
            ("operator", "b".repeat(32), "d".repeat(32)),
        ] {
            store
                .insert_user(&ProductUser {
                    id: id.clone(),
                    username: user.into(),
                    password_algo: "fixture".into(),
                    password_hash: "unused".into(),
                    created_at_ms: now,
                    updated_at_ms: now,
                    disabled_at_ms: None,
                })
                .await
                .unwrap();
            store
                .insert_user_api_token(&ProductApiToken {
                    id: token_id,
                    user_id: id,
                    name: "fixture".into(),
                    token_prefix: "fixture".into(),
                    token_hash: crate::admin::hex_sha256(format!("cow_fixture_{user}").as_bytes()),
                    created_at_ms: now,
                    expires_at_ms: Some(now + 60_000),
                    last_used_at_ms: None,
                    revoked_at_ms: None,
                })
                .await
                .unwrap();
        }
        persist_admin_setting(
            &hub,
            crate::admin::PERMISSIONS_SETTING,
            &serde_json::json!({
                "default_role":"viewer", "grants":[{"account":"operator","role":"operator"}]
            }),
        );
        let admin = AdminIdentities {
            accounts: vec![AdminAccount {
                account: "admin".into(),
                role: AdminRole::Operator,
                password_salt: String::new(),
                password_hash: "unused".into(),
                created_at_ms: now,
                passkey_reauth_enabled: false,
                last_step_up_at_ms: None,
            }],
            sessions: vec![AdminSessionRecord {
                auth: None,
                token_hash: crate::admin::hex_sha256(b"fixture-admin"),
                account: "admin".into(),
                expires_at_ms: now + 60_000,
            }],
            setup_token_hash: None,
        };
        persist_admin_identities(&hub, &admin);
        let device_access = Arc::new(crate::client_auth::DeviceAccessSessions::default());
        let authentication = Arc::new(crate::auth_plugins::ProductAuthentication::test_default(
            None,
        ));
        assert_eq!(
            classify_route(&Method::POST, "/api/observability/signal-triage"),
            RouteAuth::ProductOrAdminOperator
        );
        hub.create_local_session(
            "card-parent".into(),
            "codex".into(),
            "/tmp".into(),
            "parent".into(),
            crate::core::SessionOrigin::Web,
            false,
        );
        let mut routes = Router::new()
            .route(
                "/api/sessions/{id}/cards/query",
                axum::routing::post(|| async { StatusCode::OK }),
            )
            .route(
                "/api/sessions/{id}/rename",
                axum::routing::post(|| async { StatusCode::OK }),
            );
        for path in paths {
            routes = routes.route(path, get(|| async { StatusCode::OK }));
        }
        let app = routes.layer(middleware::from_fn(
            move |req: axum::extract::Request, next: Next| {
                let hub = hub.clone();
                let store = store.clone();
                let device_access = device_access.clone();
                let authentication = authentication.clone();
                async move {
                    super::super::product_auth_api::enforce_product_api_with_state(
                        ProductApiEnforcement {
                            product_auth_enabled: true,
                            store: Some(&store),
                            hub: &hub,
                            device_access: &device_access,
                            product_authentication: &authentication,
                            public_origins: &[],
                        },
                        "127.0.0.1:1".parse().unwrap(),
                        req,
                        next,
                    )
                    .await
                }
            },
        ));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::new();
        for (path, expected) in [
            ("card-parent/cards/query", StatusCode::OK),
            ("card-parent/rename", StatusCode::FORBIDDEN),
            ("missing/cards/query", StatusCode::NOT_FOUND),
        ] {
            let response = client
                .post(format!("http://{addr}/api/sessions/{path}"))
                .bearer_auth("cow_fixture_viewer")
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), expected, "{path}");
        }
        for path in paths {
            let url = format!("http://{addr}{path}");
            assert_eq!(
                client.get(&url).send().await.unwrap().status(),
                StatusCode::UNAUTHORIZED
            );
            assert_eq!(
                client
                    .get(&url)
                    .bearer_auth("cow_fixture_viewer")
                    .send()
                    .await
                    .unwrap()
                    .status(),
                StatusCode::FORBIDDEN
            );
            assert_eq!(
                client
                    .get(&url)
                    .bearer_auth("cow_fixture_operator")
                    .send()
                    .await
                    .unwrap()
                    .status(),
                StatusCode::OK
            );
            assert_eq!(
                client
                    .get(&url)
                    .header(
                        header::COOKIE,
                        format!("{}=fixture-admin", crate::admin::ADMIN_SESSION_COOKIE)
                    )
                    .send()
                    .await
                    .unwrap()
                    .status(),
                StatusCode::OK
            );
        }
        server.abort();
        let _ = server.await;
    }
}

#[test]
fn profile_revision_requires_product_operator() {
    for path in [
        "/api/policy-profiles/pol-123/revisions",
        "/api/agent-resources",
    ] {
        assert_eq!(
            classify_route(&Method::POST, path),
            RouteAuth::ProductOperator
        );
    }
}
