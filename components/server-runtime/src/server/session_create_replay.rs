//! A repeated `Idempotency-Key` on a session-creation route returns the first
//! successful response instead of creating a second session.
//!
//! Creation allocates a fresh session id per request, so a client that submits
//! twice (a double activation, or a retry after a lost response) would
//! otherwise own two sessions. Legacy callers cache successes in memory.
//! Checked Web operations reserve a durable key before dispatch and seal
//! successful and refused results. Pending keys never redispatch.

use super::AuthenticatedProductRequest;
use axum::{
    body::Bytes,
    extract::{Request, State},
    http::{HeaderValue, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use std::{
    collections::HashMap,
    future::Future,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::OnceCell;

const KEY_HEADER: &str = "idempotency-key";
const MAX_KEY_BYTES: usize = 128;
const MAX_BODY_BYTES: usize = 64 * 1024;
/// Long enough to cover a retry after a lost response; a client mints a new
/// key for every distinct creation.
const RETENTION: Duration = Duration::from_secs(600);

#[derive(Clone)]
struct Created {
    status: StatusCode,
    content_type: Option<HeaderValue>,
    body: Bytes,
}

impl Created {
    fn response(&self) -> Response {
        let mut response = (self.status, self.body.clone()).into_response();
        match &self.content_type {
            Some(value) => response
                .headers_mut()
                .insert(header::CONTENT_TYPE, value.clone()),
            None => response.headers_mut().remove(header::CONTENT_TYPE),
        };
        response
    }
}

#[derive(Default)]
struct Slot {
    active: tokio::sync::Mutex<()>,
    created: OnceCell<Created>,
}
struct Entry {
    claimed: Instant,
    created: Arc<Slot>,
}

#[derive(Default)]
pub struct Replays(parking_lot::Mutex<HashMap<String, Entry>>);

impl Replays {
    fn claim(&self, scope: String, now: Instant) -> Arc<Slot> {
        let mut entries = self.0.lock();
        entries.retain(|_, entry| {
            Arc::strong_count(&entry.created) > 1
                || now.saturating_duration_since(entry.claimed) < RETENTION
        });
        Arc::clone(
            &entries
                .entry(scope)
                .or_insert_with(|| Entry {
                    claimed: now,
                    created: Arc::default(),
                })
                .created,
        )
    }

    /// Concurrent callers of one scope wait for the first; later ones replay it.
    async fn create_once(&self, scope: String, create: impl Future<Output = Response>) -> Response {
        let slot = self.claim(scope, Instant::now());
        let created = &slot.created;
        match created
            .get_or_try_init(|| async { capture(create.await).await })
            .await
        {
            Ok(created) => created.response(),
            Err(response) => *response,
        }
    }
}

async fn capture(response: Response) -> Result<Created, Box<Response>> {
    if !response.status().is_success() {
        return Err(Box::new(response));
    }
    let (parts, body) = response.into_parts();
    match axum::body::to_bytes(body, MAX_BODY_BYTES).await {
        Ok(body) => Ok(Created {
            status: parts.status,
            content_type: parts.headers.get(header::CONTENT_TYPE).cloned(),
            body,
        }),
        Err(_) => Err(Box::new(StatusCode::INTERNAL_SERVER_ERROR.into_response())),
    }
}

pub async fn replay(
    State(state): State<Arc<super::AppState>>,
    request: Request,
    next: Next,
) -> Response {
    let replays = &state.session_create_replays;
    let durable = request.headers().contains_key("matrix-creation-receipt");
    let read = request.headers().contains_key("matrix-receipt-only");
    let Some(key) = request.headers().get(KEY_HEADER) else {
        if durable || read {
            return StatusCode::BAD_REQUEST.into_response();
        }
        return next.run(request).await;
    };
    let key = match key.to_str() {
        Ok(key) if !key.is_empty() && key.len() <= MAX_KEY_BYTES => key,
        _ => {
            return (
                StatusCode::BAD_REQUEST,
                "Idempotency-Key must be 1 to 128 visible ASCII characters",
            )
                .into_response();
        }
    };
    // One user's key never replays another user's session, and a key reused
    // across the two creation routes names two different requests.
    let owner = request
        .extensions()
        .get::<AuthenticatedProductRequest>()
        .map_or("", |authenticated| authenticated.principal.user_id.as_str());
    let scope = format!("{owner}\n{}\n{key}", request.uri().path());
    if durable {
        if owner.is_empty()
            || !request
                .extensions()
                .get::<AuthenticatedProductRequest>()
                .is_some_and(AuthenticatedProductRequest::is_person)
        {
            return StatusCode::FORBIDDEN.into_response();
        }
        let Some(db) = &state.store else {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        };
        let operation = format!("{}\n{scope}", state.service_id);
        let owner = owner.to_owned();
        let db = db.clone();
        // A read and a delayed original dispatch race on the same durable
        // claim. A read that wins writes a tombstone before returning failure.
        let state = state.clone();
        return tokio::spawn(async move {
            let guard = state
                .session_create_replays
                .claim(operation.clone(), Instant::now());
            let Ok(_held) = guard.active.try_lock() else {
                return pending();
            };
            let id = if read {
                String::new()
            } else {
                state.supervisor.reserve_session_id()
            };
            durable_create(&db, &operation, &owner, &id, read, next.run(request)).await
        })
        .await
        .unwrap_or_else(|error| {
            tracing::error!(%error,"creation interrupted before receipt");
            pending()
        });
    }
    if read {
        // An uncertain Web create is a read of the original operation. A
        // miss (including a Controller restart) must never run the writer.
        let entries = replays.0.lock();
        return entries
            .get(&scope)
            .filter(|e| e.claimed.elapsed() < RETENTION)
            .and_then(|e| e.created.created.get())
            .map_or_else(
                || {
                    (
                        StatusCode::CONFLICT,
                        "Creation outcome unknown. Check Sessions before retrying.",
                    )
                        .into_response()
                },
                Created::response,
            );
    }
    replays.create_once(scope, next.run(request)).await
}

fn pending() -> Response {
    (
        StatusCode::ACCEPTED,
        [(header::RETRY_AFTER, "2")],
        "Awaiting creation receipt",
    )
        .into_response()
}

tokio::task_local! {static RESERVED: String;}
pub(super) fn session_id(state: &super::AppState) -> String {
    RESERVED
        .try_with(Clone::clone)
        .unwrap_or_else(|_| state.supervisor.reserve_session_id())
}
pub(super) fn p10_gate_error(
    error: crate::supervisor::p10::P10LiveGateError,
) -> (StatusCode, String) {
    match error {
        crate::supervisor::p10::P10LiveGateError::Frozen { .. } => {
            (StatusCode::SERVICE_UNAVAILABLE, "admission_frozen".into())
        }
        crate::supervisor::p10::P10LiveGateError::StoreUnavailable(msg) => {
            (StatusCode::SERVICE_UNAVAILABLE, msg)
        }
        other => (StatusCode::CONFLICT, other.to_string()),
    }
}

/// Prepare a session-scoped P10 admission + reservation in `Prepared` state.
///
/// - Refreshes the Supervisor's P10 capability state from the store.
/// - Returns `Ok(None)` ONLY on explicit `DefaultOff` (unfrozen).
/// - In `Active` mode, loads real P7 current floors/revisions (or recorded
///   pre-P7 limits) via `agents::policy::resolve_live_floors_for_p10` and fails
///   closed if unavailable.
pub(super) async fn p10_prepare_session_effect(
    state: &super::AppState,
    meta: &crate::core::SessionMeta,
    capability: &str,
    operation_id: &str,
    effect_id: &str,
) -> Result<Option<crate::supervisor::p10::P10EffectGuard>, (StatusCode, String)> {
    use crate::supervisor::p10::{
        EnforcementMode, P10_SCOPE_GLOBAL, check_capability_gate,
        prepare_session_effect_with_floors,
    };
    let Some(store) = state.store.as_ref() else {
        return Ok(None);
    };
    let mode = match check_capability_gate(
        store,
        &[P10_SCOPE_GLOBAL],
        &[capability],
        P10_SCOPE_GLOBAL,
        capability,
    )
    .await
    {
        Ok(mode) => {
            state.supervisor.p10_gate().set_capability_state(
                P10_SCOPE_GLOBAL,
                capability,
                false,
                mode,
            );
            mode
        }
        Err(err) => {
            if matches!(err, crate::supervisor::p10::P10LiveGateError::Frozen { .. }) {
                state.supervisor.p10_gate().set_capability_state(
                    P10_SCOPE_GLOBAL,
                    capability,
                    true,
                    EnforcementMode::DefaultOff,
                );
            }
            return Err(p10_gate_error(err));
        }
    };
    if mode == EnforcementMode::DefaultOff {
        return Ok(None);
    }
    let live_floors = super::agents::policy::resolve_live_floors_for_p10(state, meta)
        .await
        .map_err(|error| {
            tracing::warn!(
                %error,
                session = %meta.id,
                capability,
                "P10 active session effect refused: live P7 floors unavailable"
            );
            (
                StatusCode::SERVICE_UNAVAILABLE,
                format!("session_policy_unavailable: {error}"),
            )
        })?;
    let exec_machine = meta
        .execution_binding
        .as_ref()
        .and_then(|b| b.decode().ok())
        .map_or_else(|| meta.machine_id.clone(), |b| b.environment.machine_id);
    prepare_session_effect_with_floors(
        store,
        meta.owner_user_id.as_deref().unwrap_or("local"),
        &meta.id,
        &meta.provider,
        &meta.machine_id,
        &exec_machine,
        &meta.provider_generation_digest,
        capability,
        operation_id,
        effect_id,
        state
            .supervisor
            .runtime_allowed(&meta.provider, &meta.machine_id),
        live_floors.policy_revision,
        &live_floors.floors,
        live_floors.recorded_pre_p7_legacy_maximum.as_ref(),
        chrono::Utc::now().timestamp_millis(),
    )
    .await
    .map_err(p10_gate_error)
}

pub(super) async fn p10_mark_dispatched_session_effect(
    state: &super::AppState,
    guard: Option<&crate::supervisor::p10::P10EffectGuard>,
) -> Result<Option<crate::supervisor::p10::P10DispatchTransition>, (StatusCode, String)> {
    let (Some(store), Some(guard)) = (state.store.as_ref(), guard) else {
        return Ok(None);
    };
    guard
        .mark_dispatched_checked(store, chrono::Utc::now().timestamp_millis())
        .await
        .map(Some)
        .map_err(p10_gate_error)
}

pub(super) async fn p10_settle_status(
    state: &super::AppState,
    guard: Option<&crate::supervisor::p10::P10EffectGuard>,
    receipt_ref: &str,
    status: StatusCode,
    dispatched: bool,
) {
    if let (Some(store), Some(guard)) = (state.store.as_ref(), guard)
        && let Err(error) = crate::supervisor::p10::settle_guard_for_http_status(
            store,
            guard,
            receipt_ref,
            status.as_u16(),
            dispatched,
            chrono::Utc::now().timestamp_millis(),
        )
        .await
    {
        tracing::error!(
            %error,
            receipt_ref,
            status = status.as_u16(),
            dispatched,
            "P10 HTTP session effect settlement failed"
        );
    }
}

pub(super) async fn p10_gate_session_creation(
    state: &super::AppState,
    principal: &super::ProductPrincipal,
    req: &super::NewSessionRequest,
    session_id: &str,
) -> Result<Option<crate::supervisor::p10::P10EffectGuard>, (StatusCode, String)> {
    let Some(store) = state.store.as_ref() else {
        return Ok(None);
    };
    if let Err(error) = state.supervisor.load_p10_freezes_from_store(store).await {
        tracing::warn!(%error, "P10 freeze refresh failed before session creation");
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            format!("admission store unavailable: {error}"),
        ));
    }
    crate::supervisor::p10::prepare_session_create(
        store,
        &principal.user_id,
        session_id,
        &req.provider,
        &req.machine_id,
        state
            .supervisor
            .runtime_allowed(&req.provider, &req.machine_id),
        chrono::Utc::now().timestamp_millis(),
    )
    .await
    .map_err(p10_gate_error)
}

pub(super) async fn p10_reload_provider_upgrade(
    state: &Arc<super::AppState>,
    meta: &crate::core::SessionMeta,
    expected_generation_digest: Option<&str>,
) -> Response {
    let upgrade_op = format!(
        "upgrade:{}:{}",
        meta.id,
        chrono::Utc::now().timestamp_millis()
    );
    let p10_upgrade_guard = match p10_prepare_session_effect(
        state,
        meta,
        crate::supervisor::p10::P10_CAP_LAUNCH,
        &upgrade_op,
        &upgrade_op,
    )
    .await
    {
        Ok(guard) => guard,
        Err(refusal) => return refusal.into_response(),
    };
    let _fence = match super::ProviderReloadFence::acquire(
        &state.plugin_lifecycle_fences,
        (meta.machine_id.clone(), meta.provider.clone()),
    ) {
        Ok(fence) => fence,
        Err(error) => {
            p10_settle_status(
                state,
                p10_upgrade_guard.as_ref(),
                &upgrade_op,
                StatusCode::CONFLICT,
                false,
            )
            .await;
            return (StatusCode::CONFLICT, error).into_response();
        }
    };
    let target = match super::session_reload_target(state, meta).await {
        Ok(target) => target,
        Err(error) => {
            p10_settle_status(
                state,
                p10_upgrade_guard.as_ref(),
                &upgrade_op,
                StatusCode::CONFLICT,
                false,
            )
            .await;
            return (StatusCode::CONFLICT, error).into_response();
        }
    };
    if expected_generation_digest != Some(target.digest.as_str()) {
        p10_settle_status(
            state,
            p10_upgrade_guard.as_ref(),
            &upgrade_op,
            StatusCode::CONFLICT,
            false,
        )
        .await;
        return (
            StatusCode::CONFLICT,
            "installed Provider changed; reopen Reload and confirm the new version",
        )
            .into_response();
    }
    if let Err(refusal) =
        p10_mark_dispatched_session_effect(state, p10_upgrade_guard.as_ref()).await
    {
        return refusal.into_response();
    }
    let (status, resp) =
        match super::apply_session_provider_reload(state, meta, &target, false).await {
            Ok(()) => (
                StatusCode::ACCEPTED,
                (StatusCode::ACCEPTED, "reloading installed Provider version").into_response(),
            ),
            Err(error) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                (StatusCode::CONFLICT, error).into_response(),
            ),
        };
    p10_settle_status(state, p10_upgrade_guard.as_ref(), &upgrade_op, status, true).await;
    resp
}

