//! Owner-only HTTP API tests for P10-C Account Grants, Portolan B profiles,
//! Cardea step-up enforcement, and budget/admission metrics.

use super::*;
use crate::prompt_origin::RequestCaller;
use crate::store::admission_ledger::{
    NewP10Reservation, P10HardKind, P10ReservationKey, P10ReservationTransition,
};
use axum::body::Body;
use axum::http::Request;
use serde_json::{Value, json};
use tower::ServiceExt as _;

async fn send(
    app: &Router,
    method: Method,
    uri: &str,
    auth: Option<AuthenticatedProductRequest>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut req = Request::builder().method(method).uri(uri);
    if body.is_some() {
        req = req.header("content-type", "application/json");
    }
    if let Some(auth) = auth {
        req = req.extension(auth);
    }
    let payload = body.map_or_else(Body::empty, |v| Body::from(v.to_string()));
    let resp = app
        .clone()
        .oneshot(req.body(payload).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let json = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, json)
}

fn auth_req(
    user_id: &str,
    role: AdminRole,
    caller: RequestCaller,
    cookie_session: Option<crate::store::ProductUserSession>,
) -> AuthenticatedProductRequest {
    AuthenticatedProductRequest {
        principal: ProductPrincipal {
            user_id: user_id.into(),
            username: user_id.into(),
            role,
        },
        caller,
        cookie_session,
        device_identity: None,
        permissions: None,
    }
}

#[test]
fn admission_routes_classify_closed_and_fail_closed_on_unknown_subpaths() {
    assert_eq!(
        classify_route(&Method::GET, "/api/admission/grants/visible"),
        RouteAuth::Product
    );
    for (m, p) in [
        (Method::GET, "/api/admission/grants"),
        (Method::POST, "/api/admission/grants"),
        (Method::POST, "/api/admission/grants/grt-1/revoke"),
        (Method::GET, "/api/admission/profiles"),
        (Method::GET, "/api/admission/profiles/call_policy/review"),
        (Method::PUT, "/api/admission/profiles/call_policy/review"),
        (
            Method::POST,
            "/api/admission/profiles/call_policy/review/archive",
        ),
        (
            Method::POST,
            "/api/admission/profiles/call_policy/review/bind",
        ),
        (Method::GET, "/api/admission/metrics"),
    ] {
        assert_eq!(classify_route(&m, p), RouteAuth::ProductOperator, "{m} {p}");
    }
    assert_eq!(
        classify_route(&Method::POST, "/api/admission/unknown"),
        RouteAuth::AdminOperator
    );
}

