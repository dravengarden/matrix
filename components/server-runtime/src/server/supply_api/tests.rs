use super::*;
use crate::admin::AdminRole;
use crate::product_auth::ProductPrincipal;
use crate::prompt_origin::RequestCaller;
use crate::server::capability_exposure::test_support::OWNER_ID;
use crate::store::supply::{Card, Evidence, Lineage, Protocol, Task};
use crate::supply::descriptor::{self, Auth, Protocol as DescriptorProtocol};
use axum::body::to_bytes;
use axum::http::Request;
use std::net::{IpAddr, Ipv4Addr};
use tower::ServiceExt as _;

const OTHER_OWNER: &str = "owner-other";
const RELACE_ACCOUNT: &str = "22222222-2222-4222-8222-222222222222";
const OPENROUTER_ACCOUNT: &str = "33333333-3333-4333-8333-333333333333";

struct FixedPublicResolver;
impl Resolver for FixedPublicResolver {
    fn resolve(&self, _host: &str) -> anyhow::Result<Resolution> {
        Ok(Resolution {
            aliases: Vec::new(),
            addresses: vec![IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))],
        })
    }
}

struct PrivateIpResolver;
impl Resolver for PrivateIpResolver {
    fn resolve(&self, _host: &str) -> anyhow::Result<Resolution> {
        Ok(Resolution {
            aliases: Vec::new(),
            addresses: vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5))],
        })
    }
}

fn auth_as(owner: &str, role: AdminRole, caller: RequestCaller) -> AuthenticatedProductRequest {
    AuthenticatedProductRequest {
        principal: ProductPrincipal {
            user_id: owner.to_owned(),
            username: owner.to_owned(),
            role,
        },
        caller,
        cookie_session: None,
        device_identity: None,
        permissions: None,
    }
}

fn owner_auth(owner: &str) -> AuthenticatedProductRequest {
    auth_as(owner, AdminRole::Owner, RequestCaller::Person)
}

async fn read_json(response: Response) -> (StatusCode, Value, String) {
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    let json = serde_json::from_str(&text).unwrap_or(Value::Null);
    (status, json, text)
}

async fn seed_account_and_agent(
    store: &Store,
    owner: &str,
    account_id: &str,
    provider_key: &str,
    agent_name: &str,
) -> Pin {
    let reg = format!(
        r#"{{"revision":1,"accounts":[{{"id":"{account_id}","provider_id":"matrix-pi","label":"{provider_key} API","enabled":true,"portable_credentials":true}}],"defaults":{{}}}}"#
    );
    store
        .execute_for_test(&format!(
            "INSERT OR REPLACE INTO provider_account_registries VALUES ('{owner}',1,'{reg}')"
        ))
        .await
        .unwrap();
    store
        .execute_for_test(&format!(
            "INSERT OR REPLACE INTO account_metadata VALUES ('{owner}','{account_id}','{provider_key}','api_key','ordinary-api-key-v1','portable','ready',1,'matrix-pi',NULL,NULL)"
        ))
        .await
        .unwrap();
    let def = serde_json::from_value(json!({
        "runtime": "pi",
        "backend_id": "pi.openai_chat",
        "account_id": account_id,
        "model": null,
        "effort": null,
        "override_policy": {},
        "placement": {},
        "tools": [],
        "mcp_bindings": [],
        "skills": [],
        "budgets": {},
        "concurrency": 1,
        "roles": [],
        "unattended_eligible": false
    }))
    .unwrap();
    let id = store
        .create_agent(owner, agent_name, &def, None)
        .await
        .unwrap();
    Pin { id, revision: 1 }
}

