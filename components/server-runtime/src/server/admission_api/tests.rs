//! Owner-only HTTP API tests for P10-C Account Grants, Portolan B profiles,
//! real Cardea WebAuthn step-up enforcement, authoritative ceilings, target
//! binding authorization, archive widening, idempotent HTTP retries, and
//! budget/admission metrics.

use super::*;
use crate::oidc::passkey_fixture;
use crate::prompt_origin::RequestCaller;
use crate::store::admission_ledger::{
    NewP10Reservation, P10HardKind, P10ReservationKey, P10ReservationTransition,
};
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::Request;
use serde_json::{Value, json};
use std::net::SocketAddr;
use tower::ServiceExt as _;

const SHAREABLE_ACCT: &str = "11111111-1111-4111-8111-111111111111";
const OWNER_ONLY_ACCT: &str = "22222222-2222-4222-8222-222222222222";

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
    req = req.extension(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 4040))));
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
    username: &str,
    role: AdminRole,
    caller: RequestCaller,
    cookie_session: Option<crate::store::ProductUserSession>,
    permissions: Option<crate::core::ProductPermissionObservation>,
) -> AuthenticatedProductRequest {
    AuthenticatedProductRequest {
        principal: crate::product_auth::ProductPrincipal {
            user_id: user_id.into(),
            username: username.into(),
            role,
        },
        caller,
        cookie_session,
        device_identity: None,
        permissions,
    }
}

/// Complete a real WebAuthn Cardea Begin -> Confirm step-up exchange against the
/// loopback HTTPS Cardea fixture.
async fn send_with_real_step_up(
    app: &Router,
    method: Method,
    uri: &str,
    auth: &AuthenticatedProductRequest,
    mut body: Value,
) -> (StatusCode, Value) {
    body["step_up"] = json!({"action": "begin"});
    let (begin_status, challenge_doc) = send(
        app,
        method.clone(),
        uri,
        Some(auth.clone()),
        Some(body.clone()),
    )
    .await;
    assert_eq!(
        begin_status,
        StatusCode::OK,
        "begin failed: {challenge_doc}"
    );
    assert_eq!(
        challenge_doc["status"], "step_up_required",
        "{challenge_doc}"
    );
    let pk_challenge = challenge_doc["publicKey"]["challenge"]
        .as_str()
        .expect("publicKey.challenge");
    let handle = challenge_doc["challenge"].as_str().expect("challenge");
    let assertion = passkey_fixture::assertion(pk_challenge);
    body["step_up"] = json!({
        "action": "confirm",
        "challenge": handle,
        "assertion": assertion,
    });
    send(app, method, uri, Some(auth.clone()), Some(body)).await
}

