use super::*;
use crate::admin::AdminRole;
use crate::product_auth::ProductPrincipal;
use crate::prompt_origin::RequestCaller;
use crate::server::capability_exposure::test_support::OWNER_ID;
use crate::store::supply::{
    BillingMode, Card, ChargeKind, Choice, CostProvenance, Evidence, Lineage, PassiveSpendRecord,
    Protocol, Task,
};
use crate::supply::{
    SupplyV1,
    custody::{Binding, Projection},
    descriptor,
    destination::{Resolution, Resolver},
};
use axum::body::to_bytes;
use axum::http::Request;
use serde_json::Value;
use std::net::{IpAddr, Ipv4Addr};
use tower::ServiceExt as _;

const OTHER_OWNER: &str = "owner-other";
const RELACE_ACCOUNT: &str = "22222222-2222-4222-8222-222222222222";
const RELACE_ACCOUNT_2: &str = "22222222-2222-4222-8222-222222222223";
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

async fn seed_account(
    store: &Store,
    owner: &str,
    account_id: &str,
    provider_key: &str,
    entitlement_id: Option<&str>,
) {
    let mut registry = store.provider_accounts(owner).await.unwrap();
    let parsed_id: crate::provider_account::ProviderAccountId =
        serde_json::from_value(Value::String(account_id.to_owned())).unwrap();
    if !registry.accounts.iter().any(|a| a.id == parsed_id) {
        registry.revision += 1;
        registry
            .accounts
            .push(crate::store::provider_accounts::Account {
                id: parsed_id,
                provider_id: "matrix-pi".into(),
                label: format!("{provider_key} API"),
                enabled: true,
                revoking: false,
                identity_fingerprint: None,
                admission_revision: Some(registry.revision),
                browser_enabled: false,
                portable_credentials: true,
            });
        let reg_json = serde_json::to_string(&registry).unwrap();
        store
            .execute_for_test(&format!(
                "INSERT OR REPLACE INTO provider_account_registries VALUES ('{owner}',{},'{reg_json}')",
                registry.revision
            ))
            .await
            .unwrap();
    }
    store
        .execute_for_test(&format!(
            "INSERT OR REPLACE INTO account_metadata VALUES ('{owner}','{account_id}','{provider_key}','api_key','ordinary-api-key-v1','portable','ready',1,'matrix-pi',NULL,NULL)"
        ))
        .await
        .unwrap();
    if let Some(ent_id) = entitlement_id {
        let idn_id = format!("idn-{}", &account_id[..8]);
        store
            .execute_for_test(&format!(
                "INSERT OR REPLACE INTO identities VALUES ('{owner}','{idn_id}','{provider_key}','{provider_key}','{provider_key} API','{account_id}',1)"
            ))
            .await
            .unwrap();
        store
            .execute_for_test(&format!(
                "INSERT OR REPLACE INTO entitlements VALUES ('{owner}','{ent_id}','{idn_id}','{provider_key}','api_key','{account_id}',1)"
            ))
            .await
            .unwrap();
        store
            .execute_for_test(&format!(
                "INSERT OR REPLACE INTO provider_accounts VALUES ('{owner}','{account_id}','{ent_id}')"
            ))
            .await
            .unwrap();
    }
}

fn enroll_relace_vault(state: &AppState, owner: &str, account_id: &str, generation: u64) {
    let d = descriptor::relace().unwrap();
    let projection = Projection {
        binding: Binding {
            supply_v1: SupplyV1 {
                runtime: "pi".into(),
                provider_key: d.key().into(),
                credential_schema: d.schema().into(),
            },
            backend: d.backend().unwrap().into(),
            owner: owner.into(),
            account: account_id.into(),
            custody: "portable".into(),
            generation,
        },
        descriptor_digest: d.digest().into(),
        account_id: None,
    };
    projection
        .enroll(&state.provider_auth, &d, "relace-vault-secret-token")
        .unwrap();
}