async fn seed_openrouter_offerings(store: &Store, owner: &str) -> (Pin, Pin, Pin) {
    let d = descriptor::openrouter().unwrap();
    let provider = d
        .register(store, owner, None, &FixedPublicResolver)
        .await
        .unwrap();
    let model = store
        .append_supply(
            owner,
            None,
            &Card::Model {
                canonical_id: "claude-opus-4.6".into(),
                maker: "anthropic".into(),
                lineage: Lineage::Exact,
            },
        )
        .await
        .unwrap();
    let zdr_offering = store
        .append_supply(
            owner,
            None,
            &Card::Offering {
                provider: provider.clone(),
                model: model.clone(),
                remote_id: "anthropic/claude-opus-4.6".into(),
                endpoint: d.endpoint(None).unwrap().to_string(),
                protocol: Protocol::OpenaiChat,
                pricing_revision: 1,
                context_window: 200_000,
                data_policy: "zdr".into(),
                capabilities: [
                    ("agentic".into(), Evidence::Verified),
                    ("zdr".into(), Evidence::Verified),
                ]
                .into(),
                task: Task::Agentic,
                serving_hosts: vec!["anthropic".into(), "fireworks".into()],
            },
        )
        .await
        .unwrap();
    let std_offering = store
        .append_supply(
            owner,
            None,
            &Card::Offering {
                provider: provider.clone(),
                model,
                remote_id: "deepseek/deepseek-r1".into(),
                endpoint: d.endpoint(None).unwrap().to_string(),
                protocol: Protocol::OpenaiChat,
                pricing_revision: 1,
                context_window: 128_000,
                data_policy: "standard".into(),
                capabilities: [("agentic".into(), Evidence::Verified)].into(),
                task: Task::Agentic,
                serving_hosts: vec!["fireworks".into()],
            },
        )
        .await
        .unwrap();
    (provider, zdr_offering, std_offering)
}

async fn seed_relace_offerings(store: &Store, owner: &str) -> (Pin, Pin) {
    let d = descriptor::relace().unwrap();
    let provider = d
        .register(store, owner, None, &FixedPublicResolver)
        .await
        .unwrap();
    let embed_model = store
        .append_supply(
            owner,
            None,
            &Card::Model {
                canonical_id: "relace-embed-v1".into(),
                maker: "relace".into(),
                lineage: Lineage::Exact,
            },
        )
        .await
        .unwrap();
    let embed_offering = store
        .append_supply(
            owner,
            None,
            &Card::Offering {
                provider,
                model: embed_model,
                remote_id: "relace-embed-v1".into(),
                endpoint: "https://api.relace.run/v1/code/embed".into(),
                protocol: Protocol::EmbeddingsV1,
                pricing_revision: 1,
                context_window: 8_192,
                data_policy: "standard".into(),
                capabilities: [("embed".into(), Evidence::Verified)].into(),
                task: Task::Embed,
                serving_hosts: Vec::new(),
            },
        )
        .await
        .unwrap();
    (
        Pin {
            id: embed_offering.id.clone(),
            revision: embed_offering.revision,
        },
        embed_offering,
    )
}

#[test]
fn supply_routes_classify_closed_and_fail_closed_on_unknown_subpaths() {
    assert_eq!(
        classify_route(&Method::GET, "/api/supply/overview"),
        RouteAuth::ProductOperator
    );
    assert_eq!(
        classify_route(&Method::POST, "/api/supply/custom-endpoints"),
        RouteAuth::ProductOperator
    );
    assert_eq!(
        classify_route(&Method::POST, "/api/supply/tool-grants"),
        RouteAuth::ProductOperator
    );
    assert_eq!(
        classify_route(&Method::POST, "/api/supply/tool-grants/stg-123/revoke"),
        RouteAuth::ProductOperator
    );
    assert_eq!(
        classify_route(&Method::POST, "/api/supply/serving-host-pins"),
        RouteAuth::ProductOperator
    );
    assert_eq!(
        classify_route(&Method::GET, "/api/supply/custom-endpoints"),
        RouteAuth::AdminOperator
    );
    assert_eq!(
        classify_route(&Method::POST, "/api/supply/unknown"),
        RouteAuth::AdminOperator
    );
}