async fn seed_accounts_and_agent(store: &Store, owner: &str) {
    let reg = json!({
        "revision": 1,
        "accounts": [
            {"id": SHAREABLE_ACCT, "provider_id": "matrix-pi", "label": "OpenRouter", "enabled": true},
            {"id": OWNER_ONLY_ACCT, "provider_id": "claude", "label": "Claude", "enabled": true}
        ],
        "defaults": {}
    });
    store
        .execute_for_test(&format!(
            "INSERT INTO provider_account_registries VALUES ('{owner}',1,'{reg}')"
        ))
        .await
        .unwrap();
    for (acct, vendor, schema, scope, idn, ent) in [
        (
            SHAREABLE_ACCT,
            "openrouter",
            "ordinary-api-key-v1",
            "matrix-pi",
            "idn-1",
            "ent-1",
        ),
        (
            OWNER_ONLY_ACCT,
            "anthropic",
            "claude-code-auth-v1",
            "claude",
            "idn-2",
            "ent-2",
        ),
    ] {
        store
            .execute_for_test(&format!(
                "INSERT INTO account_metadata VALUES ('{owner}','{acct}','{vendor}','api_key','{schema}','portable','ready',1,'{scope}',NULL,'allow')"
            ))
            .await
            .unwrap();
        store
            .execute_for_test(&format!(
                "INSERT INTO identities VALUES ('{owner}','{idn}','{vendor}',NULL,'{vendor}','{acct}',1)"
            ))
            .await
            .unwrap();
        store
            .execute_for_test(&format!(
                "INSERT INTO entitlements VALUES ('{owner}','{ent}','{idn}','{vendor}','api_key','{acct}',1)"
            ))
            .await
            .unwrap();
        store
            .execute_for_test(&format!(
                "INSERT INTO provider_accounts VALUES ('{owner}','{acct}','{ent}')"
            ))
            .await
            .unwrap();
    }
    store
        .execute_for_test(&format!(
            "INSERT INTO agents(owner_user_id,id,name,archived,current_revision,generation_key) VALUES ('{owner}','agent-1','Agent One',FALSE,3,NULL)"
        ))
        .await
        .unwrap();
    for rev in [1, 2, 3] {
        store
            .execute_for_test(&format!(
                r#"INSERT INTO agent_revisions VALUES ('{owner}','agent-1',{rev},1,'{{"runtime":"codex","backend_id":"codex.openai","account_id":"{SHAREABLE_ACCT}","model":null,"effort":null,"override_policy":{{}},"placement":{{}},"tools":[],"mcp_bindings":[],"skills":[],"budgets":{{}},"concurrency":1,"roles":["review"],"unattended_eligible":true}}')"#
            ))
            .await
            .unwrap();
    }
    let d_or = "a".repeat(64);
    let d_an = "b".repeat(64);
    for stmt in [
        format!("INSERT INTO providers VALUES ('{owner}','prv-or',1,'openrouter','{d_or}','{{}}')"),
        format!("INSERT INTO providers VALUES ('{owner}','prv-an',1,'anthropic','{d_an}','{{}}')"),
        format!("INSERT INTO models VALUES ('{owner}','mdl-1',1,'{{}}')"),
        format!("INSERT INTO offerings VALUES ('{owner}','off-1',1,'prv-or',1,'mdl-1',1,'{{}}')"),
        format!("INSERT INTO offerings VALUES ('{owner}','off-2',1,'prv-or',1,'mdl-1',1,'{{}}')"),
        format!(
            "INSERT INTO offerings VALUES ('{owner}','off-anthropic',1,'prv-an',1,'mdl-1',1,'{{}}')"
        ),
        "UPDATE machines SET connection_epoch='ep-ovh' WHERE id='ovh'".into(),
    ] {
        store.execute_for_test(&stmt).await.unwrap();
    }
}