pub(super) async fn p10_gate_current_turn_steer(
    state: &super::AppState,
    meta: &crate::core::SessionMeta,
    operation: &str,
) -> Result<Option<crate::supervisor::p10::P10EffectGuard>, (StatusCode, String)> {
    p10_prepare_session_effect(
        state,
        meta,
        crate::supervisor::p10::P10_CAP_DELIVER,
        operation,
        operation,
    )
    .await
}

pub(crate) async fn p10_check_or_reserve_create(
    db: &crate::store::Store,
    operation: &str,
    owner: &str,
    id: &str,
    read: bool,
) -> Result<Option<crate::supervisor::p10::P10EffectGuard>, (StatusCode, String)> {
    use crate::supervisor::p10::{
        Condition, EnforcementMode, P10_CAP_CREATE, P10_SCOPE_GLOBAL, check_capability_gate,
        reserve_controller_operation_if_active,
    };
    if read {
        return Ok(None);
    }
    let now_ms = chrono::Utc::now().timestamp_millis().max(1);
    match check_capability_gate(
        db,
        &[P10_SCOPE_GLOBAL],
        &[P10_CAP_CREATE],
        P10_SCOPE_GLOBAL,
        P10_CAP_CREATE,
    )
    .await
    {
        Ok(EnforcementMode::DefaultOff) => return Ok(None),
        Ok(EnforcementMode::Active) => {}
        Err(err) => return Err(p10_gate_error(err)),
    }
    let effect_id = if id.is_empty() { operation } else { id };
    reserve_controller_operation_if_active(
        db,
        owner,
        operation,
        effect_id,
        "session-create",
        None,
        &[P10_CAP_CREATE],
        P10_CAP_CREATE,
        Condition::Verified,
        Condition::Verified,
        "durable_create",
        "active",
        crate::store::admission_ledger::P10HardKind::Concurrency,
        64,
        1,
        now_ms,
    )
    .await
    .map_err(p10_gate_error)
}