#[tokio::test]
async fn supply_endpoints_enforce_auth_owner_only_and_cross_owner_isolation() {
    let fixture = peer_notices::tests::fixture().await;
    let state = fixture.state.clone();
    let store = state.store.as_ref().unwrap();
    let (_provider, zdr_offering, _std_offering) = seed_openrouter_offerings(store, OWNER_ID).await;
    let _agent =
        seed_account_and_agent(store, OWNER_ID, OPENROUTER_ACCOUNT, "openrouter", "Coder").await;

    let app = routes().with_state(state.clone());

    // Unauthenticated -> 401
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/api/supply/overview")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // Non-owner role (Operator) -> 403
    let mut op_req = Request::builder()
        .method(Method::GET)
        .uri("/api/supply/overview")
        .body(Body::empty())
        .unwrap();
    op_req.extensions_mut().insert(auth_as(
        OWNER_ID,
        AdminRole::Operator,
        RequestCaller::Person,
    ));
    let res = app.clone().oneshot(op_req).await.unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    // Non-person caller (Agent) -> 403
    let mut agent_req = Request::builder()
        .method(Method::GET)
        .uri("/api/supply/overview")
        .body(Body::empty())
        .unwrap();
    agent_req.extensions_mut().insert(auth_as(
        OWNER_ID,
        AdminRole::Owner,
        RequestCaller::Agent {
            session_id: "sess-1".into(),
        },
    ));
    let res = app.clone().oneshot(agent_req).await.unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    // Foreign owner sees empty overview (zero rows from OWNER_ID)
    let mut foreign_req = Request::builder()
        .method(Method::GET)
        .uri("/api/supply/overview")
        .body(Body::empty())
        .unwrap();
    foreign_req.extensions_mut().insert(owner_auth(OTHER_OWNER));
    let (status, foreign_body, _) =
        read_json(app.clone().oneshot(foreign_req).await.unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(foreign_body["providers"].as_array().unwrap().len(), 0);
    assert_eq!(foreign_body["offerings"].as_array().unwrap().len(), 0);
    assert_eq!(foreign_body["agents"].as_array().unwrap().len(), 0);

    // Foreign owner cannot save a serving host pin on OWNER_ID's offering -> 404
    let mut foreign_pin = Request::builder()
        .method(Method::POST)
        .uri("/api/supply/serving-host-pins")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "offering_id": zdr_offering.id,
                "offering_revision": zdr_offering.revision,
                "pinned_hosts": ["anthropic"],
                "allow_fallbacks": false,
                "require_zdr": true,
                "data_collection_deny": true
            })
            .to_string(),
        ))
        .unwrap();
    foreign_pin.extensions_mut().insert(owner_auth(OTHER_OWNER));
    let (status, _, _) = read_json(app.clone().oneshot(foreign_pin).await.unwrap()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Owner A sees paged offerings accurately
    let mut page1_req = Request::builder()
        .method(Method::GET)
        .uri("/api/supply/overview?limit=1")
        .body(Body::empty())
        .unwrap();
    page1_req.extensions_mut().insert(owner_auth(OWNER_ID));
    let (status, page1, _) = read_json(app.clone().oneshot(page1_req).await.unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page1["offerings"].as_array().unwrap().len(), 1);
    assert_eq!(page1["offerings_page"]["has_more"], json!(true));
    let cursor = page1["offerings_page"]["next_cursor"].as_str().unwrap();

    let mut page2_req = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/supply/overview?limit=1&after={cursor}"))
        .body(Body::empty())
        .unwrap();
    page2_req.extensions_mut().insert(owner_auth(OWNER_ID));
    let (status, page2, _) = read_json(app.oneshot(page2_req).await.unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page2["offerings"].as_array().unwrap().len(), 1);
    assert_eq!(page2["offerings_page"]["has_more"], json!(false));
}

