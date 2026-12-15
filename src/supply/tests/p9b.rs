use super::{GOOD, supply};
use crate::{
    provider_service::ProviderAuthService,
    store::{
        Store,
        supply::{
            BillingMode, Card, ChargeKind, CostProvenance, Evidence, HoldState, Lineage,
            NewToolGrant, PassiveSpendRecord, Pin, Protocol, Task, ToolGrantSettlement,
            ToolGrantTask,
        },
    },
    supply::{
        Floor,
        catalog::{
            custom::{
                CustomEndpointRegistration, register_custom_endpoint, register_custom_endpoint_json,
            },
            grants::{
                InvocationClass, SpecializedToolDispatch, ToolReceiptAttribution,
                authorize_and_hold_tool_call, settle_tool_call,
            },
            openrouter::{
                BillingClass, DispatchPhase, EffortLevel, GateCheckRequest, LineageRecord,
                LineageRegistry, ModelFamily, OpenRouterCatalogEntry, PaidFallbackAuthorization,
                RiskTier, RouteCandidate, RouteEvaluationContext, SelectionContext, ServingHostPin,
                build_openrouter_request_body, can_substitute_model, check_lineage_gates,
                check_offering_fence, evaluate_route_with_fallback, ingest_openrouter_catalog,
                reject_byok_options,
            },
        },
        descriptor::{self, Auth, CustomEndpointSpec, ToolTask},
        pi::embeddings::{EmbeddingsRequest, validate_embeddings_reply},
    },
};
use anyhow::Result;
use serde_json::json;
use std::collections::BTreeMap;

async fn setup_store_with_agent(
    vendor: &str,
    account: &str,
) -> Result<(tempfile::TempDir, Store, Pin)> {
    let dir = tempfile::tempdir()?;
    let db = Store::connect("sqlite::memory:", dir.path().join("artifacts")).await?;
    db.migrate().await?;
    db.execute_for_test(&format!(
        r#"INSERT INTO provider_account_registries VALUES ('owner',1,'{{"revision":1,"accounts":[{{"id":"{account}","provider_id":"matrix-pi","label":"test","enabled":true,"portable_credentials":true}}],"defaults":{{}}}}')"#
    ))
    .await?;
    db.execute_for_test(&format!(
        "INSERT INTO account_metadata VALUES ('owner','{account}','{vendor}','api_key','ordinary-api-key-v1','portable','ready',1,'matrix-pi',NULL,NULL)"
    ))
    .await?;
    let def = serde_json::from_value(json!({
        "runtime": "pi",
        "backend_id": "pi.openai_chat",
        "account_id": account,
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
    }))?;
    let agent = Pin {
        id: db.create_agent("owner", "P9B", &def, None).await?,
        revision: 1,
    };
    Ok((dir, db, agent))
}