async fn p10_settle_create_guard(
    db: &crate::store::Store,
    guard: Option<&crate::supervisor::p10::P10EffectGuard>,
    operation: &str,
    response: Option<&serde_json::Value>,
    dispatched: bool,
) {
    let Some(guard) = guard else {
        return;
    };
    let now_ms = chrono::Utc::now().timestamp_millis().max(1);
    let status_code = response
        .and_then(|v| v["status"].as_u64())
        .and_then(|n| u16::try_from(n).ok())
        .unwrap_or(500);
    if let Err(error) = crate::supervisor::p10::settle_guard_for_http_status(
        db,
        guard,
        operation,
        status_code,
        dispatched,
        now_ms,
    )
    .await
    {
        tracing::error!(
            %error,
            operation,
            status_code,
            dispatched,
            "failed to settle durable_create P10 guard"
        );
    }
}

async fn durable_create(
    db: &crate::store::Store,
    operation: &str,
    owner: &str,
    id: &str,
    read: bool,
    create: impl Future<Output = Response>,
) -> Response {
    let claim = if read {
        crate::store::Store::creation_not_started()
    } else {
        serde_json::json!({"pending":true,"session_id":id,"owner":owner})
    };
    let Ok(first) = db.claim_creation(operation, &claim).await else {
        return pending();
    };
    let record = if first {
        claim
    } else {
        let Ok(Some(value)) = db.creation_receipt(operation).await else {
            return pending();
        };
        value
    };
    let record = if record["pending"] == true {
        let response = if first && !read {
            match p10_check_or_reserve_create(db, operation, owner, id, read).await {
                Err((status, msg)) => Some(serde_json::json!({
                    "status": status.as_u16(),
                    "content_type": "text/plain",
                    "body": msg,
                })),
                Ok(p10_guard) => {
                    let response = RESERVED.scope(id.to_owned(), create).await;
                    let status = response.status();
                    let kind = response
                        .headers()
                        .get(header::CONTENT_TYPE)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("text/plain")
                        .to_owned();
                    let bytes = axum::body::to_bytes(response.into_body(), MAX_BODY_BYTES)
                        .await
                        .ok();
                    let captured = bytes
                        .as_deref()
                        .and_then(|b| std::str::from_utf8(b).ok())
                        .filter(|_| status.is_success() || status.is_client_error())
                        .map(|body| {
                            serde_json::json!({
                                "status": status.as_u16(),
                                "content_type": kind,
                                "body": body,
                            })
                        });
                    p10_settle_create_guard(
                        db,
                        p10_guard.as_ref(),
                        operation,
                        captured.as_ref(),
                        false,
                    )
                    .await;
                    captured
                }
            }
        } else {
            None
        };
        let Ok(result) = db.resolve_creation(&record, response).await else {
            return pending();
        };
        if db
            .finish_creation(operation, &record, &result)
            .await
            .is_err()
        {
            return pending();
        }
        result
    } else {
        record
    };
    let Some(status) = record["status"]
        .as_u64()
        .and_then(|n| u16::try_from(n).ok())
        .and_then(|n| StatusCode::from_u16(n).ok())
    else {
        return pending();
    };
    let Some(body) = record["body"].as_str() else {
        return pending();
    };
    (
        status,
        [
            (header::CACHE_CONTROL, "private, no-store"),
            (
                header::CONTENT_TYPE,
                record["content_type"].as_str().unwrap_or("text/plain"),
            ),
        ],
        [("matrix-creation-final", "1")],
        body.to_owned(),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    async fn body(response: Response) -> String {
        let bytes = axum::body::to_bytes(response.into_body(), MAX_BODY_BYTES)
            .await
            .expect("body");
        String::from_utf8(bytes.to_vec()).expect("utf8")
    }

    async fn created(calls: &AtomicUsize) -> Response {
        let id = calls.fetch_add(1, Ordering::SeqCst);
        tokio::task::yield_now().await;
        (
            StatusCode::CREATED,
            Json(serde_json::json!({ "session_id": format!("sess-{id}") })),
        )
            .into_response()
    }

    #[tokio::test]
    async fn concurrent_and_later_repeats_return_the_first_session() {
        let replays = Replays::default();
        let calls = AtomicUsize::new(0);
        let (first, second) = tokio::join!(
            replays.create_once("user\n/api/sessions\nkey".into(), created(&calls)),
            replays.create_once("user\n/api/sessions\nkey".into(), created(&calls)),
        );
        let third = replays
            .create_once("user\n/api/sessions\nkey".into(), created(&calls))
            .await;
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(third.status(), StatusCode::CREATED);
        assert_eq!(
            third.headers().get(header::CONTENT_TYPE),
            first.headers().get(header::CONTENT_TYPE)
        );
        let expected = r#"{"session_id":"sess-0"}"#;
        assert_eq!(body(first).await, expected);
        assert_eq!(body(second).await, expected);
        assert_eq!(body(third).await, expected);
    }

    #[tokio::test]
    async fn another_scope_creates_its_own_session() {
        let replays = Replays::default();
        let calls = AtomicUsize::new(0);
        for scope in [
            "user\n/api/sessions\na",
            "user\n/api/sessions\nb",
            "other\n/api/sessions\na",
        ] {
            replays.create_once(scope.into(), created(&calls)).await;
        }
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn a_failed_creation_can_be_retried_with_the_same_key() {
        let replays = Replays::default();
        let calls = AtomicUsize::new(0);
        let refused = replays
            .create_once("user\n/api/sessions\nkey".into(), async {
                (StatusCode::CONFLICT, "at capacity").into_response()
            })
            .await;
        assert_eq!(refused.status(), StatusCode::CONFLICT);
        assert_eq!(body(refused).await, "at capacity");
        let retried = replays
            .create_once("user\n/api/sessions\nkey".into(), created(&calls))
            .await;
        assert_eq!(body(retried).await, r#"{"session_id":"sess-0"}"#);
    }

    #[tokio::test]
    async fn durable_replay_does_not_dispatch_pending_or_completed_operations() {
        let fixture = super::super::peer_notices::tests::fixture().await;
        let db = fixture.state.store.as_ref().unwrap();
        let calls = AtomicUsize::new(0);
        assert_eq!(
            durable_create(db, "unknown", "owner", "sess-0", true, created(&calls))
                .await
                .status(),
            StatusCode::CONFLICT
        );
        assert!(
            db.claim_creation(
                "in-flight",
                &serde_json::json!({"owner":"owner","session_id":"interrupted","pending":true})
            )
            .await
            .unwrap()
        );
        assert_eq!(
            durable_create(db, "in-flight", "owner", "sess-0", false, created(&calls))
                .await
                .status(),
            StatusCode::CONFLICT
        );
        for read in [false, true, false] {
            let response =
                durable_create(db, "owner", "owner", "sess-0", read, created(&calls)).await;
            assert_eq!(response.status(), StatusCode::CREATED);
            assert_eq!(body(response).await, r#"{"session_id":"sess-0"}"#);
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let refused = durable_create(db, "changed", "owner", "sess-0", false, async {
            StatusCode::CONFLICT.into_response()
        })
        .await;
        assert_eq!(refused.headers()["matrix-creation-final"], "1");
        assert_eq!(
            durable_create(db, "changed", "owner", "sess-0", true, created(&calls))
                .await
                .status(),
            StatusCode::CONFLICT
        );
    }

    #[test]
    fn expired_claims_are_released() {
        let replays = Replays::default();
        let start = Instant::now();
        let first = replays.claim("scope".into(), start);
        let held = first.active.try_lock().unwrap();
        let kept = replays.claim("scope".into(), start + RETENTION - Duration::from_secs(1));
        assert!(Arc::ptr_eq(&first, &kept));
        assert!(Arc::ptr_eq(
            &first,
            &replays.claim("scope".into(), start + RETENTION)
        ));
        drop(held);
        let expired = Arc::downgrade(&first);
        drop(first);
        drop(kept);
        let fresh = replays.claim("scope".into(), start + RETENTION);
        assert!(!expired.ptr_eq(&Arc::downgrade(&fresh)));
    }

    #[tokio::test]
    async fn p10_check_or_reserve_create_fails_closed_with_503_on_store_error() {
        let fixture = super::super::peer_notices::tests::fixture().await;
        let db = fixture.state.store.as_ref().unwrap();
        // Enable P10 enforcement on `create`, then inject a store failure by
        // dropping `p10_admission_freezes` in this isolated SQLite test DB.
        let frozen = db
            .p10_freeze_admission(&crate::store::admission_ledger::P10FreezeRequest {
                scope: crate::supervisor::p10::P10_SCOPE_GLOBAL.into(),
                capability: crate::supervisor::p10::P10_CAP_CREATE.into(),
                reason: "r1-store-err-test".into(),
                in_flight_drained: true,
                min_reader_schema: 1,
                now_ms: 100_000,
            })
            .await
            .unwrap();
        db.p10_unfreeze_admission(&crate::store::admission_ledger::P10UnfreezeRequest {
            scope: crate::supervisor::p10::P10_SCOPE_GLOBAL.into(),
            capability: crate::supervisor::p10::P10_CAP_CREATE.into(),
            expected_freeze_epoch: frozen.freeze_epoch,
            evidence_digest: "e".repeat(64),
            evidence_observed_at_ms: 100_500,
            explicit_unfreeze: true,
            enable_enforcement: true,
            now_ms: 101_000,
        })
        .await
        .unwrap();
        db.execute_for_test("DROP TABLE p10_admission_freezes")
            .await
            .unwrap();

        let err =
            p10_check_or_reserve_create(db, "op-create-store-err", "alice", "sess-err", false)
                .await
                .expect_err(
                    "store errors must fail closed with 503 instead of DefaultOff fallthrough",
                );
        assert_eq!(err.0, StatusCode::SERVICE_UNAVAILABLE);
    }

    #[tokio::test]
    async fn p10_live_floors_resolver_returns_real_revisions_and_pre_p7_limits() {
        let fixture = super::super::peer_notices::tests::fixture().await;
        let db = fixture.state.store.as_ref().unwrap();
        db.execute_for_test(
            "INSERT INTO users(id, username, password_algo, password_hash) \
             VALUES ('alice', 'alice', 'argon2id', 'hash') ON CONFLICT DO NOTHING",
        )
        .await
        .unwrap();
        db.execute_for_test(
            "INSERT INTO machines(id, display_name, connection_mode, platform, architecture) \
             VALUES ('local', 'Local', 'local', 'linux', 'x86_64') ON CONFLICT DO NOTHING",
        )
        .await
        .unwrap();
        let meta: crate::core::SessionMeta = serde_json::from_value(serde_json::json!({
            "id": "sess-r1-floors",
            "provider": "codex",
            "machine_id": "local",
            "cwd": "/tmp",
            "title": "Real floors test",
            "status": "running",
            "owner_user_id": "alice",
            "provider_version": "1.0.0",
            "provider_generation_digest": "sha256:gen-real-1"
        }))
        .unwrap();
        db.insert_session(&meta).await.unwrap();
        let resolved =
            super::super::agents::policy::resolve_live_floors_for_p10(&fixture.state, &meta)
                .await
                .expect("pre-P7 live floors must resolve from real machine/tool state");
        assert!(resolved.floors.len() >= 13);
        assert!(
            resolved.policy_revision > 1,
            "policy revision must be computed from real floors"
        );
        assert!(
            resolved.recorded_pre_p7_legacy_maximum.is_some(),
            "pre-P7 session must compute recorded legacy maximum"
        );
    }
}