#[tokio::test]
async fn custom_endpoint_create_update_origin_gate_ssrf_and_secret_redaction() {
    let fixture = peer_notices::tests::fixture().await;
    let state = fixture.state.clone();
    let store = state.store.as_ref().unwrap();
    let secret_v1 = "sk-custom-super-secret-token-v1-never-leak";
    let secret_v2 = "sk-custom-super-secret-token-v2-never-leak";
    let secret_v3 = "sk-custom-super-secret-token-v3-never-leak";

    // Reserved Anthropic host rejected before persistence
    let reserved = save_custom_endpoint_with_resolver(
        &state,
        store,
        OWNER_ID,
        SaveCustomEndpointRequest {
            provider_key: "custom-lab".into(),
            label: "Bad Reserved".into(),
            base_url: "https://api.anthropic.com/v1/messages".into(),
            protocol: DescriptorProtocol::AnthropicMessages,
            auth: Auth::Bearer,
            models: vec!["claude".into()],
            api_token: secret_v1.into(),
            account_id: None,
            expected_revision: None,
            provider_id: None,
            provider_revision: None,
            credential_generation: None,
            owner_confirmed_origin_change: false,
        },
        &FixedPublicResolver,
    )
    .await;
    let (status, _, raw_text) = read_json(reserved).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(!raw_text.contains(secret_v1));

    // Private DNS IP rejected (SSRF guard)
    let private_ip = save_custom_endpoint_with_resolver(
        &state,
        store,
        OWNER_ID,
        SaveCustomEndpointRequest {
            provider_key: "custom-lab".into(),
            label: "Private SSRF".into(),
            base_url: "https://internal.example.org/v1/chat/completions".into(),
            protocol: DescriptorProtocol::OpenaiChat,
            auth: Auth::Bearer,
            models: vec!["llama-3".into()],
            api_token: secret_v1.into(),
            account_id: None,
            expected_revision: None,
            provider_id: None,
            provider_revision: None,
            credential_generation: None,
            owner_confirmed_origin_change: false,
        },
        &PrivateIpResolver,
    )
    .await;
    assert_eq!(private_ip.status(), StatusCode::BAD_REQUEST);

    // Create rev 1 succeeds and redacts API key
    let created = save_custom_endpoint_with_resolver(
        &state,
        store,
        OWNER_ID,
        SaveCustomEndpointRequest {
            provider_key: "custom-lab".into(),
            label: "Lab LLM".into(),
            base_url: "https://llm-a.example.org/v1/chat/completions".into(),
            protocol: DescriptorProtocol::OpenaiChat,
            auth: Auth::Bearer,
            models: vec!["llama-3".into()],
            api_token: secret_v1.into(),
            account_id: None,
            expected_revision: None,
            provider_id: None,
            provider_revision: None,
            credential_generation: None,
            owner_confirmed_origin_change: false,
        },
        &FixedPublicResolver,
    )
    .await;
    let (status, body, text) = read_json(created).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["revision"], json!(1));
    assert_eq!(body["credential_generation"], json!(1));
    assert_eq!(body["origin"], json!("https://llm-a.example.org"));
    assert!(!text.contains(secret_v1));

    // Same-origin update to rev 2 succeeds without origin confirmation
    let updated = save_custom_endpoint_with_resolver(
        &state,
        store,
        OWNER_ID,
        SaveCustomEndpointRequest {
            provider_key: "custom-lab".into(),
            label: "Lab LLM v2".into(),
            base_url: "https://llm-a.example.org/v2/chat/completions".into(),
            protocol: DescriptorProtocol::OpenaiChat,
            auth: Auth::Bearer,
            models: vec!["llama-3".into(), "qwen-2.5".into()],
            api_token: secret_v2.into(),
            account_id: None,
            expected_revision: None,
            provider_id: None,
            provider_revision: None,
            credential_generation: None,
            owner_confirmed_origin_change: false,
        },
        &FixedPublicResolver,
    )
    .await;
    let (status, body, text) = read_json(updated).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["revision"], json!(2));
    assert_eq!(body["credential_generation"], json!(2));
    assert_eq!(body["path"], json!("/v2/chat/completions"));
    assert!(!text.contains(secret_v2));

    // Origin change without confirmation is refused (409)
    let unconfirmed_origin = save_custom_endpoint_with_resolver(
        &state,
        store,
        OWNER_ID,
        SaveCustomEndpointRequest {
            provider_key: "custom-lab".into(),
            label: "Lab LLM Moved".into(),
            base_url: "https://llm-b.example.org/v1/chat/completions".into(),
            protocol: DescriptorProtocol::OpenaiChat,
            auth: Auth::Bearer,
            models: vec!["llama-3".into()],
            api_token: secret_v3.into(),
            account_id: None,
            expected_revision: None,
            provider_id: None,
            provider_revision: None,
            credential_generation: None,
            owner_confirmed_origin_change: false,
        },
        &FixedPublicResolver,
    )
    .await;
    let (status, err_body, text) = read_json(unconfirmed_origin).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        err_body["error"]["code"],
        json!("origin_change_confirmation_required")
    );
    assert!(!text.contains(secret_v3));

    // Origin change WITH explicit confirmation succeeds (rev 3, gen 3)
    let confirmed_origin = save_custom_endpoint_with_resolver(
        &state,
        store,
        OWNER_ID,
        SaveCustomEndpointRequest {
            provider_key: "custom-lab".into(),
            label: "Lab LLM Moved".into(),
            base_url: "https://llm-b.example.org/v1/chat/completions".into(),
            protocol: DescriptorProtocol::OpenaiChat,
            auth: Auth::Bearer,
            models: vec!["llama-3".into()],
            api_token: secret_v3.into(),
            account_id: None,
            expected_revision: None,
            provider_id: None,
            provider_revision: None,
            credential_generation: None,
            owner_confirmed_origin_change: true,
        },
        &FixedPublicResolver,
    )
    .await;
    let (status, body, text) = read_json(confirmed_origin).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["revision"], json!(3));
    assert_eq!(body["credential_generation"], json!(3));
    assert_eq!(body["origin"], json!("https://llm-b.example.org"));
    assert!(!text.contains(secret_v3));

    // Overview returns redacted custom endpoint metadata with zero secrets
    let app = routes().with_state(state);
    let mut overview_req = Request::builder()
        .method(Method::GET)
        .uri("/api/supply/overview")
        .body(Body::empty())
        .unwrap();
    overview_req.extensions_mut().insert(owner_auth(OWNER_ID));
    let (status, overview, overview_text) =
        read_json(app.oneshot(overview_req).await.unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(overview["custom_endpoints"].as_array().unwrap().len(), 1);
    assert_eq!(overview["custom_endpoints"][0]["revision"], json!(3));
    assert_eq!(
        overview["custom_endpoints"][0]["origin"],
        json!("https://llm-b.example.org")
    );
    assert!(!overview_text.contains(secret_v1));
    assert!(!overview_text.contains(secret_v2));
    assert!(!overview_text.contains(secret_v3));
}