#[tokio::test]
async fn openrouter_descriptor_large_catalog_lineage_fence_and_host_pins() -> Result<()> {
    let d = descriptor::openrouter()?;
    assert_eq!(d.key(), "openrouter");
    assert_eq!(descriptor::builtin("openrouter")?.digest(), d.digest());
    assert!(d.supports_serving_host_pin());
    assert!(d.supports_zdr_pin());
    assert_eq!(
        supply("openrouter", "pi", "ordinary-api-key-v1").floor(Some(&d))?,
        Floor::None
    );
    // Reject Anthropic BYOK forwarding options everywhere.
    for bad in [
        json!({"provider": {"byok": true}}),
        json!({"provider": {"anthropic_api_key": "x"}}),
        json!({"forward_api_key": true}),
        json!({"note": "sk-ant-secret"}),
        json!({"url": "https://gateway.ai.cloudflare.com/v1"}),
    ] {
        assert!(reject_byok_options(&bad).is_err(), "{bad}");
    }

    // Trusted lineage registry: exact lookup only, never string similarity.
    let mut registry = LineageRegistry::new(1)?;
    registry.register(
        "openrouter",
        "anthropic/claude-opus-4.6",
        LineageRecord {
            canonical_id: "claude-opus-4.6".into(),
            maker: "anthropic".into(),
            family: ModelFamily::Claude,
            precision: Lineage::Exact,
        },
    )?;
    registry.register(
        "openrouter",
        "anthropic/claude-fable",
        LineageRecord {
            canonical_id: "claude-fable".into(),
            maker: "anthropic".into(),
            family: ModelFamily::Fable,
            precision: Lineage::Family,
        },
    )?;
    registry.register(
        "openrouter",
        "openai/gpt-6.3-astra",
        LineageRecord {
            canonical_id: "gpt-6.3-astra".into(),
            maker: "openai".into(),
            family: ModelFamily::Astra,
            precision: Lineage::Exact,
        },
    )?;
    assert!(
        registry
            .register(
                "openrouter",
                "openrouter/auto",
                LineageRecord {
                    canonical_id: "auto".into(),
                    maker: "openrouter".into(),
                    family: ModelFamily::Other,
                    precision: Lineage::Exact,
                }
            )
            .is_err()
    );
    assert!(
        registry
            .resolve("openrouter", "anthropic/claude-opus-4.6")
            .is_some()
    );
    assert!(
        registry
            .resolve("openrouter", "anthropic/claude-opus-4.6:beta")
            .is_none()
    );
    assert!(registry.resolve("openrouter", "claude-opus-4.6").is_none());
    assert!(registry.resolve("openrouter", "openrouter/auto").is_none());

    // Substitution requires Exact lineage + identical canonical_id.
    let exact_claude = registry.resolve("openrouter", "anthropic/claude-opus-4.6");
    let family_fable = registry.resolve("openrouter", "anthropic/claude-fable");
    assert!(can_substitute_model(exact_claude, exact_claude));
    assert!(!can_substitute_model(family_fable, family_fable));
    assert!(!can_substitute_model(exact_claude, None));

    // Same-family review exclusion across Providers.
    assert!(
        check_lineage_gates(
            exact_claude,
            &GateCheckRequest {
                risk: RiskTier::Routine,
                effort: EffortLevel::Medium,
                explicit_fable_request: false,
                explicit_owner_effort_approval: false,
                author_family: Some(ModelFamily::Claude),
                is_review: true,
            }
        )
        .is_err()
    );
    // Cross-family review passes.
    let exact_astra = registry.resolve("openrouter", "openai/gpt-6.3-astra");
    check_lineage_gates(
        exact_astra,
        &GateCheckRequest {
            risk: RiskTier::Routine,
            effort: EffortLevel::Medium,
            explicit_fable_request: false,
            explicit_owner_effort_approval: false,
            author_family: Some(ModelFamily::Claude),
            is_review: true,
        },
    )?;
    // Unresolved lineage fails closed for review.
    assert!(
        check_lineage_gates(
            None,
            &GateCheckRequest {
                risk: RiskTier::Routine,
                effort: EffortLevel::Medium,
                explicit_fable_request: false,
                explicit_owner_effort_approval: false,
                author_family: Some(ModelFamily::Claude),
                is_review: true,
            }
        )
        .is_err()
    );
    // Fable explicit-request gate.
    let mut fable_req = GateCheckRequest {
        risk: RiskTier::High,
        effort: EffortLevel::High,
        explicit_fable_request: false,
        explicit_owner_effort_approval: false,
        author_family: None,
        is_review: false,
    };
    assert!(check_lineage_gates(family_fable, &fable_req).is_err());
    fable_req.explicit_fable_request = true;
    check_lineage_gates(family_fable, &fable_req)?;

    // Astra effort & risk ceilings.
    assert!(
        check_lineage_gates(
            exact_astra,
            &GateCheckRequest {
                risk: RiskTier::Routine,
                effort: EffortLevel::High,
                explicit_fable_request: false,
                explicit_owner_effort_approval: false,
                author_family: None,
                is_review: false,
            }
        )
        .is_err()
    );
    assert!(
        check_lineage_gates(
            exact_astra,
            &GateCheckRequest {
                risk: RiskTier::High,
                effort: EffortLevel::XHigh,
                explicit_fable_request: false,
                explicit_owner_effort_approval: false,
                author_family: None,
                is_review: false,
            }
        )
        .is_err()
    );
    check_lineage_gates(
        exact_astra,
        &GateCheckRequest {
            risk: RiskTier::High,
            effort: EffortLevel::XHigh,
            explicit_fable_request: false,
            explicit_owner_effort_approval: true,
            author_family: None,
            is_review: false,
        },
    )?;

    // Auto / unmapped / untested fence.
    for automated in [
        SelectionContext::AgentDefault,
        SelectionContext::Route,
        SelectionContext::Review,
        SelectionContext::Delegation,
        SelectionContext::Automation,
    ] {
        assert!(
            check_offering_fence(
                "openrouter/auto",
                Lineage::Exact,
                Evidence::Verified,
                automated
            )
            .is_err()
        );
        assert!(
            check_offering_fence(
                "vendor/unmapped",
                Lineage::Unknown,
                Evidence::Verified,
                automated
            )
            .is_err()
        );
        assert!(
            check_offering_fence(
                "openai/gpt-6.3-astra",
                Lineage::Exact,
                Evidence::Discovered,
                automated
            )
            .is_err()
        );
    }
    check_offering_fence(
        "openrouter/auto",
        Lineage::Unknown,
        Evidence::Discovered,
        SelectionContext::ExplicitOwnerManualPerUse {
            owner_confirmed_this_use: true,
            warning_acknowledged: true,
        },
    )?;
    assert!(
        check_offering_fence(
            "openrouter/auto",
            Lineage::Unknown,
            Evidence::Unsupported,
            SelectionContext::ExplicitOwnerManualPerUse {
                owner_confirmed_this_use: true,
                warning_acknowledged: true,
            },
        )
        .is_err()
    );

    // Serving Host & ZDR pin enforcement.
    let hosts = vec!["anthropic".into(), "fireworks".into()];
    let good_pin = ServingHostPin {
        pinned_hosts: vec!["anthropic".into()],
        allow_fallbacks: false,
        require_zdr: true,
        data_collection_deny: true,
    };
    let req_body = build_openrouter_request_body(
        &d,
        "anthropic/claude-opus-4.6",
        "hi",
        "zdr",
        &hosts,
        Some(&good_pin),
    )?;
    assert_eq!(req_body["provider"]["only"], json!(["anthropic"]));
    assert_eq!(req_body["provider"]["allow_fallbacks"], json!(false));
    assert_eq!(req_body["provider"]["zdr"], json!(true));
    // Unenforceable ZDR pin or relaxation refuses.
    assert!(
        build_openrouter_request_body(
            &d,
            "anthropic/claude-opus-4.6",
            "hi",
            "standard",
            &hosts,
            Some(&good_pin)
        )
        .is_err()
    );
    let relaxed = ServingHostPin {
        allow_fallbacks: true,
        ..good_pin.clone()
    };
    assert!(
        build_openrouter_request_body(
            &d,
            "anthropic/claude-opus-4.6",
            "hi",
            "zdr",
            &hosts,
            Some(&relaxed)
        )
        .is_err()
    );
    let unknown_host = ServingHostPin {
        pinned_hosts: vec!["unlisted-host".into()],
        ..good_pin
    };
    assert!(
        build_openrouter_request_body(
            &d,
            "anthropic/claude-opus-4.6",
            "hi",
            "zdr",
            &hosts,
            Some(&unknown_host)
        )
        .is_err()
    );

    // Large catalog ingestion (210 models) and bounded paging.
    let (_dir, db, _agent) =
        setup_store_with_agent("openrouter", "12345678-1234-1234-1234-123456789abc").await?;
    let provider = d.register(&db, "owner", None, &GOOD).await?;
    let entries: Vec<OpenRouterCatalogEntry> = (0..210)
        .map(|i| OpenRouterCatalogEntry {
            remote_id: if i == 0 {
                "anthropic/claude-opus-4.6".into()
            } else {
                format!("seller-{i}/model-{i}")
            },
            context_window: 128_000,
            pricing_revision: 1,
            data_policy: "standard".into(),
            zdr_supported: i % 2 == 0,
            serving_hosts: vec!["fireworks".into()],
        })
        .collect();
    let ingested =
        ingest_openrouter_catalog(&db, "owner", &provider, &d, &registry, &entries).await?;
    assert_eq!(ingested.len(), 210);
    let mut cursor = String::new();
    let mut seen = 0usize;
    loop {
        let page = db
            .page_offerings(
                "owner",
                Some(&provider.id),
                Some(Task::Agentic),
                &cursor,
                50,
            )
            .await?;
        if page.is_empty() {
            break;
        }
        seen += page.len();
        cursor = page.last().unwrap().0.id.clone();
    }
    assert_eq!(seen, 210);
    Ok(())
}