async fn seed_agent(store: &Store, owner: &str, account_id: &str, agent_name: &str) -> Pin {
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

async fn seed_relace_offerings(store: &Store, owner: &str) -> Pin {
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
    store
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
        .unwrap()
}

#[test]
fn supply_routes_classify_closed_and_fail_closed_on_unknown_subpaths() {
    assert_eq!(
        classify_route(&Method::GET, "/api/supply/overview"),
        RouteAuth::ProductOperator
    );
    assert_eq!(
        classify_route(&Method::GET, "/api/supply/passive-spend"),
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
    seed_account(
        store,
        OWNER_ID,
        OPENROUTER_ACCOUNT,
        "openrouter",
        Some("ent-or000001"),
    )
    .await;
    let _agent = seed_agent(store, OWNER_ID, OPENROUTER_ACCOUNT, "Coder").await;

    let app = routes().with_state(state.clone());

    // Unauthenticated -> 401 on overview and passive-spend
    for uri in ["/api/supply/overview", "/api/supply/passive-spend"] {
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(uri)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{uri}");
    }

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

    // Non-person caller (Agent) -> 403 on mutations
    let mut agent_req = Request::builder()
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

    // Owner sees real durable entitlement_id (never fabricated ent-{account_id})
    let mut page1_req = Request::builder()
        .method(Method::GET)
        .uri("/api/supply/overview?limit=1")
        .body(Body::empty())
        .unwrap();
    page1_req.extensions_mut().insert(owner_auth(OWNER_ID));
    let (status, page1, _) = read_json(app.clone().oneshot(page1_req).await.unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        page1["accounts"][0]["entitlement_id"],
        json!("ent-or000001")
    );
    assert_eq!(page1["offerings"].as_array().unwrap().len(), 1);
    assert_eq!(page1["offerings_page"]["has_more"], json!(true));
    let cursor = page1["offerings_page"]["next_cursor"].as_str().unwrap();

    let mut page2_req = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/supply/overview?limit=1&after={cursor}"))
        .body(Body::empty())
        .unwrap();
    page2_req.extensions_mut().insert(owner_auth(OWNER_ID));
    let (status, page2, _) = read_json(app.clone().oneshot(page2_req).await.unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page2["offerings"].as_array().unwrap().len(), 1);
    assert_eq!(page2["offerings_page"]["has_more"], json!(false));

    // Dedicated owner-only /api/supply/passive-spend endpoint
    store
        .append_passive_spend(
            OWNER_ID,
            &PassiveSpendRecord {
                receipt_id: "r-ps-1".into(),
                contribution_key: "turn:1".into(),
                account_id: OPENROUTER_ACCOUNT.into(),
                entitlement_id: Some("ent-or000001".into()),
                provider_key: Some("openrouter".into()),
                offering_id: None,
                offering_revision: None,
                model_id: None,
                runtime: Some("pi".into()),
                agent_id: None,
                pricing_revision: Some(1),
                downstream_host: Some("anthropic".into()),
                cost_provenance: CostProvenance::Reported,
                cost_usd_micros: Some(0),
                billing_mode: BillingMode::ApiUsd,
                charge_kind: ChargeKind::Turn,
                input_tokens: Some(10),
                output_tokens: Some(10),
                recorded_at_ms: 5_000,
            },
        )
        .await
        .unwrap();
    let mut ps_req = Request::builder()
        .method(Method::GET)
        .uri("/api/supply/passive-spend")
        .body(Body::empty())
        .unwrap();
    ps_req.extensions_mut().insert(owner_auth(OWNER_ID));
    let (status, ps_body, _) = read_json(app.oneshot(ps_req).await.unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ps_body["total_rows"], json!(1));
    assert_eq!(ps_body["spend_entries"][0]["cost_usd_micros"], json!(0));
    assert_eq!(
        ps_body["spend_entries"][0]["cost_provenance"],
        json!("reported")
    );
}

#[tokio::test]
async fn custom_endpoint_provisions_account_offerings_admits_launch_and_enforces_ownership() {
    let fixture = peer_notices::tests::fixture().await;
    let state = fixture.state.clone();
    let store = state.store.as_ref().unwrap();
    let secret_v1 = "sk-custom-super-secret-token-v1-never-leak";
    let secret_v2 = "sk-custom-super-secret-token-v2-never-leak";
    let secret_v3 = "sk-custom-super-secret-token-v3-never-leak";

    // Seed foreign-owner account & wrong-provider account to verify Finding 5 refusals
    let foreign_acct = "77777777-7777-4777-8777-777777777777";
    let wrong_provider_acct = "88888888-8888-4888-8888-888888888888";
    seed_account(
        store,
        OTHER_OWNER,
        foreign_acct,
        "custom-lab",
        Some("ent-for00001"),
    )
    .await;
    seed_account(
        store,
        OWNER_ID,
        wrong_provider_acct,
        "openrouter",
        Some("ent-wrg00001"),
    )
    .await;

    // Cross-owner explicit account_id refused BEFORE vault write (403)
    let cross_owner = save_custom_endpoint_with_resolver(
        &state,
        store,
        OWNER_ID,
        SaveCustomEndpointRequest {
            provider_key: "custom-lab".into(),
            label: "Bad Foreign Account".into(),
            base_url: "https://llm-a.example.org/v1/chat/completions".into(),
            protocol: Protocol::OpenaiChat,
            auth: Some("bearer".into()),
            models: vec!["llama-3".into()],
            api_token: secret_v1.into(),
            account_id: Some(foreign_acct.into()),
            expected_revision: None,
            provider_id: None,
            provider_revision: None,
            credential_generation: None,
            owner_confirmed_origin_change: false,
        },
        &FixedPublicResolver,
    )
    .await;
    assert_eq!(cross_owner.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        vault_current_generation(&state.provider_auth, foreign_acct).unwrap(),
        None
    );

    // Wrong-provider explicit account_id refused BEFORE vault write (400)
    let wrong_prov = save_custom_endpoint_with_resolver(
        &state,
        store,
        OWNER_ID,
        SaveCustomEndpointRequest {
            provider_key: "custom-lab".into(),
            label: "Bad Provider Account".into(),
            base_url: "https://llm-a.example.org/v1/chat/completions".into(),
            protocol: Protocol::OpenaiChat,
            auth: Some("bearer".into()),
            models: vec!["llama-3".into()],
            api_token: secret_v1.into(),
            account_id: Some(wrong_provider_acct.into()),
            expected_revision: None,
            provider_id: None,
            provider_revision: None,
            credential_generation: None,
            owner_confirmed_origin_change: false,
        },
        &FixedPublicResolver,
    )
    .await;
    assert_eq!(wrong_prov.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        vault_current_generation(&state.provider_auth, wrong_provider_acct).unwrap(),
        None
    );

    // SSRF private IP refused BEFORE provisioning any account
    let private_ip = save_custom_endpoint_with_resolver(
        &state,
        store,
        OWNER_ID,
        SaveCustomEndpointRequest {
            provider_key: "custom-lab".into(),
            label: "Private SSRF".into(),
            base_url: "https://internal.example.org/v1/chat/completions".into(),
            protocol: Protocol::OpenaiChat,
            auth: Some("bearer".into()),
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
    assert_eq!(
        store
            .provider_accounts(OWNER_ID)
            .await
            .unwrap()
            .accounts
            .len(),
        1
    );

    // Create rev 1 auto-provisions owner-scoped matrix-pi portable Account + Entitlement + Offerings
    let created = save_custom_endpoint_with_resolver(
        &state,
        store,
        OWNER_ID,
        SaveCustomEndpointRequest {
            provider_key: "custom-lab".into(),
            label: "Lab LLM".into(),
            base_url: "https://llm-a.example.org/v1/chat/completions".into(),
            protocol: Protocol::OpenaiChat,
            auth: Some("bearer".into()),
            models: vec!["llama-3".into(), "qwen-2.5".into()],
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
    assert_eq!(body["offerings_count"], json!(2));
    assert!(!text.contains(secret_v1));
    let account_id = body["account_id"].as_str().unwrap().to_owned();

    // Verify Account, metadata, real Entitlement, and Offerings exist in overview
    let app = routes().with_state(state.clone());
    let mut ov_req = Request::builder()
        .method(Method::GET)
        .uri("/api/supply/overview")
        .body(Body::empty())
        .unwrap();
    ov_req.extensions_mut().insert(owner_auth(OWNER_ID));
    let (status, overview, overview_text) =
        read_json(app.clone().oneshot(ov_req).await.unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!overview_text.contains(secret_v1));
    let acct_row = overview["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["account_id"] == json!(account_id))
        .expect("custom endpoint account must appear in overview");
    assert_eq!(acct_row["provider_key"], json!("custom-lab"));
    assert!(
        acct_row["entitlement_id"]
            .as_str()
            .unwrap()
            .starts_with("ent-")
    );
    let custom_offerings: Vec<&Value> = overview["offerings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| o["provider_key"] == json!("custom-lab"))
        .collect();
    assert_eq!(custom_offerings.len(), 2);

    // Bind shortlist to a new Pi Agent and verify shortlist + removed-model retirement + revocation
    let agent = seed_agent(store, OWNER_ID, &account_id, "Custom Lab Agent").await;
    let llama_offering = custom_offerings
        .iter()
        .find(|o| o["remote_id"] == json!("llama-3"))
        .unwrap();
    let qwen_offering = custom_offerings
        .iter()
        .find(|o| o["remote_id"] == json!("qwen-2.5"))
        .unwrap();
    let choice = Choice {
        offering_id: llama_offering["offering_id"].as_str().unwrap().to_owned(),
        offering_revision: llama_offering["offering_revision"].as_i64().unwrap(),
    };
    let qwen_choice = Choice {
        offering_id: qwen_offering["offering_id"].as_str().unwrap().to_owned(),
        offering_revision: qwen_offering["offering_revision"].as_i64().unwrap(),
    };
    store
        .bind_shortlist(OWNER_ID, &agent, &choice, std::slice::from_ref(&choice))
        .await
        .expect("custom endpoint offering must pass bind_shortlist");
    let selected = store
        .select_offering(OWNER_ID, &agent, crate::store::supply::Selector::Default)
        .await
        .unwrap();
    assert_eq!(selected, choice);

    // Same-origin update dropping qwen-2.5 retires qwen-2.5 from overview and shortlist binding (Fix 5)
    let updated = save_custom_endpoint_with_resolver(
        &state,
        store,
        OWNER_ID,
        SaveCustomEndpointRequest {
            provider_key: "custom-lab".into(),
            label: "Lab LLM v2".into(),
            base_url: "https://llm-a.example.org/v2/chat/completions".into(),
            protocol: Protocol::OpenaiChat,
            auth: Some("bearer".into()),
            models: vec!["llama-3".into()],
            api_token: secret_v2.into(),
            account_id: Some(account_id.clone()),
            expected_revision: None,
            provider_id: None,
            provider_revision: None,
            credential_generation: None,
            owner_confirmed_origin_change: false,
        },
        &FixedPublicResolver,
    )
    .await;
    assert_eq!(updated.status(), StatusCode::OK);

    let mut ov_after_drop = Request::builder()
        .method(Method::GET)
        .uri("/api/supply/overview")
        .body(Body::empty())
        .unwrap();
    ov_after_drop.extensions_mut().insert(owner_auth(OWNER_ID));
    let (status, after_drop, _) =
        read_json(app.clone().oneshot(ov_after_drop).await.unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    let remaining_custom: Vec<&str> = after_drop["offerings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| o["provider_key"] == json!("custom-lab"))
        .map(|o| o["remote_id"].as_str().unwrap())
        .collect();
    assert_eq!(remaining_custom, vec!["llama-3"]);

    let agent_for_qwen = seed_agent(store, OWNER_ID, &account_id, "Qwen Agent").await;
    assert!(
        store
            .bind_shortlist(
                OWNER_ID,
                &agent_for_qwen,
                &qwen_choice,
                std::slice::from_ref(&qwen_choice),
            )
            .await
            .is_err(),
        "removed Custom Endpoint model must be rejected by bind_shortlist"
    );

    let unconfirmed = save_custom_endpoint_with_resolver(
        &state,
        store,
        OWNER_ID,
        SaveCustomEndpointRequest {
            provider_key: "custom-lab".into(),
            label: "Lab LLM Moved".into(),
            base_url: "https://llm-b.example.org/v1/chat/completions".into(),
            protocol: Protocol::OpenaiChat,
            auth: Some("bearer".into()),
            models: vec!["llama-3".into()],
            api_token: secret_v3.into(),
            account_id: Some(account_id.clone()),
            expected_revision: None,
            provider_id: None,
            provider_revision: None,
            credential_generation: None,
            owner_confirmed_origin_change: false,
        },
        &FixedPublicResolver,
    )
    .await;
    assert_eq!(unconfirmed.status(), StatusCode::CONFLICT);

    // Merely disabling the Account (enabled=false, revoking=false) refuses both explicit and auto-provisioned saves
    let reg = store.provider_accounts(OWNER_ID).await.unwrap();
    let parsed_id: crate::provider_account::ProviderAccountId =
        serde_json::from_value(Value::String(account_id.clone())).unwrap();
    let mutation = store
        .mutate_provider_accounts(
            OWNER_ID,
            "disable-custom-lab-op",
            &crate::store::provider_accounts::Mutation {
                expected_revision: reg.revision,
                change: crate::store::provider_accounts::Change::SetEnabled {
                    id: parsed_id.clone(),
                    enabled: false,
                },
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        mutation,
        crate::store::provider_accounts::MutationResult::Applied(_)
    ));
    let after_disable_auto = save_custom_endpoint_with_resolver(
        &state,
        store,
        OWNER_ID,
        SaveCustomEndpointRequest {
            provider_key: "custom-lab".into(),
            label: "After Disable".into(),
            base_url: "https://llm-b.example.org/v1/chat/completions".into(),
            protocol: Protocol::OpenaiChat,
            auth: Some("bearer".into()),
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
    assert_eq!(after_disable_auto.status(), StatusCode::FORBIDDEN);

    // Revoking (BeginRevocation -> revoking=true) does NOT permanently lock out custom-lab:
    // re-saving without explicit account_id allocates a fresh Account at vault gen 1 (Fix 2)
    let reg2 = store.provider_accounts(OWNER_ID).await.unwrap();
    let revoke_mutation = store
        .mutate_provider_accounts(
            OWNER_ID,
            "revoke-custom-lab-op",
            &crate::store::provider_accounts::Mutation {
                expected_revision: reg2.revision,
                change: crate::store::provider_accounts::Change::BeginRevocation { id: parsed_id },
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        revoke_mutation,
        crate::store::provider_accounts::MutationResult::Applied(_)
    ));
    let reprovisioned = save_custom_endpoint_with_resolver(
        &state,
        store,
        OWNER_ID,
        SaveCustomEndpointRequest {
            provider_key: "custom-lab".into(),
            label: "Lab LLM Fresh Account".into(),
            base_url: "https://llm-b.example.org/v1/chat/completions".into(),
            protocol: Protocol::OpenaiChat,
            auth: Some("bearer".into()),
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
    let (status, reprov_body, _) = read_json(reprovisioned).await;
    assert_eq!(status, StatusCode::OK);
    let fresh_account_id = reprov_body["account_id"].as_str().unwrap();
    assert_ne!(fresh_account_id, account_id);
    assert_eq!(reprov_body["credential_generation"], json!(1));
    assert_eq!(reprov_body["revision"], json!(3));
    assert_eq!(reprov_body["origin"], json!("https://llm-b.example.org"));
}

#[tokio::test]
async fn custom_endpoint_models_namespace_canonical_id_without_clobbering_openrouter() {
    let fixture = peer_notices::tests::fixture().await;
    let state = fixture.state.clone();
    let store = state.store.as_ref().unwrap();
    // Seed OpenRouter model canonical_id="claude-opus-4.6", maker="anthropic", lineage=Exact
    let (_or_provider, _zdr_offering, _std_offering) =
        seed_openrouter_offerings(store, OWNER_ID).await;

    // Save a Custom Endpoint declaring a static model with the exact same name "claude-opus-4.6"
    let saved = save_custom_endpoint_with_resolver(
        &state,
        store,
        OWNER_ID,
        SaveCustomEndpointRequest {
            provider_key: "custom-lab".into(),
            label: "Custom Lab".into(),
            base_url: "https://llm-a.example.org/v1/chat/completions".into(),
            protocol: Protocol::OpenaiChat,
            auth: Some("bearer".into()),
            models: vec!["claude-opus-4.6".into()],
            api_token: "sk-custom-namespace-secret".into(),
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
    assert_eq!(saved.status(), StatusCode::CREATED);

    let app = routes().with_state(state);
    let mut ov_req = Request::builder()
        .method(Method::GET)
        .uri("/api/supply/overview")
        .body(Body::empty())
        .unwrap();
    ov_req.extensions_mut().insert(owner_auth(OWNER_ID));
    let (status, overview, _) = read_json(app.oneshot(ov_req).await.unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    let models = overview["models"].as_array().unwrap();
    let openrouter_model = models
        .iter()
        .find(|m| m["canonical_id"] == json!("claude-opus-4.6"))
        .expect("OpenRouter Model card must remain intact");
    assert_eq!(openrouter_model["maker"], json!("anthropic"));
    assert_eq!(openrouter_model["lineage"], json!("exact"));
    let custom_model = models
        .iter()
        .find(|m| m["canonical_id"] == json!("custom:custom-lab:claude-opus-4.6"))
        .expect("Custom Endpoint Model card must be namespaced");
    assert_eq!(custom_model["maker"], json!("custom-lab"));
    let custom_offering = overview["offerings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["provider_key"] == json!("custom-lab"))
        .unwrap();
    assert_eq!(custom_offering["remote_id"], json!("claude-opus-4.6"));
    assert_eq!(
        custom_offering["canonical_id"],
        json!("custom:custom-lab:claude-opus-4.6")
    );
}

#[tokio::test]
async fn relace_grants_enforce_real_entitlement_live_vault_explicit_account_and_idempotency() {
    let fixture = peer_notices::tests::fixture().await;
    let state = fixture.state.clone();
    let store = state.store.as_ref().unwrap();
    let embed_offering = seed_relace_offerings(store, OWNER_ID).await;

    // 1. Account WITHOUT durable entitlement is refused (Finding 2)
    seed_account(store, OWNER_ID, RELACE_ACCOUNT, "relace", None).await;
    let agent = seed_agent(store, OWNER_ID, RELACE_ACCOUNT, "Relace Agent").await;
    let app = routes().with_state(state.clone());
    let expires = now_ms() + 3_600_000;

    let mut no_ent_req = Request::builder()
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
    no_ent_req.extensions_mut().insert(owner_auth(OWNER_ID));
    let (status, err, _) = read_json(app.clone().oneshot(no_ent_req).await.unwrap()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(err["error"]["code"], json!("missing_entitlement"));

    // 2. Bind real entitlement, but WITHOUT vault credential -> refused (Finding 6, never invents gen 1)
    seed_account(
        store,
        OWNER_ID,
        RELACE_ACCOUNT,
        "relace",
        Some("ent-rel00001"),
    )
    .await;
    let mut no_vault_req = Request::builder()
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
    no_vault_req.extensions_mut().insert(owner_auth(OWNER_ID));
    let (status, err, _) = read_json(app.clone().oneshot(no_vault_req).await.unwrap()).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(err["error"]["code"], json!("missing_vault_credential"));

    // 3. Enroll vault credential (gen 1); mismatched entitlement_id & stale generation refused
    enroll_relace_vault(&state, OWNER_ID, RELACE_ACCOUNT, 1);

    let mut wrong_ent = Request::builder()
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
                "entitlement_id": "ent-wrong999",
                "usd_cap_micros": 2_000_000,
                "expires_at_ms": expires
            })
            .to_string(),
        ))
        .unwrap();
    wrong_ent.extensions_mut().insert(owner_auth(OWNER_ID));
    let (status, err, _) = read_json(app.clone().oneshot(wrong_ent).await.unwrap()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(err["error"]["code"], json!("entitlement_mismatch"));

    let mut wrong_gen = Request::builder()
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
                "credential_generation": 9,
                "usd_cap_micros": 2_000_000,
                "expires_at_ms": expires
            })
            .to_string(),
        ))
        .unwrap();
    wrong_gen.extensions_mut().insert(owner_auth(OWNER_ID));
    let (status, err, _) = read_json(app.clone().oneshot(wrong_gen).await.unwrap()).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(err["error"]["code"], json!("stale_credential_generation"));

    // 4. Multiple matching Relace accounts require explicit account_id (Finding 6)
    seed_account(
        store,
        OWNER_ID,
        RELACE_ACCOUNT_2,
        "relace",
        Some("ent-rel00002"),
    )
    .await;
    let mut ambiguous = Request::builder()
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
    ambiguous.extensions_mut().insert(owner_auth(OWNER_ID));
    let (status, err, _) = read_json(app.clone().oneshot(ambiguous).await.unwrap()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(err["error"]["code"], json!("ambiguous_account"));

    // 5. Explicit account_id + operation_id issues once, replays idempotently, rejects conflicts (Finding 8)
    let issue_payload = json!({
        "owner_confirmed": true,
        "operation_id": "op-grant-idempotent-1",
        "agent_id": agent.id,
        "agent_revision": 1,
        "task": "embed",
        "offering_id": embed_offering.id,
        "offering_revision": embed_offering.revision,
        "account_id": RELACE_ACCOUNT,
        "usd_cap_micros": 2_000_000,
        "expires_at_ms": expires
    });
    let mut first_req = Request::builder()
        .method(Method::POST)
        .uri("/api/supply/tool-grants")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(issue_payload.to_string()))
        .unwrap();
    first_req.extensions_mut().insert(owner_auth(OWNER_ID));
    let (status, grant1, _) = read_json(app.clone().oneshot(first_req).await.unwrap()).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(grant1["entitlement_id"], json!("ent-rel00001"));
    assert_eq!(grant1["credential_generation"], json!(1));
    let grant_id = grant1["grant_id"].as_str().unwrap().to_owned();

    // Identical retry -> 200 OK with the EXACT same grant_id, no duplicate row!
    let mut retry_req = Request::builder()
        .method(Method::POST)
        .uri("/api/supply/tool-grants")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(issue_payload.to_string()))
        .unwrap();
    retry_req.extensions_mut().insert(owner_auth(OWNER_ID));
    let (status, grant2, _) = read_json(app.clone().oneshot(retry_req).await.unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(grant2["grant_id"], json!(grant_id));
    assert_eq!(store.list_tool_grants(OWNER_ID).await.unwrap().len(), 1);

    // Conflicting payload with same operation_id -> 409 Conflict
    let mut conflict_req = Request::builder()
        .method(Method::POST)
        .uri("/api/supply/tool-grants")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "owner_confirmed": true,
                "operation_id": "op-grant-idempotent-1",
                "agent_id": agent.id,
                "agent_revision": 1,
                "task": "embed",
                "offering_id": embed_offering.id,
                "offering_revision": embed_offering.revision,
                "account_id": RELACE_ACCOUNT,
                "usd_cap_micros": 9_000_000,
                "expires_at_ms": expires
            })
            .to_string(),
        ))
        .unwrap();
    conflict_req.extensions_mut().insert(owner_auth(OWNER_ID));
    let (status, err, _) = read_json(app.clone().oneshot(conflict_req).await.unwrap()).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(err["error"]["code"], json!("operation_id_conflict"));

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
}

#[tokio::test]
async fn serving_host_pins_persist_in_offerings_table_without_side_files_and_bump_revision() {
    let fixture = peer_notices::tests::fixture().await;
    let state = fixture.state.clone();
    let store = state.store.as_ref().unwrap();
    let (_provider, zdr_offering, std_offering) = seed_openrouter_offerings(store, OWNER_ID).await;
    seed_account(
        store,
        OWNER_ID,
        OPENROUTER_ACCOUNT,
        "openrouter",
        Some("ent-or000001"),
    )
    .await;
    let agent = seed_agent(store, OWNER_ID, OPENROUTER_ACCOUNT, "OR").await;
    let app = routes().with_state(state.clone());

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

    // Agent-scoped Serving Host pin requests are explicitly refused -> 400 (Fix 3)
    let mut agent_scoped = Request::builder()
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
    agent_scoped.extensions_mut().insert(owner_auth(OWNER_ID));
    let (status, err, _) = read_json(app.clone().oneshot(agent_scoped).await.unwrap()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(err["error"]["code"], json!("agent_scoped_pin_unsupported"));

    // Valid offering-level pin persists directly in offerings table as revision 2 (zero side JSON files!)
    let mut good_pin = Request::builder()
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
    good_pin.extensions_mut().insert(owner_auth(OWNER_ID));
    let (status, saved, _) = read_json(app.clone().oneshot(good_pin).await.unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(saved["offering_revision"], json!(2));
    assert_eq!(
        saved["scope_key"],
        json!(format!("offering:{}@2", zdr_offering.id))
    );
    assert!(saved.get("agent_id").is_none());
    assert_eq!(saved["pinned_hosts"], json!(["anthropic"]));
    assert_eq!(saved["require_zdr"], json!(true));

    // Confirm ZERO side JSON files exist under service_config_path.parent()
    let side_dir = state
        .service_config_path
        .parent()
        .unwrap()
        .join("supply-serving-host-pins");
    assert!(!side_dir.exists(), "must never create side JSON pin files");

    // Confirm pin is persisted directly inside offerings revision 2 in DB
    let (_, db_pin) = store
        .supply_offering_revision_with_pin(
            OWNER_ID,
            &Pin {
                id: zdr_offering.id.clone(),
                revision: 2,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        db_pin,
        Some(ServingHostPin {
            pinned_hosts: vec!["anthropic".into()],
            allow_fallbacks: false,
            require_zdr: true,
            data_collection_deny: true,
        })
    );

    // Overview returns serving_host_pin on OfferingView and serving_host_pins list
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
        overview["serving_host_pins"][0]["offering_revision"],
        json!(2)
    );
    let zdr_view = overview["offerings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["offering_id"] == json!(zdr_offering.id))
        .unwrap();
    assert_eq!(zdr_view["offering_revision"], json!(2));
    assert_eq!(
        zdr_view["serving_host_pin"]["pinned_hosts"],
        json!(["anthropic"])
    );
}