#[tokio::test]
async fn admission_http_api_enforces_owner_only_grants_step_up_and_metrics() {
    use crate::server::capability_exposure::test_support::OWNER_ID;
    let fixture = peer_notices::tests::fixture().await;
    let state = fixture.state.clone();
    let store = state.store.as_ref().unwrap().clone();
    store
        .start_capture(
            crate::portolan::mirror::validate_projection,
            |_, v| v,
            Some(OWNER_ID),
            true,
        )
        .await
        .unwrap();
    let app = routes().with_state(state.clone());

    // Create Cardea browser session for human step-up confirmation.
    let now_ms = chrono::Utc::now().timestamp_millis();
    let cardea_session = crate::store::ProductUserSession {
        session_id: "cardea-sess-0123456789abcdef".into(),
        token_hash: "a".repeat(64),
        user_id: OWNER_ID.into(),
        client_kind: "browser".into(),
        principal_class: "human".into(),
        auth_provider_id: Some("cardea".into()),
        auth_issuer: Some("https://cardea.example".into()),
        auth_subject: Some("sub-owner".into()),
        auth_sid: Some("sid-owner-1".into()),
        id_token_ciphertext: None,
        user_agent: None,
        created_at_ms: now_ms - 1_000,
        last_seen_at_ms: now_ms,
        expires_at_ms: now_ms + 3_600_000,
        passkey_verified_at_ms: Some(now_ms),
        primary_authenticated_at_ms: now_ms,
        primary_auth_method: Some("passkey".into()),
        revoked_at_ms: None,
        revoke_reason: None,
    };
    store.insert_user_session(&cardea_session).await.unwrap();

    let owner_person = auth_req(
        OWNER_ID,
        AdminRole::Owner,
        RequestCaller::Person,
        Some(cardea_session.clone()),
    );
    let owner_agent = auth_req(
        OWNER_ID,
        AdminRole::Owner,
        RequestCaller::agent("sess-agent-1"),
        None,
    );
    let member = auth_req(
        "member-bob",
        AdminRole::Operator,
        RequestCaller::Person,
        None,
    );

    // 1. Account Grants: non-owner and agent callers cannot issue; owner-only schema rejected.
    let grant_body = json!({
        "owner_confirmed": true,
        "grantee_principal": "member-bob",
        "account_id": "acct-1",
        "credential_id": "cred-secret-99",
        "entitlement_id": "ent-1",
        "credential_schema": "ordinary-api-key-v1",
        "allowed_tasks": ["chat"],
        "allowed_agents": ["agent-bob"],
        "allowed_offerings": ["off-1"],
        "expires_at_ms": now_ms + 60_000,
    });
    let (st, _) = send(
        &app,
        Method::POST,
        "/api/admission/grants",
        Some(member.clone()),
        Some(grant_body.clone()),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = send(
        &app,
        Method::POST,
        "/api/admission/grants",
        Some(owner_agent.clone()),
        Some(grant_body.clone()),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Protected owner-only schema refused at write time.
    let mut bad_schema = grant_body.clone();
    bad_schema["credential_schema"] = json!("claude-code-auth-v1");
    let (st, err) = send(
        &app,
        Method::POST,
        "/api/admission/grants",
        Some(owner_person.clone()),
        Some(bad_schema),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(err["error"]["code"], "account_owner_only_schema");

    // Valid shareable grant issued by human owner.
    let (st, created) = send(
        &app,
        Method::POST,
        "/api/admission/grants",
        Some(owner_person.clone()),
        Some(grant_body),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let grant_id = created["grant"]["grant_id"].as_str().unwrap().to_owned();

    // Grantee reads visible redacted grants (no credential_id, no owner_user_id).
    let (st, visible) = send(
        &app,
        Method::GET,
        "/api/admission/grants/visible",
        Some(member.clone()),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(visible["grants"].as_array().unwrap().len(), 1);
    assert!(!visible.to_string().contains("cred-secret-99"));
    assert!(!visible.to_string().contains(OWNER_ID));

    // Grantee cannot read owner metrics or owner grant list.
    assert_eq!(
        send(
            &app,
            Method::GET,
            "/api/admission/metrics",
            Some(member.clone()),
            None
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        send(
            &app,
            Method::GET,
            "/api/admission/grants",
            Some(member.clone()),
            None
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );

    // Owner revokes grant -> grantee immediately loses visibility.
    let (st, revoked) = send(
        &app,
        Method::POST,
        &format!("/api/admission/grants/{grant_id}/revoke"),
        Some(owner_person.clone()),
        Some(json!({"owner_confirmed": true, "expected_revision": 1})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(revoked["grant"]["revision"], 2);
    let (_, visible_after) = send(
        &app,
        Method::GET,
        "/api/admission/grants/visible",
        Some(member),
        None,
    )
    .await;
    assert!(visible_after["grants"].as_array().unwrap().is_empty());

    // 2. P10 Portolan B profiles: creation requires human Cardea step-up; agent narrowing succeeds;
    //    agent widening refused; human Cardea step-up widening succeeds.
    let wide_policy = json!({
        "classes": ["interactive", "delegated"],
        "targets": ["codex", "claude"],
        "tiers": ["routine", "high"],
        "risks": ["routine", "high"],
        "efforts": ["medium", "high"],
        "lineages": ["openai", "anthropic"],
        "offerings": ["off-1", "off-2"],
        "max_depth": 3,
        "design_rounds": 2,
        "implementation_rounds": 2,
        "defer_above_used_percent": 90,
        "remaining_floor_percent": 10,
        "max_age_seconds": 600
    });
    let narrow_policy = json!({
        "classes": ["interactive"],
        "targets": ["codex"],
        "tiers": ["routine"],
        "risks": ["routine"],
        "efforts": ["medium"],
        "lineages": ["openai"],
        "offerings": ["off-1"],
        "max_depth": 1,
        "design_rounds": 1,
        "implementation_rounds": 1,
        "defer_above_used_percent": 80,
        "remaining_floor_percent": 20,
        "max_age_seconds": 300
    });
    // Agent cannot create a new profile without step-up.
    let (st, err) = send(
        &app,
        Method::PUT,
        "/api/admission/profiles/call_policy/default-calls",
        Some(owner_agent.clone()),
        Some(json!({
            "expected_revision": 0,
            "operation_id": "op-create-agent",
            "fields": wide_policy,
        })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(err["error"]["code"], "cardea_step_up_required");

    // Human owner with fresh Cardea step-up creates revision 1.
    let (st, v1) = send(
        &app,
        Method::PUT,
        "/api/admission/profiles/call_policy/default-calls",
        Some(owner_person.clone()),
        Some(json!({
            "expected_revision": 0,
            "operation_id": "op-create-human",
            "fields": wide_policy,
            "step_up_expires_ms": now_ms + 30_000,
            "step_up_proof_id": "proof-create-1",
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v1}");
    assert_eq!(v1["profile"]["revision"], 1);

    // Agent strictly narrows revision 1 -> revision 2 (no step-up needed).
    let (st, v2) = send(
        &app,
        Method::PUT,
        "/api/admission/profiles/call_policy/default-calls",
        Some(owner_agent.clone()),
        Some(json!({
            "expected_revision": 1,
            "operation_id": "op-narrow-agent",
            "fields": narrow_policy,
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v2}");
    assert_eq!(v2["profile"]["revision"], 2);
    assert_eq!(v2["requires_step_up"], false);

    // Agent widening back to wide_policy is refused with cardea_step_up_required.
    let (st, err) = send(
        &app,
        Method::PUT,
        "/api/admission/profiles/call_policy/default-calls",
        Some(owner_agent),
        Some(json!({
            "expected_revision": 2,
            "operation_id": "op-widen-agent",
            "fields": wide_policy,
        })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(err["error"]["code"], "cardea_step_up_required");

    // 3. Owner metrics expose settled, reserved, unknown, remaining without double counting.
    store
        .p10_hold_bound(
            &["global"],
            &["launch"],
            &NewP10Reservation {
                owner_user_id: OWNER_ID.into(),
                operation_id: "op-http-m1".into(),
                effect_id: "eff-http-m1".into(),
                pool: "pool-api".into(),
                window_id: "w-1".into(),
                kind: P10HardKind::UsdMicros,
                intent_digest: "e".repeat(64),
                policy_revision: 1,
                pricing_revision: 1,
                lease_epoch: 1,
                limit_amount: 50_000,
                bound_amount: Some(10_000),
                admission_id: None,
                now_ms,
            },
        )
        .await
        .unwrap();
    let http_res_key = P10ReservationKey {
        owner_user_id: OWNER_ID.into(),
        operation_id: "op-http-m1".into(),
        effect_id: "eff-http-m1".into(),
        pool: "pool-api".into(),
        window_id: "w-1".into(),
        kind: P10HardKind::UsdMicros,
    };
    store
        .p10_transition_reservation(
            &http_res_key,
            &P10ReservationTransition::MarkDispatched,
            now_ms + 1,
        )
        .await
        .unwrap();
    store
        .p10_transition_reservation(
            &http_res_key,
            &P10ReservationTransition::SettleFinal {
                charged_amount: 7_500,
                receipt_ref: "rcpt-http-1".into(),
            },
            now_ms + 2,
        )
        .await
        .unwrap();

    let (st, metrics) = send(
        &app,
        Method::GET,
        "/api/admission/metrics",
        Some(owner_person),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(metrics["total_settled_usd_micros"], 7_500);
    assert_eq!(metrics["total_reserved_usd_micros"], 0);
    assert_eq!(metrics["total_unknown_usd_micros"], 0);
    assert_eq!(metrics["total_remaining_usd_micros"], 42_500);
    assert_eq!(metrics["live_cutover_enabled"], false);
}