#[tokio::test]
async fn route_fallback_reauthorizes_from_scratch_and_gates_paid_transition() -> Result<()> {
    let d = descriptor::openrouter()?;
    let (_dir, db, agent) =
        setup_store_with_agent("openrouter", "12345678-1234-1234-1234-123456789abc").await?;
    let provider = d.register(&db, "owner", None, &GOOD).await?;
    let model = db
        .append_supply(
            "owner",
            None,
            &Card::Model {
                canonical_id: "gpt-6.3-astra".into(),
                maker: "openai".into(),
                lineage: Lineage::Exact,
            },
        )
        .await?;
    let offering = db
        .append_supply(
            "owner",
            None,
            &Card::Offering {
                provider,
                model,
                remote_id: "openai/gpt-6.3-astra".into(),
                endpoint: d.endpoint(None)?.to_string(),
                protocol: Protocol::OpenaiChat,
                pricing_revision: 1,
                context_window: 128_000,
                data_policy: "zdr".into(),
                capabilities: [("agentic".into(), Evidence::Verified)].into(),
                task: Task::Agentic,
            },
        )
        .await?;
    let mut registry = LineageRegistry::new(1)?;
    registry.register(
        "openrouter",
        "openai/gpt-6.3-astra",
        LineageRecord {
            canonical_id: "gpt-6.3-astra".into(),
            maker: "openai".into(),
            family: ModelFamily::Astra,
            precision: Lineage::Exact,
        },
    )?;
    let hosts = vec!["openai".into()];
    let pin = ServingHostPin {
        pinned_hosts: vec!["openai".into()],
        allow_fallbacks: false,
        require_zdr: true,
        data_collection_deny: true,
    };
    let primary = RouteCandidate {
        agent: agent.clone(),
        offering: offering.clone(),
        descriptor: &d,
        supply_v1: supply("openrouter", "pi", "ordinary-api-key-v1"),
        host_proof: None,
        billing: BillingClass::Subscription,
        permitted: true,
        agent_initiated_allowed: true,
        quota_available: false, // exhausted -> triggers fallback
        spend_cap_usd_micros: Some(500_000),
        estimated_cost_usd_micros: 100_000,
        supported_hosts: &hosts,
        serving_host_pin: Some(&pin),
        prior_attempt_phase: DispatchPhase::NotDispatched,
    };
    let fallback_paid = RouteCandidate {
        agent: agent.clone(),
        offering: offering.clone(),
        descriptor: &d,
        supply_v1: supply("openrouter", "pi", "ordinary-api-key-v1"),
        host_proof: None,
        billing: BillingClass::PaidApi,
        permitted: true,
        agent_initiated_allowed: true,
        quota_available: true,
        spend_cap_usd_micros: Some(500_000),
        estimated_cost_usd_micros: 100_000,
        supported_hosts: &hosts,
        serving_host_pin: Some(&pin),
        prior_attempt_phase: DispatchPhase::NotDispatched,
    };
    let base_ctx = RouteEvaluationContext {
        owner: "owner",
        route_id: "rte-1",
        route_revision: 3,
        primary_billing: BillingClass::Subscription,
        selection: SelectionContext::Route,
        gates: GateCheckRequest {
            risk: RiskTier::Routine,
            effort: EffortLevel::Medium,
            explicit_fable_request: false,
            explicit_owner_effort_approval: false,
            author_family: None,
            is_review: false,
        },
        lineage: &registry,
        paid_fallback_auth: None,
        now_ms: 1_000,
    };
    // Without paid fallback authorization -> stops cleanly with refusals recorded.
    let denied =
        evaluate_route_with_fallback(&db, &base_ctx, &GOOD, &[primary, fallback_paid]).await?;
    assert!(denied.selected.is_none());
    assert_eq!(denied.refusals.len(), 2);
    assert!(
        denied.refusals[1]
            .reason
            .contains("paid_api_fallback_requires_explicit_owner_approval")
    );

    // With explicit owner approval scoped to route revision, target, and cap -> succeeds.
    let auth = PaidFallbackAuthorization {
        route_id: "rte-1".into(),
        route_revision: 3,
        target_agent_id: agent.id.clone(),
        target_offering_id: offering.id.clone(),
        target_offering_revision: offering.revision,
        cap_usd_micros: 200_000,
        expires_at_ms: 2_000,
        owner_confirmed: true,
    };
    let primary2 = RouteCandidate {
        agent: agent.clone(),
        offering: offering.clone(),
        descriptor: &d,
        supply_v1: supply("openrouter", "pi", "ordinary-api-key-v1"),
        host_proof: None,
        billing: BillingClass::Subscription,
        permitted: true,
        agent_initiated_allowed: true,
        quota_available: false,
        spend_cap_usd_micros: Some(500_000),
        estimated_cost_usd_micros: 100_000,
        supported_hosts: &hosts,
        serving_host_pin: Some(&pin),
        prior_attempt_phase: DispatchPhase::NotDispatched,
    };
    let fallback2 = RouteCandidate {
        agent: agent.clone(),
        offering: offering.clone(),
        descriptor: &d,
        supply_v1: supply("openrouter", "pi", "ordinary-api-key-v1"),
        host_proof: None,
        billing: BillingClass::PaidApi,
        permitted: true,
        agent_initiated_allowed: true,
        quota_available: true,
        spend_cap_usd_micros: Some(500_000),
        estimated_cost_usd_micros: 100_000,
        supported_hosts: &hosts,
        serving_host_pin: Some(&pin),
        prior_attempt_phase: DispatchPhase::NotDispatched,
    };
    let approved_ctx = RouteEvaluationContext {
        paid_fallback_auth: Some(&auth),
        ..base_ctx
    };
    let approved =
        evaluate_route_with_fallback(&db, &approved_ctx, &GOOD, &[primary2, fallback2]).await?;
    assert_eq!(approved.selected, Some((agent.clone(), offering.clone())));
    assert_eq!(approved.refusals.len(), 1);

    // Uncertain dispatch phase blocks fallback even with valid paid approval.
    let primary3 = RouteCandidate {
        agent: agent.clone(),
        offering: offering.clone(),
        descriptor: &d,
        supply_v1: supply("openrouter", "pi", "ordinary-api-key-v1"),
        host_proof: None,
        billing: BillingClass::Subscription,
        permitted: true,
        agent_initiated_allowed: true,
        quota_available: false,
        spend_cap_usd_micros: Some(500_000),
        estimated_cost_usd_micros: 100_000,
        supported_hosts: &hosts,
        serving_host_pin: Some(&pin),
        prior_attempt_phase: DispatchPhase::NotDispatched,
    };
    let uncertain_fallback = RouteCandidate {
        agent,
        offering,
        descriptor: &d,
        supply_v1: supply("openrouter", "pi", "ordinary-api-key-v1"),
        host_proof: None,
        billing: BillingClass::PaidApi,
        permitted: true,
        agent_initiated_allowed: true,
        quota_available: true,
        spend_cap_usd_micros: Some(500_000),
        estimated_cost_usd_micros: 100_000,
        supported_hosts: &hosts,
        serving_host_pin: Some(&pin),
        prior_attempt_phase: DispatchPhase::DispatchedOrUncertain,
    };
    let stopped =
        evaluate_route_with_fallback(&db, &approved_ctx, &GOOD, &[primary3, uncertain_fallback])
            .await?;
    assert!(stopped.selected.is_none());
    assert!(
        stopped.refusals[1]
            .reason
            .contains("cannot_fallback_after_dispatched_or_uncertain")
    );
    Ok(())
}