#[tokio::test]
async fn relace_tool_grant_issue_stale_revision_refusal_and_revoke() {
    let fixture = peer_notices::tests::fixture().await;
    let state = fixture.state.clone();
    let store = state.store.as_ref().unwrap();
    let agent =
        seed_account_and_agent(store, OWNER_ID, RELACE_ACCOUNT, "relace", "Relace Agent").await;
    let (_embed_pin, embed_offering) = seed_relace_offerings(store, OWNER_ID).await;

    // Bump agent revision from 1 to 2 so revision 1 is stale
    let loaded = store.agent(OWNER_ID, &agent.id).await.unwrap().unwrap();
    store
        .revise_agent(
            OWNER_ID,
            &agent.id,
            1,
            "Relace Agent v2",
            &loaded.definition,
            false,
        )
        .await
        .unwrap();

    let app = routes().with_state(state.clone());
    let expires = now_ms() + 3_600_000;

    // Stale agent revision (1 != 2) refused with 409
    let mut stale_req = Request::builder()
        .method(Method::POST)
        .uri("/api/supply/tool-grants")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "owner_confirmed": true,
                "agent_id": agent.id,
                "agent_revision": 1,
                "task": "embed",
                "offering_id": embed_offering.id,
                "offering_revision": embed_offering.revision,
                "usd_cap_micros": 2_000_000,
                "expires_at_ms": expires
            })
            .to_string(),
        ))
        .unwrap();
    stale_req.extensions_mut().insert(owner_auth(OWNER_ID));
    let (status, err_body, _) = read_json(app.clone().oneshot(stale_req).await.unwrap()).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(err_body["error"]["code"], json!("stale_agent_revision"));

    // Exact current revision (2) succeeds and keeps agent_initiated_use untouched (None -> false)
    let mut issue_req = Request::builder()
        .method(Method::POST)
        .uri("/api/supply/tool-grants")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "owner_confirmed": true,
                "agent_id": agent.id,
                "agent_revision": 2,
                "task": "embed",
                "offering_id": embed_offering.id,
                "offering_revision": embed_offering.revision,
                "usd_cap_micros": 2_000_000,
                "expires_at_ms": expires
            })
            .to_string(),
        ))
        .unwrap();
    issue_req.extensions_mut().insert(owner_auth(OWNER_ID));
    let (status, grant, _) = read_json(app.clone().oneshot(issue_req).await.unwrap()).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(grant["agent_revision"], json!(2));
    assert_eq!(grant["usd_cap_micros"], json!(2_000_000));
    assert_eq!(grant["revoked"], json!(false));
    let grant_id = grant["grant_id"].as_str().unwrap().to_owned();

    let meta = store
        .account_metadata(OWNER_ID, RELACE_ACCOUNT)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(meta.agent_initiated_use, None);

    // Foreign owner cannot revoke OWNER_ID's grant -> 404
    let mut foreign_revoke = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/supply/tool-grants/{grant_id}/revoke"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "owner_confirmed": true }).to_string()))
        .unwrap();
    foreign_revoke
        .extensions_mut()
        .insert(owner_auth(OTHER_OWNER));
    assert_eq!(
        app.clone().oneshot(foreign_revoke).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );

    // Owner revokes grant -> 200, second revoke -> 409
    let mut revoke_req = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/supply/tool-grants/{grant_id}/revoke"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "owner_confirmed": true }).to_string()))
        .unwrap();
    revoke_req.extensions_mut().insert(owner_auth(OWNER_ID));
    let (status, revoked, _) = read_json(app.clone().oneshot(revoke_req).await.unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(revoked["revoked"], json!(true));

    let mut double_revoke = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/supply/tool-grants/{grant_id}/revoke"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "owner_confirmed": true }).to_string()))
        .unwrap();
    double_revoke.extensions_mut().insert(owner_auth(OWNER_ID));
    assert_eq!(
        app.oneshot(double_revoke).await.unwrap().status(),
        StatusCode::CONFLICT
    );
}