#[test]
fn admission_routes_are_classified_correctly() {
    assert_eq!(
        classify_route(&Method::GET, "/api/admission/grants/visible"),
        RouteAuth::Product
    );
    for (m, p) in [
        (Method::GET, "/api/admission/grants"),
        (Method::POST, "/api/admission/grants"),
        (Method::POST, "/api/admission/grants/grt-1/revoke"),
        (Method::GET, "/api/admission/profiles"),
        (Method::GET, "/api/admission/profiles/call_policy/default"),
        (Method::PUT, "/api/admission/profiles/call_policy/default"),
        (
            Method::POST,
            "/api/admission/profiles/call_policy/default/archive",
        ),
        (
            Method::POST,
            "/api/admission/profiles/call_policy/default/bind",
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
#[allow(clippy::too_many_lines)]
async fn admission_http_api_enforces_real_webauthn_step_up_grants_bindings_archive_ceilings_and_replay()
 {
    use crate::server::capability_exposure::test_support::OWNER_ID;
    let mut fixture = peer_notices::tests::fixture().await;
    let (provider, cardea_server) = passkey_fixture::issuer().await.unwrap();
    let issuer = provider.issuer().to_owned();
    {
        let state_mut = Arc::get_mut(&mut fixture.state).expect("unique AppState");
        state_mut.product_authentication = Arc::new(
            crate::auth_plugins::ProductAuthentication::test_default(Some(Arc::new(provider))),
        );
    }
    let state = fixture.state.clone();
    let store = state.store.as_ref().unwrap().clone();
    // Ensure owner username matches Cardea fixture account ("draven") and live permission observation.
    store
        .execute_for_test(&format!(
            "UPDATE users SET username='draven' WHERE id='{OWNER_ID}'"
        ))
        .await
        .unwrap();
    state.hub.set_setting(
        crate::admin::PERMISSIONS_SETTING.into(),
        json!({"default_role": "operator", "grants": [{"account": "draven", "role": "owner"}]}),
    );
    let perms = state.hub.observe_product_permissions("draven").unwrap();
    assert_eq!(perms.role(), AdminRole::Owner);

    store
        .start_capture(
            crate::portolan::mirror::validate_projection,
            |_, v| v,
            Some(OWNER_ID),
            true,
        )
        .await
        .unwrap();
    seed_accounts_and_agent(&store, OWNER_ID).await;

    let app = routes().with_state(state.clone());
    let now_ms = chrono::Utc::now().timestamp_millis();
    let cardea_session = crate::store::ProductUserSession {
        session_id: "cardea-sess-0123456789abcdef".into(),
        token_hash: "a".repeat(64),
        user_id: OWNER_ID.into(),
        client_kind: "browser".into(),
        principal_class: "human".into(),
        auth_provider_id: Some("cardea".into()),
        auth_issuer: Some(issuer),
        auth_subject: Some("draven".into()),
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
        "draven",
        AdminRole::Owner,
        RequestCaller::Person,
        Some(cardea_session.clone()),
        Some(perms),
    );
    let owner_agent = auth_req(
        OWNER_ID,
        "draven",
        AdminRole::Owner,
        RequestCaller::agent("sess-agent-1"),
        None,
        None,
    );
    let member = auth_req(
        "member-bob",
        "member-bob",
        AdminRole::Operator,
        RequestCaller::Person,
        None,
        None,
    );

    // 1. Account Grants (#2): spoofed `ordinary-api-key-v1` on owner-only stored account is REFUSED!
    let spoofed_grant = json!({
        "owner_confirmed": true,
        "grantee_principal": "member-bob",
        "account_id": OWNER_ONLY_ACCT,
        "credential_id": "cred-secret-99",
        "entitlement_id": "ent-2",
        "credential_schema": "ordinary-api-key-v1",
        "allowed_tasks": ["agentic"],
        "allowed_agents": ["agent-1"],
        "allowed_offerings": ["off-1"],
        "expires_at_ms": now_ms + 60_000,
    });
    let (st, _) = send(
        &app,
        Method::POST,
        "/api/admission/grants",
        Some(owner_person.clone()),
        Some(spoofed_grant),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let grant_body = json!({
        "owner_confirmed": true,
        "grantee_principal": "member-bob",
        "account_id": SHAREABLE_ACCT,
        "credential_id": "cred-secret-99",
        "entitlement_id": "ent-1",
        "credential_schema": "ordinary-api-key-v1",
        "allowed_tasks": ["agentic"],
        "allowed_agents": ["agent-1"],
        "allowed_offerings": ["off-1"],
        "scope": {"runtime": "pi", "provider": "openrouter", "credential_realm": "ordinary"},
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

    let (st, created) = send(
        &app,
        Method::POST,
        "/api/admission/grants",
        Some(owner_person.clone()),
        Some(grant_body),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{created}");
    let grant_id = created["grant"]["grant_id"].as_str().unwrap().to_owned();

    // Grantee sees redacted grant only (zero credential_id, zero owner metrics).
    let (st, vis) = send(
        &app,
        Method::GET,
        "/api/admission/grants/visible",
        Some(member.clone()),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(vis["grants"].as_array().unwrap().len(), 1);
    assert!(!vis.to_string().contains("cred-secret-99"));
    let (st, _) = send(
        &app,
        Method::GET,
        "/api/admission/metrics",
        Some(member),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let (st, _) = send(
        &app,
        Method::POST,
        &format!("/api/admission/grants/{grant_id}/revoke"),
        Some(owner_person.clone()),
        Some(json!({ "expected_revision": 1 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // R2 #6: Cross-provider offering (Anthropic offering on OpenRouter grant) -> 403!
    let (st, cross_err) = send(
        &app,
        Method::POST,
        "/api/admission/grants",
        Some(owner_person.clone()),
        Some(json!({
            "grantee_principal": "member-bob",
            "account_id": SHAREABLE_ACCT,
            "credential_id": "cred-1",
            "entitlement_id": "ent-1",
            "credential_schema": "ordinary-api-key-v1",
            "allowed_tasks": ["agentic"],
            "allowed_agents": ["agent-1"],
            "allowed_offerings": ["off-anthropic"],
            "scope": {"runtime": "pi", "provider": "openrouter", "credential_realm": "ordinary"},
            "expires_at_ms": now_ms + 3_600_000,
            "owner_confirmed": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{cross_err}");
    assert_eq!(
        cross_err["error"]["code"],
        "grant_offering_provider_mismatch"
    );

    // 2. Portolan B profiles (#1, #5, #6): reject caller-supplied step_up_proof_id/ceiling,
    //    reject forged assertion, require real WebAuthn step-up to create/widen, allow agent narrowing.
    let wide_policy = json!({
        "classes": ["interactive", "delegated"],
        "targets": ["codex", "claude"],
        "tiers": ["routine", "high"],
        "risks": ["routine", "high"],
        "efforts": ["medium", "high"],
        "lineages": ["openai", "anthropic"],
        "offerings": ["off-1", "off-2"],
        "max_depth": 3,
        "design_rounds": 3,
        "implementation_rounds": 3,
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

    // Reject removed caller-supplied step_up_proof_id / ceiling fields (deny_unknown_fields -> 422).
    let (st, _) = send(
        &app,
        Method::PUT,
        "/api/admission/profiles/call_policy/default-calls",
        Some(owner_person.clone()),
        Some(json!({
            "expected_revision": 0,
            "operation_id": "op-forged-fields",
            "fields": wide_policy,
            "step_up_proof_id": "forged",
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);

    let (st, _) = send(
        &app,
        Method::PUT,
        "/api/admission/profiles/call_policy/default-calls",
        Some(owner_person.clone()),
        Some(json!({
            "expected_revision": 0,
            "operation_id": "op-caller-ceiling",
            "fields": wide_policy,
            "ceiling": wide_policy,
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);

    // Missing step_up on create -> 428 cardea_step_up_required.
    let (st, err) = send(
        &app,
        Method::PUT,
        "/api/admission/profiles/call_policy/default-calls",
        Some(owner_person.clone()),
        Some(json!({
            "expected_revision": 0,
            "operation_id": "op-no-stepup",
            "fields": wide_policy,
        })),
    )
    .await;
    assert_eq!(st, StatusCode::PRECONDITION_REQUIRED);
    assert_eq!(err["error"]["code"], "cardea_step_up_required");

    // Forged challenge/assertion on Confirm -> 428 cardea_step_up_required.
    let (st, err) = send(
        &app,
        Method::PUT,
        "/api/admission/profiles/call_policy/default-calls",
        Some(owner_person.clone()),
        Some(json!({
            "expected_revision": 0,
            "operation_id": "op-forged-confirm",
            "fields": wide_policy,
            "step_up": {"action": "confirm", "challenge": "forged", "assertion": {"signature": "bad"}},
        })),
    )
    .await;
    assert_eq!(st, StatusCode::PRECONDITION_REQUIRED);
    assert_eq!(err["error"]["code"], "cardea_step_up_required");

    // Real WebAuthn Begin -> Confirm creates revision 1!
    let create_body = json!({
        "expected_revision": 0,
        "operation_id": "op-create-human",
        "fields": wide_policy,
    });
    let (st, v1) = send_with_real_step_up(
        &app,
        Method::PUT,
        "/api/admission/profiles/call_policy/default-calls",
        &owner_person,
        create_body.clone(),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v1}");
    assert_eq!(v1["profile"]["revision"], 1);
    assert_eq!(v1["replayed"], false);
    let rev1_digest = v1["profile"]["payload_digest"].as_str().unwrap().to_owned();

    // Sequential HTTP retry of PUT (#6): SAME operation_id + original expected_revision=0 returns 200 replayed:true!
    let (st, replayed_v1) = send(
        &app,
        Method::PUT,
        "/api/admission/profiles/call_policy/default-calls",
        Some(owner_person.clone()),
        Some(create_body),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{replayed_v1}");
    assert_eq!(replayed_v1["replayed"], true);
    assert_eq!(replayed_v1["profile"]["revision"], 1);

    // Reusing operation_id with different payload -> 409 operation_reused!
    let (st, reused_err) = send(
        &app,
        Method::PUT,
        "/api/admission/profiles/call_policy/default-calls",
        Some(owner_person.clone()),
        Some(json!({
            "expected_revision": 0,
            "operation_id": "op-create-human",
            "fields": narrow_policy,
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(reused_err["error"]["code"], "operation_reused");

    // A page that offers a passkey gets a challenge even when the change only
    // narrows; nothing is written (the agent below still finds revision 1).
    let (st, offered) = send(
        &app,
        Method::PUT,
        "/api/admission/profiles/call_policy/default-calls",
        Some(owner_person.clone()),
        Some(json!({
            "expected_revision": 1,
            "operation_id": "op-narrow-owner-begin",
            "fields": narrow_policy,
            "step_up": {"action": "begin"},
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{offered}");
    assert!(offered["publicKey"].is_object() && offered["profile"].is_null());

    // Agent strictly narrows rev 1 -> rev 2 (no step-up needed).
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
    let rev2_digest = v2["profile"]["payload_digest"].as_str().unwrap().to_owned();

    // Authoritative durable ceiling (#5): tighten user ceiling max_depth=2 -> widening to max_depth=3 is DENIED (403)!
    store
        .execute_for_test(&format!(
            r#"INSERT INTO user_preferences(owner_user_id,scope,value) VALUES ('{OWNER_ID}','p10_ceilings','{{"revision":1,"values":{{"max_depth":2}}}}')"#
        ))
        .await
        .unwrap();
    let (st, ceil_err) = send(
        &app,
        Method::PUT,
        "/api/admission/profiles/call_policy/default-calls",
        Some(owner_person.clone()),
        Some(json!({
            "expected_revision": 2,
            "operation_id": "op-over-ceiling",
            "fields": wide_policy,
        })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{ceil_err}");
    assert_eq!(ceil_err["error"]["code"], "out_of_bounds");
    // Lift user ceiling back to 8 for binding tests below.
    store
        .execute_for_test(&format!(
            "DELETE FROM user_preferences WHERE owner_user_id='{OWNER_ID}' AND scope='p10_ceilings'"
        ))
        .await
        .unwrap();

    // 3. Profile Bindings (#3): target ownership, widening comparison, step-up, Portolan journal!
    // Non-person agent cannot pre-claim nonexistent future target revision 99.
    let (st, _) = send(
        &app,
        Method::POST,
        "/api/admission/profiles/call_policy/default-calls/bind",
        Some(owner_agent.clone()),
        Some(json!({
            "target_kind": "agent",
            "target_id": "agent-1",
            "target_revision": 99,
            "profile_revision": 2,
            "payload_digest": rev2_digest,
            "operation_id": "op-bind-future-agent",
        })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Human cannot pre-claim nonexistent future target revision 99 even with real step-up (404).
    let (st, _) = send_with_real_step_up(
        &app,
        Method::POST,
        "/api/admission/profiles/call_policy/default-calls/bind",
        &owner_person,
        json!({
            "target_kind": "agent",
            "target_id": "agent-1",
            "target_revision": 99,
            "profile_revision": 1,
            "payload_digest": rev1_digest,
            "operation_id": "op-bind-future-human",
        }),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Human binds rev 1 (wider) onto agent-1 rev 1 via real WebAuthn step-up -> 201 + Portolan audit!
    let history_before_bind = store.portolan_history().await.unwrap().len();
    let (st, b1) = send_with_real_step_up(
        &app,
        Method::POST,
        "/api/admission/profiles/call_policy/default-calls/bind",
        &owner_person,
        json!({
            "target_kind": "agent",
            "target_id": "agent-1",
            "target_revision": 1,
            "profile_revision": 1,
            "payload_digest": rev1_digest,
            "operation_id": "op-bind-rev1",
        }),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{b1}");
    assert!(store.portolan_history().await.unwrap().len() > history_before_bind);

    // Agent narrows agent-1 rev 2 to rev 2 (strictly narrower than rev 1) -> 201 without step-up!
    let (st, b2) = send(
        &app,
        Method::POST,
        "/api/admission/profiles/call_policy/default-calls/bind",
        Some(owner_agent.clone()),
        Some(json!({
            "target_kind": "agent",
            "target_id": "agent-1",
            "target_revision": 2,
            "profile_revision": 2,
            "payload_digest": rev2_digest,
            "operation_id": "op-bind-rev2-agent-narrow",
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{b2}");
    assert_eq!(b2["requires_step_up"], false);

    // Agent CANNOT re-bind older wider rev 1 onto agent-1 rev 3!
    let (st, widen_bind_err) = send(
        &app,
        Method::POST,
        "/api/admission/profiles/call_policy/default-calls/bind",
        Some(owner_agent.clone()),
        Some(json!({
            "target_kind": "agent",
            "target_id": "agent-1",
            "target_revision": 3,
            "profile_revision": 1,
            "payload_digest": rev1_digest,
            "operation_id": "op-bind-rev3-agent-widen",
        })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{widen_bind_err}");
    assert_eq!(widen_bind_err["error"]["code"], "cardea_step_up_required");

    // 4. Archive (#4 & #6): refused while bound (`profile_in_use`); unreferenced profile requires
    //    real Cardea step-up and supports sequential HTTP idempotent retry!
    let (st, in_use_err) = send(
        &app,
        Method::POST,
        "/api/admission/profiles/call_policy/default-calls/archive",
        Some(owner_person.clone()),
        Some(json!({
            "expected_revision": 2,
            "operation_id": "op-archive-bound",
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "{in_use_err}");
    assert_eq!(in_use_err["error"]["code"], "profile_in_use");

    // Create a second unreferenced profile to exercise archive step-up, R2 #1 heartbeat invariance,
    // R2 #2 archive-then-bind-old refusal, and HTTP retry.
    let (st, temp_created) = send_with_real_step_up(
        &app,
        Method::PUT,
        "/api/admission/profiles/call_policy/temp-calls",
        &owner_person,
        json!({
            "expected_revision": 0,
            "operation_id": "op-temp-create",
            "fields": narrow_policy,
        }),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{temp_created}");
    let temp_rev1_digest = temp_created["profile"]["payload_digest"]
        .as_str()
        .unwrap()
        .to_owned();

    // Archiving without step_up -> 428 cardea_step_up_required!
    let (st, arch_err) = send(
        &app,
        Method::POST,
        "/api/admission/profiles/call_policy/temp-calls/archive",
        Some(owner_person.clone()),
        Some(json!({
            "expected_revision": 1,
            "operation_id": "op-temp-archive-nostep",
        })),
    )
    .await;
    assert_eq!(st, StatusCode::PRECONDITION_REQUIRED, "{arch_err}");
    assert_eq!(arch_err["error"]["code"], "cardea_step_up_required");

    // R2 #1: Real WebAuthn Begin -> invoke `machine_seen` heartbeat mutating `machines.updated_at_ms`
    // -> Confirm MUST still succeed with 200 OK (no 428 / plan_digest drift)!
    let archive_body = json!({
        "expected_revision": 1,
        "operation_id": "op-temp-archive",
    });
    let mut begin_body = archive_body.clone();
    begin_body["step_up"] = json!({"action": "begin"});
    let (begin_st, challenge_doc) = send(
        &app,
        Method::POST,
        "/api/admission/profiles/call_policy/temp-calls/archive",
        Some(owner_person.clone()),
        Some(begin_body),
    )
    .await;
    assert_eq!(begin_st, StatusCode::OK, "{challenge_doc}");
    assert!(
        store
            .machine_seen("ovh", "ep-ovh", Some(&json!({"heartbeat": 42})))
            .await
            .unwrap()
    );
    let pk_challenge = challenge_doc["publicKey"]["challenge"].as_str().unwrap();
    let handle = challenge_doc["challenge"].as_str().unwrap();
    let mut confirm_body = archive_body.clone();
    confirm_body["step_up"] = json!({
        "action": "confirm",
        "challenge": handle,
        "assertion": passkey_fixture::assertion(pk_challenge),
    });
    let (st, archived) = send(
        &app,
        Method::POST,
        "/api/admission/profiles/call_policy/temp-calls/archive",
        Some(owner_person.clone()),
        Some(confirm_body),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{archived}");
    assert_eq!(archived["status"], "archived");
    assert_eq!(archived["replayed"], false);
    assert_eq!(archived["profile"]["archived"], true);

    // R2 #2: Attempting to bind older unarchived rev 1 of now-archived `temp-calls` -> 409 `profile_archived`!
    let (st, bind_arch_err) = send(
        &app,
        Method::POST,
        "/api/admission/profiles/call_policy/temp-calls/bind",
        Some(owner_person.clone()),
        Some(json!({
            "target_kind": "agent",
            "target_id": "agent-1",
            "target_revision": 3,
            "profile_revision": 1,
            "payload_digest": temp_rev1_digest,
            "operation_id": "op-bind-archived-old-rev",
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT, "{bind_arch_err}");
    assert_eq!(bind_arch_err["error"]["code"], "profile_archived");

    // Sequential HTTP retry of Archive with original expected_revision=1 -> 200 replayed:true!
    let (st, arch_replay) = send(
        &app,
        Method::POST,
        "/api/admission/profiles/call_policy/temp-calls/archive",
        Some(owner_person.clone()),
        Some(archive_body),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{arch_replay}");
    assert_eq!(arch_replay["replayed"], true);
    assert_eq!(arch_replay["profile"]["archived"], true);

    // 5. Owner metrics (#8, R2 #5): settled, reserved, unknown, tightest remaining over current UTC day.
    let today_win = chrono::Utc::now().format("%Y-%m-%d").to_string();
    store
        .p10_hold_bound(
            &["global"],
            &["launch"],
            &NewP10Reservation {
                owner_user_id: OWNER_ID.into(),
                operation_id: "op-http-m1".into(),
                effect_id: "eff-http-m1".into(),
                pool: "pool-api".into(),
                window_id: today_win.clone(),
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
        window_id: today_win,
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
    assert_eq!(metrics["tightest_remaining_usd_micros"], 42_500);
    assert_eq!(metrics["total_remaining_usd_micros"], 42_500);
    assert_eq!(metrics["live_cutover_enabled"], false);

    cardea_server.abort();
}

#[tokio::test]
async fn an_owner_without_an_app_passkey_is_told_to_add_one() {
    use crate::server::capability_exposure::test_support::OWNER_ID;
    let mut fixture = peer_notices::tests::fixture().await;
    let (provider, cardea) = passkey_fixture::issuer_without_passkeys().await.unwrap();
    let issuer = provider.issuer().to_owned();
    Arc::get_mut(&mut fixture.state)
        .expect("unique AppState")
        .product_authentication = Arc::new(
        crate::auth_plugins::ProductAuthentication::test_default(Some(Arc::new(provider))),
    );
    let state = fixture.state.clone();
    state.hub.set_setting(
        crate::admin::PERMISSIONS_SETTING.into(),
        json!({"default_role": "operator", "grants": [{"account": "draven", "role": "owner"}]}),
    );
    let now = chrono::Utc::now().timestamp_millis();
    let session = crate::store::ProductUserSession {
        session_id: "cardea-sess-0123456789abcdef".into(),
        token_hash: "a".repeat(64),
        user_id: OWNER_ID.into(),
        client_kind: "browser".into(),
        principal_class: "human".into(),
        auth_provider_id: Some("cardea".into()),
        auth_issuer: Some(issuer),
        auth_subject: Some("draven".into()),
        auth_sid: None,
        id_token_ciphertext: None,
        user_agent: None,
        created_at_ms: now - 1_000,
        last_seen_at_ms: now,
        expires_at_ms: now + 3_600_000,
        passkey_verified_at_ms: None,
        primary_authenticated_at_ms: now,
        primary_auth_method: Some("cardea".into()),
        revoked_at_ms: None,
        revoke_reason: None,
    };
    let owner = auth_req(
        OWNER_ID,
        "draven",
        AdminRole::Owner,
        RequestCaller::Person,
        Some(session),
        state.hub.observe_product_permissions("draven"),
    );
    let refused = preferences::step_up::authorize(
        &state,
        &owner,
        &preferences::Challenges::default(),
        Some(SocketAddr::from(([127, 0, 0, 1], 4040))),
        "sha256:plan".into(),
        &preferences::step_up::StepUp::Begin,
        crate::store::portolan::authorization::Purpose::Blueprint,
    )
    .await;
    assert_eq!(refused.err(), Some(preferences::step_up::NO_PASSKEY));
    assert!(
        preferences::step_up::advice(preferences::step_up::NO_PASSKEY).contains("Add app passkey")
    );
    // Legacy Cardea profile refuses v4 step-up actions.
    let v4_on_legacy = preferences::step_up::authorize(
        &state,
        &owner,
        &preferences::Challenges::default(),
        Some(SocketAddr::from(([127, 0, 0, 1], 4040))),
        "a".repeat(64),
        &preferences::step_up::StepUp::V4Begin {
            intent_id: "AAAAAAAAAAAAAAAAAAAAAA".into(),
        },
        crate::store::portolan::authorization::Purpose::Blueprint,
    )
    .await;
    assert_eq!(v4_on_legacy.err(), Some("step_up_required"));
    cardea.abort();
}

#[tokio::test]
async fn cardea_v4_step_up_names_its_protocol_and_validates_v4_inputs() {
    let root = tempfile::tempdir().unwrap();
    check_review_offer(crate::oidc::cardea_v4::cardea_v4_provider(root.path())).await;
}

#[tokio::test]
async fn cardea_v1_step_up_keeps_the_browser_review_protocol() {
    let root = tempfile::tempdir().unwrap();
    check_review_offer(crate::cardea_fixture::v1_provider(root.path(), 1)).await;
}

async fn check_review_offer(provider: Arc<crate::oidc::OidcProvider>) {
    use crate::server::capability_exposure::test_support::OWNER_ID;
    let mut fixture = peer_notices::tests::fixture().await;
    let issuer = provider.issuer().to_owned();
    Arc::get_mut(&mut fixture.state)
        .expect("unique AppState")
        .product_authentication = Arc::new(
        crate::auth_plugins::ProductAuthentication::test_default(Some(provider)),
    );
    let state = fixture.state.clone();
    state.hub.set_setting(
        crate::admin::PERMISSIONS_SETTING.into(),
        json!({"default_role": "operator", "grants": [{"account": "operator", "role": "owner"}]}),
    );
    let now = chrono::Utc::now().timestamp_millis();
    let session = crate::store::ProductUserSession {
        session_id: "cardea-v4-sess-0123456789ab".into(),
        token_hash: "b".repeat(64),
        user_id: OWNER_ID.into(),
        client_kind: "browser".into(),
        principal_class: "human".into(),
        auth_provider_id: Some("cardea".into()),
        auth_issuer: Some(issuer),
        auth_subject: Some("owner".into()),
        auth_sid: None,
        id_token_ciphertext: None,
        user_agent: None,
        created_at_ms: now - 1_000,
        last_seen_at_ms: now,
        expires_at_ms: now + 3_600_000,
        passkey_verified_at_ms: None,
        primary_authenticated_at_ms: now,
        primary_auth_method: Some("cardea".into()),
        revoked_at_ms: None,
        revoke_reason: None,
    };
    let owner = auth_req(
        OWNER_ID,
        "operator",
        AdminRole::Owner,
        RequestCaller::Person,
        Some(session),
        state.hub.observe_product_permissions("operator"),
    );
    let legacy_begin = preferences::step_up::authorize(
        &state,
        &owner,
        &preferences::Challenges::default(),
        Some(SocketAddr::from(([127, 0, 0, 1], 4040))),
        "a".repeat(64),
        &preferences::step_up::StepUp::Begin,
        crate::store::portolan::authorization::Purpose::Blueprint,
    )
    .await;
    let Ok(preferences::step_up::Proof::Challenge(offer)) = legacy_begin else {
        panic!("a Principal profile must offer the browser review protocol");
    };
    assert_eq!(offer["protocol"], "v4");
    assert!(offer.get("publicKey").is_none() && offer.get("request_id").is_none());

    let bad_intent = preferences::step_up::authorize(
        &state,
        &owner,
        &preferences::Challenges::default(),
        Some(SocketAddr::from(([127, 0, 0, 1], 4040))),
        "a".repeat(64),
        &preferences::step_up::StepUp::V4Begin {
            intent_id: "not-a-valid-intent".into(),
        },
        crate::store::portolan::authorization::Purpose::Blueprint,
    )
    .await;
    assert_eq!(bad_intent.err(), Some("step_up_required"));
}