#[tokio::test]
async fn relace_grants_isolation_budget_race_and_embeddings_v1_strict_validation() -> Result<()> {
    let relace = descriptor::relace()?;
    assert_eq!(descriptor::builtin("relace")?.digest(), relace.digest());
    let (embed_url, embed_ep) = relace.tool_endpoint(ToolTask::Embed, None)?;
    assert_eq!(embed_url.as_str(), "https://api.relace.run/v1/embeddings");
    let embed_profile = embed_ep.embed_profile.expect("embed profile");

    let account = "12345678-1234-1234-1234-123456789abc";
    let (_dir, db, agent) = setup_store_with_agent("relace", account).await?;
    let provider = relace.register(&db, "owner", None, &GOOD).await?;
    let embed_model = db
        .append_supply(
            "owner",
            None,
            &Card::Model {
                canonical_id: "relace-embed-v1".into(),
                maker: "relace".into(),
                lineage: Lineage::Exact,
            },
        )
        .await?;
    let embed_offering = db
        .append_supply(
            "owner",
            None,
            &Card::Offering {
                provider: provider.clone(),
                model: embed_model.clone(),
                remote_id: "relace-embed-v1".into(),
                endpoint: embed_url.to_string(),
                protocol: Protocol::EmbeddingsV1,
                pricing_revision: 1,
                context_window: 8192,
                data_policy: "standard".into(),
                capabilities: BTreeMap::from([("embed".into(), Evidence::Verified)]),
                task: Task::Embed,
            },
        )
        .await?;
    let apply_model = db
        .append_supply(
            "owner",
            None,
            &Card::Model {
                canonical_id: "relace-apply-3".into(),
                maker: "relace".into(),
                lineage: Lineage::Exact,
            },
        )
        .await?;
    let apply_offering = db
        .append_supply(
            "owner",
            None,
            &Card::Offering {
                provider,
                model: apply_model,
                remote_id: "relace-apply-3".into(),
                endpoint: relace.endpoint(None)?.to_string(),
                protocol: Protocol::OpenaiChat,
                pricing_revision: 1,
                context_window: 32_768,
                data_policy: "standard".into(),
                capabilities: BTreeMap::from([("apply".into(), Evidence::Verified)]),
                task: Task::Apply,
            },
        )
        .await?;

    // Unconfirmed grant issuance fails.
    assert!(
        db.issue_tool_grant(
            "owner",
            &NewToolGrant {
                owner_confirmed: false,
                agent: agent.clone(),
                tool_id: "relace.embed".into(),
                tool_revision: 1,
                task: ToolGrantTask::Embed,
                offering: embed_offering.clone(),
                account_id: account.into(),
                credential_generation: 1,
                entitlement_id: "ent-1".into(),
                expires_at_ms: 10_000,
                cap_usd_micros: 1_000,
                now_ms: 1_000,
            }
        )
        .await
        .is_err()
    );

    let embed_grant = db
        .issue_tool_grant(
            "owner",
            &NewToolGrant {
                owner_confirmed: true,
                agent: agent.clone(),
                tool_id: "relace.embed".into(),
                tool_revision: 1,
                task: ToolGrantTask::Embed,
                offering: embed_offering.clone(),
                account_id: account.into(),
                credential_generation: 1,
                entitlement_id: "ent-1".into(),
                expires_at_ms: 10_000,
                cap_usd_micros: 1_000,
                now_ms: 1_000,
            },
        )
        .await?;

    // Paid API agent_initiated remains default (NULL/deny).
    let meta = db.account_metadata("owner", account).await?.unwrap();
    assert!(meta.agent_initiated_use.is_none());

    // Prove Embed grant denies fast_apply, compact, child sessions, general model, sibling tool.
    for (class, tool_id, offering) in [
        (
            InvocationClass::SpecializedTool(ToolGrantTask::Apply),
            "relace.fast_apply",
            &apply_offering,
        ),
        (InvocationClass::Compact, "relace.embed", &embed_offering),
        (
            InvocationClass::ChildSessionSpawn,
            "relace.embed",
            &embed_offering,
        ),
        (
            InvocationClass::GeneralAgenticModel,
            "relace.embed",
            &embed_offering,
        ),
        (
            InvocationClass::SpecializedTool(ToolGrantTask::Embed),
            "relace.sibling",
            &embed_offering,
        ),
    ] {
        assert!(
            authorize_and_hold_tool_call(
                &db,
                &SpecializedToolDispatch {
                    owner: "owner",
                    grant_id: &embed_grant.grant_id,
                    operation_id: "op-denied",
                    invocation_class: class,
                    agent: &agent,
                    tool_id,
                    tool_revision: 1,
                    offering,
                    account_id: account,
                    credential_generation: 1,
                    entitlement_id: "ent-1",
                    descriptor: &relace,
                    worst_case_usd_micros: Some(100),
                    narrower_cap_usd_micros: None,
                    explicit_block: false,
                    now_ms: 2_000,
                },
                &GOOD,
            )
            .await
            .is_err()
        );
    }

    // Unknown worst-case bound denies before dispatch.
    assert!(
        authorize_and_hold_tool_call(
            &db,
            &SpecializedToolDispatch {
                owner: "owner",
                grant_id: &embed_grant.grant_id,
                operation_id: "op-unknown-bound",
                invocation_class: InvocationClass::SpecializedTool(ToolGrantTask::Embed),
                agent: &agent,
                tool_id: "relace.embed",
                tool_revision: 1,
                offering: &embed_offering,
                account_id: account,
                credential_generation: 1,
                entitlement_id: "ent-1",
                descriptor: &relace,
                worst_case_usd_micros: None,
                narrower_cap_usd_micros: None,
                explicit_block: false,
                now_ms: 2_000,
            },
            &GOOD,
        )
        .await
        .is_err()
    );

    // Reserve worst-case cost (600 of 1000 cap). Second concurrent 600 fails cap!
    let hold1 = authorize_and_hold_tool_call(
        &db,
        &SpecializedToolDispatch {
            owner: "owner",
            grant_id: &embed_grant.grant_id,
            operation_id: "op-embed-1",
            invocation_class: InvocationClass::SpecializedTool(ToolGrantTask::Embed),
            agent: &agent,
            tool_id: "relace.embed",
            tool_revision: 1,
            offering: &embed_offering,
            account_id: account,
            credential_generation: 1,
            entitlement_id: "ent-1",
            descriptor: &relace,
            worst_case_usd_micros: Some(600),
            narrower_cap_usd_micros: None,
            explicit_block: false,
            now_ms: 2_000,
        },
        &GOOD,
    )
    .await?;
    assert_eq!(hold1.state, HoldState::Held);
    assert!(
        authorize_and_hold_tool_call(
            &db,
            &SpecializedToolDispatch {
                owner: "owner",
                grant_id: &embed_grant.grant_id,
                operation_id: "op-embed-race",
                invocation_class: InvocationClass::SpecializedTool(ToolGrantTask::Embed),
                agent: &agent,
                tool_id: "relace.embed",
                tool_revision: 1,
                offering: &embed_offering,
                account_id: account,
                credential_generation: 1,
                entitlement_id: "ent-1",
                descriptor: &relace,
                worst_case_usd_micros: Some(600),
                narrower_cap_usd_micros: None,
                explicit_block: false,
                now_ms: 2_000,
            },
            &GOOD,
        )
        .await
        .is_err()
    );

    // Strict embeddings_v1 request and HTTP 200 JSON validation.
    let inputs = vec!["hello".into(), "world".into()];
    let embed_req = EmbeddingsRequest {
        descriptor: &relace,
        account_id: None,
        model: "relace-embed-v1",
        inputs: &inputs,
        price_usd_micros_per_mtok: 100_000,
    };
    let (body, _) = embed_req.body()?;
    assert_eq!(
        body,
        json!({"model": "relace-embed-v1", "input": ["hello", "world"], "encoding_format": "float"})
    );
    let vec_ok: Vec<f64> = vec![0.25; embed_profile.dimensions as usize];
    let valid_reply = serde_json::to_vec(&json!({
        "object": "list",
        "model": "relace-embed-v1",
        "data": [
            {"object": "embedding", "index": 1, "embedding": vec_ok},
            {"object": "embedding", "index": 0, "embedding": vec_ok}
        ],
        "usage": {"prompt_tokens": 500, "total_tokens": 500}
    }))?;
    let validated = validate_embeddings_reply(
        200,
        &valid_reply,
        "relace-embed-v1",
        2,
        &embed_profile,
        100_000,
    )?;
    assert_eq!(validated.vectors.len(), 2);
    assert_eq!(validated.prompt_tokens, 500);
    assert_eq!(validated.billed_usd_micros, 50);

    // Reject duplicate indices, wrong dimensions, unknown fields, non-200, mismatched total_tokens.
    for (status, bad_body) in [
        (201, valid_reply.clone()),
        (
            200,
            serde_json::to_vec(&json!({"model":"wrong","data":[],"usage":{"prompt_tokens":1}}))?,
        ),
        (
            200,
            serde_json::to_vec(
                &json!({"model":"relace-embed-v1","extra":true,"data":[{"index":0,"embedding":vec_ok},{"index":1,"embedding":vec_ok}],"usage":{"prompt_tokens":1}}),
            )?,
        ),
        (
            200,
            serde_json::to_vec(
                &json!({"model":"relace-embed-v1","data":[{"index":0,"embedding":vec_ok},{"index":0,"embedding":vec_ok}],"usage":{"prompt_tokens":1}}),
            )?,
        ),
        (
            200,
            serde_json::to_vec(
                &json!({"model":"relace-embed-v1","data":[{"index":0,"embedding":[1.0,2.0]},{"index":1,"embedding":[1.0,2.0]}],"usage":{"prompt_tokens":1}}),
            )?,
        ),
        (
            200,
            serde_json::to_vec(
                &json!({"model":"relace-embed-v1","data":[{"index":0,"embedding":vec_ok},{"index":1,"embedding":vec_ok}],"usage":{"prompt_tokens":5,"total_tokens":6}}),
            )?,
        ),
    ] {
        assert!(
            validate_embeddings_reply(
                status,
                &bad_body,
                "relace-embed-v1",
                2,
                &embed_profile,
                100_000
            )
            .is_err()
        );
    }

    // Settle op-embed-1 once by receipt; duplicate settle fails closed.
    let settled = settle_tool_call(
        &db,
        &ToolReceiptAttribution {
            owner: "owner",
            operation_id: "op-embed-1",
            receipt_id: "rcpt-embed-1",
            account_id: account,
            entitlement_id: "ent-1",
            provider_key: "relace",
            offering: &embed_offering,
            model_id: &embed_model.id,
            agent_id: &agent.id,
            pricing_revision: 1,
            actual_usd_micros: validated.billed_usd_micros,
            input_tokens: Some(i64::try_from(validated.prompt_tokens)?),
            output_tokens: None,
            now_ms: 2_500,
        },
    )
    .await?;
    assert_eq!(settled.state, HoldState::Settled);
    assert!(
        db.finalize_tool_grant_cost(
            "owner",
            "op-embed-1",
            ToolGrantSettlement::Settled {
                receipt_id: "rcpt-embed-1".into(),
                actual_usd_micros: 50,
            },
            2_600,
        )
        .await
        .is_err()
    );
    let updated_grant = db.load_tool_grant("owner", &embed_grant.grant_id).await?;
    assert_eq!(updated_grant.spent_usd_micros, 50);
    assert_eq!(updated_grant.held_usd_micros, 0);

    // Invalid reply retains uncertain hold and blocks releasing it as non-dispatched.
    authorize_and_hold_tool_call(
        &db,
        &SpecializedToolDispatch {
            owner: "owner",
            grant_id: &embed_grant.grant_id,
            operation_id: "op-uncertain",
            invocation_class: InvocationClass::SpecializedTool(ToolGrantTask::Embed),
            agent: &agent,
            tool_id: "relace.embed",
            tool_revision: 1,
            offering: &embed_offering,
            account_id: account,
            credential_generation: 1,
            entitlement_id: "ent-1",
            descriptor: &relace,
            worst_case_usd_micros: Some(400),
            narrower_cap_usd_micros: None,
            explicit_block: false,
            now_ms: 3_000,
        },
        &GOOD,
    )
    .await?;
    let uncertain = db
        .finalize_tool_grant_cost(
            "owner",
            "op-uncertain",
            ToolGrantSettlement::Uncertain,
            3_100,
        )
        .await?;
    assert_eq!(uncertain.state, HoldState::Uncertain);
    assert_eq!(
        db.load_tool_grant("owner", &embed_grant.grant_id)
            .await?
            .held_usd_micros,
        400
    );
    assert!(
        db.finalize_tool_grant_cost(
            "owner",
            "op-uncertain",
            ToolGrantSettlement::ProvenNotDispatched,
            3_200
        )
        .await
        .is_err()
    );

    // Revoking denies subsequent dispatch.
    db.revoke_tool_grant("owner", &embed_grant.grant_id, true, 4_000)
        .await?;
    assert!(
        authorize_and_hold_tool_call(
            &db,
            &SpecializedToolDispatch {
                owner: "owner",
                grant_id: &embed_grant.grant_id,
                operation_id: "op-after-revoke",
                invocation_class: InvocationClass::SpecializedTool(ToolGrantTask::Embed),
                agent: &agent,
                tool_id: "relace.embed",
                tool_revision: 1,
                offering: &embed_offering,
                account_id: account,
                credential_generation: 1,
                entitlement_id: "ent-1",
                descriptor: &relace,
                worst_case_usd_micros: Some(10),
                narrower_cap_usd_micros: None,
                explicit_block: false,
                now_ms: 4_100,
            },
            &GOOD,
        )
        .await
        .is_err()
    );

    // Passive spend ledger deduplicates retries and forbids Unknown = $0.
    let spend = db.list_passive_spend("owner", 10).await?;
    assert_eq!(spend.len(), 1);
    assert_eq!(spend[0].charge_kind, ChargeKind::Tool);
    assert!(!db.append_passive_spend("owner", &spend[0]).await?);
    assert!(
        db.append_passive_spend(
            "owner",
            &PassiveSpendRecord {
                receipt_id: "rcpt-unknown-bad".into(),
                contribution_key: "turn:1".into(),
                account_id: account.into(),
                entitlement_id: None,
                provider_key: Some("openrouter".into()),
                offering_id: None,
                offering_revision: None,
                model_id: None,
                runtime: Some("pi".into()),
                agent_id: None,
                pricing_revision: None,
                downstream_host: None,
                cost_provenance: CostProvenance::Unknown,
                cost_usd_micros: Some(0),
                billing_mode: BillingMode::ApiUsd,
                charge_kind: ChargeKind::Turn,
                input_tokens: None,
                output_tokens: None,
                recorded_at_ms: 5_000,
            }
        )
        .await
        .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn custom_endpoint_enforces_destination_guards_and_origin_change_rotation() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::connect("sqlite::memory:", dir.path().join("artifacts")).await?;
    db.migrate().await?;
    let auth = ProviderAuthService::open(dir.path())?;
    let account = "11111111-1111-4111-8111-111111111111";

    // Reject Floor overrides, reserved destinations, SSRF IPs, and colliding namespaces.
    for bad_json in [
        json!({"provider_key":"custom-1","revision":1,"label":"X","base_url":"https://llm.example.org/v1/chat/completions","protocol":"openai_chat","auth":"bearer","models":["m"],"floor":"none"}),
        json!({"provider_key":"custom-1","revision":1,"label":"X","base_url":"https://api.anthropic.com/v1/messages","protocol":"anthropic_messages","auth":"api_key","models":["m"]}),
        json!({"provider_key":"custom-1","revision":1,"label":"X","base_url":"https://127.0.0.1/v1/chat/completions","protocol":"openai_chat","auth":"bearer","models":["m"]}),
        json!({"provider_key":"openrouter","revision":1,"label":"X","base_url":"https://llm.example.org/v1/chat/completions","protocol":"openai_chat","auth":"bearer","models":["m"]}),
        json!({"provider_key":"custom-1","revision":1,"label":"X","base_url":"https://llm.example.org/v1/embeddings","protocol":"embeddings_v1","auth":"bearer","models":["m"]}),
    ] {
        assert!(
            register_custom_endpoint_json(
                &db,
                &auth,
                &serde_json::to_vec(&bad_json)?,
                &CustomEndpointRegistration {
                    owner: "owner",
                    account_id: account,
                    expected_revision: 0,
                    provider_head: None,
                    credential_generation: 1,
                    owner_confirmed_origin_change: false,
                    api_token: "opaque-token-1",
                    now_ms: 1_000,
                },
                &GOOD,
            )
            .await
            .is_err(),
            "{bad_json}"
        );
    }

    // Valid Tier 3 registration.
    let first = register_custom_endpoint(
        &db,
        &auth,
        &CustomEndpointSpec {
            provider_key: "custom-lab".into(),
            revision: 1,
            label: "Lab Endpoint".into(),
            base_url: "https://one.example.org/v1/chat/completions".into(),
            protocol: descriptor::Protocol::OpenaiChat,
            auth: Auth::Bearer,
            models: vec!["lab-model-1".into()],
        },
        &CustomEndpointRegistration {
            owner: "owner",
            account_id: account,
            expected_revision: 0,
            provider_head: None,
            credential_generation: 1,
            owner_confirmed_origin_change: false,
            api_token: "opaque-token-1",
            now_ms: 1_000,
        },
        &GOOD,
    )
    .await?;
    assert_eq!(first.record.origin, "https://one.example.org");

    // Origin change without owner confirmation fails.
    let changed_spec = CustomEndpointSpec {
        provider_key: "custom-lab".into(),
        revision: 2,
        label: "Lab Endpoint".into(),
        base_url: "https://two.example.org/v1/chat/completions".into(),
        protocol: descriptor::Protocol::OpenaiChat,
        auth: Auth::Bearer,
        models: vec!["lab-model-1".into()],
    };
    assert!(
        register_custom_endpoint(
            &db,
            &auth,
            &changed_spec,
            &CustomEndpointRegistration {
                owner: "owner",
                account_id: account,
                expected_revision: 1,
                provider_head: Some(&first.provider_pin),
                credential_generation: 2,
                owner_confirmed_origin_change: false,
                api_token: "opaque-token-2",
                now_ms: 2_000,
            },
            &GOOD,
        )
        .await
        .is_err()
    );
    // Origin change reusing old credential generation fails.
    assert!(
        register_custom_endpoint(
            &db,
            &auth,
            &changed_spec,
            &CustomEndpointRegistration {
                owner: "owner",
                account_id: account,
                expected_revision: 1,
                provider_head: Some(&first.provider_pin),
                credential_generation: 1,
                owner_confirmed_origin_change: true,
                api_token: "opaque-token-1",
                now_ms: 2_000,
            },
            &GOOD,
        )
        .await
        .is_err()
    );
    // Origin change with owner confirmation AND fresh credential generation succeeds.
    let second = register_custom_endpoint(
        &db,
        &auth,
        &changed_spec,
        &CustomEndpointRegistration {
            owner: "owner",
            account_id: account,
            expected_revision: 1,
            provider_head: Some(&first.provider_pin),
            credential_generation: 2,
            owner_confirmed_origin_change: true,
            api_token: "opaque-token-2",
            now_ms: 2_000,
        },
        &GOOD,
    )
    .await?;
    assert_eq!(second.record.origin, "https://two.example.org");
    assert_eq!(second.record.credential_generation, 2);
    Ok(())
}