#[tokio::test]
async fn serving_host_pins_validate_enforce_zdr_and_persist_per_owner() {
    let fixture = peer_notices::tests::fixture().await;
    let state = fixture.state.clone();
    let store = state.store.as_ref().unwrap();
    let (_provider, zdr_offering, std_offering) = seed_openrouter_offerings(store, OWNER_ID).await;
    let agent =
        seed_account_and_agent(store, OWNER_ID, OPENROUTER_ACCOUNT, "openrouter", "OR").await;
    let app = routes().with_state(state);

    // Relaxed fallback pin refused -> 400
    let mut bad_fallback = Request::builder()
        .method(Method::POST)
        .uri("/api/supply/serving-host-pins")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "offering_id": zdr_offering.id,
                "offering_revision": zdr_offering.revision,
                "pinned_hosts": ["anthropic"],
                "allow_fallbacks": true,
                "require_zdr": true,
                "data_collection_deny": true
            })
            .to_string(),
        ))
        .unwrap();
    bad_fallback.extensions_mut().insert(owner_auth(OWNER_ID));
    assert_eq!(
        app.clone().oneshot(bad_fallback).await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );

    // Unenforceable ZDR on standard offering refused -> 400
    let mut bad_zdr = Request::builder()
        .method(Method::POST)
        .uri("/api/supply/serving-host-pins")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "offering_id": std_offering.id,
                "offering_revision": std_offering.revision,
                "pinned_hosts": ["fireworks"],
                "allow_fallbacks": false,
                "require_zdr": true,
                "data_collection_deny": true
            })
            .to_string(),
        ))
        .unwrap();
    bad_zdr.extensions_mut().insert(owner_auth(OWNER_ID));
    assert_eq!(
        app.clone().oneshot(bad_zdr).await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );

    // Unknown serving host refused -> 400
    let mut bad_host = Request::builder()
        .method(Method::POST)
        .uri("/api/supply/serving-host-pins")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "offering_id": zdr_offering.id,
                "offering_revision": zdr_offering.revision,
                "pinned_hosts": ["not-listed-host"],
                "allow_fallbacks": false,
                "require_zdr": false,
                "data_collection_deny": false
            })
            .to_string(),
        ))
        .unwrap();
    bad_host.extensions_mut().insert(owner_auth(OWNER_ID));
    assert_eq!(
        app.clone().oneshot(bad_host).await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );

    // Valid pin persists and appears in owner's overview
    let mut good_pin = Request::builder()
        .method(Method::POST)
        .uri("/api/supply/serving-host-pins")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "offering_id": zdr_offering.id,
                "offering_revision": zdr_offering.revision,
                "agent_id": agent.id,
                "agent_revision": agent.revision,
                "pinned_hosts": ["anthropic"],
                "allow_fallbacks": false,
                "require_zdr": true,
                "data_collection_deny": true
            })
            .to_string(),
        ))
        .unwrap();
    good_pin.extensions_mut().insert(owner_auth(OWNER_ID));
    let (status, saved, _) = read_json(app.clone().oneshot(good_pin).await.unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(saved["pinned_hosts"], json!(["anthropic"]));
    assert_eq!(saved["require_zdr"], json!(true));
    assert_eq!(saved["allow_fallbacks"], json!(false));

    let mut overview_req = Request::builder()
        .method(Method::GET)
        .uri("/api/supply/overview")
        .body(Body::empty())
        .unwrap();
    overview_req.extensions_mut().insert(owner_auth(OWNER_ID));
    let (status, overview, _) = read_json(app.oneshot(overview_req).await.unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(overview["serving_host_pins"].as_array().unwrap().len(), 1);
    assert_eq!(
        overview["serving_host_pins"][0]["pinned_hosts"],
        json!(["anthropic"])
    );
    assert_eq!(overview["agents"][0]["current_revision"], json!(1));
}
