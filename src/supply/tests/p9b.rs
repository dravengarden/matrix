use super::{GOOD, supply};
use crate::{
    provider_service::ProviderAuthService,
    store::{
        Store,
        supply::{
            BillingMode, Card, ChargeKind, Choice, CostProvenance, Evidence, HoldState, Lineage,
            NewToolGrant, PassiveSpendRecord, Pin, Protocol, Selector, Task, ToolGrantSettlement,
            ToolGrantTask,
        },
    },
    supply::{
        Floor,
        catalog::{
            Admission, Initiator,
            custom::{
                CustomEndpointRegistration, register_custom_endpoint, register_custom_endpoint_json,
            },
            grants::{
                InvocationClass, SpecializedToolDispatch, ToolReceiptAttribution,
                authorize_and_hold_tool_call, settle_tool_call,
            },
            openrouter::{
                BillingClass, CandidateAttemptState, EffortLevel, GateCheckRequest, LineageRecord,
                LineageRegistry, ModelFamily, OpenRouterCatalogEntry, PaidFallbackAuthorization,
                RiskTier, RouteCandidate, RouteEvaluationContext, SelectionContext, ServingHostPin,
                build_openrouter_request_body, can_substitute_model, check_lineage_gates,
                check_offering_fence, evaluate_route_with_fallback, ingest_openrouter_catalog,
                reject_byok_options,
            },
        },
        custody::{Binding, Projection},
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
        "Check docs for sk-ant-example and gateway.ai.cloudflare.com safely",
        "zdr",
        &hosts,
        Some(&good_pin),
    )?;
    assert_eq!(req_body["provider"]["only"], json!(["anthropic"]));
    assert_eq!(req_body["provider"]["allow_fallbacks"], json!(false));
    assert_eq!(req_body["provider"]["zdr"], json!(true));
    assert_eq!(req_body["provider"]["data_collection"], json!("deny"));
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
    // Repeated ingest with identical entries is idempotent (same IDs, rev 1, zero duplicates).
    let repeated =
        ingest_openrouter_catalog(&db, "owner", &provider, &d, &registry, &entries).await?;
    assert_eq!(repeated, ingested);
    // Changing an entry bumps its revision to 2 without creating a duplicate ID.
    let mut updated_entries = entries.clone();
    updated_entries[0].context_window = 256_000;
    updated_entries[0].serving_hosts = vec!["fireworks".into(), "anthropic".into()];
    let bumped =
        ingest_openrouter_catalog(&db, "owner", &provider, &d, &registry, &updated_entries).await?;
    assert_eq!(bumped[0].id, ingested[0].id);
    assert_eq!(bumped[0].revision, 2);
    assert_eq!(bumped[1], ingested[1]);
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
                serving_hosts: vec!["openai".into()],
            },
        )
        .await?;
    let choice = Choice {
        offering_id: offering.id.clone(),
        offering_revision: offering.revision,
    };
    db.bind_shortlist("owner", &agent, &choice, std::slice::from_ref(&choice))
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
        descriptor_account_id: None,
        supply_v1: supply("openrouter", "pi", "ordinary-api-key-v1"),
        host_proof: None,
        billing: BillingClass::Subscription,
        permitted: true,
        agent_initiated_allowed: true,
        quota_available: false, // exhausted -> triggers fallback
        spend_cap_usd_micros: Some(500_000),
        estimated_cost_usd_micros: 100_000,
        serving_host_pin: Some(&pin),
        prior_attempt: CandidateAttemptState::Untried,
    };
    let fallback_paid = RouteCandidate {
        agent: agent.clone(),
        offering: offering.clone(),
        descriptor: &d,
        descriptor_account_id: None,
        supply_v1: supply("openrouter", "pi", "ordinary-api-key-v1"),
        host_proof: None,
        billing: BillingClass::PaidApi,
        permitted: true,
        agent_initiated_allowed: true,
        quota_available: true,
        spend_cap_usd_micros: Some(500_000),
        estimated_cost_usd_micros: 100_000,
        serving_host_pin: Some(&pin),
        prior_attempt: CandidateAttemptState::Untried,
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
        descriptor_account_id: None,
        supply_v1: supply("openrouter", "pi", "ordinary-api-key-v1"),
        host_proof: None,
        billing: BillingClass::Subscription,
        permitted: true,
        agent_initiated_allowed: true,
        quota_available: true,
        spend_cap_usd_micros: Some(500_000),
        estimated_cost_usd_micros: 100_000,
        serving_host_pin: Some(&pin),
        prior_attempt: CandidateAttemptState::ProvenNotDispatched,
    };
    let fallback2 = RouteCandidate {
        agent: agent.clone(),
        offering: offering.clone(),
        descriptor: &d,
        descriptor_account_id: None,
        supply_v1: supply("openrouter", "pi", "ordinary-api-key-v1"),
        host_proof: None,
        billing: BillingClass::PaidApi,
        permitted: true,
        agent_initiated_allowed: true,
        quota_available: true,
        spend_cap_usd_micros: Some(500_000),
        estimated_cost_usd_micros: 100_000,
        serving_host_pin: Some(&pin),
        prior_attempt: CandidateAttemptState::Untried,
    };
    let approved_ctx = RouteEvaluationContext {
        paid_fallback_auth: Some(&auth),
        ..base_ctx
    };
    // ProvenNotDispatched primary is skipped (not re-selected) and falls back cleanly.
    let approved =
        evaluate_route_with_fallback(&db, &approved_ctx, &GOOD, &[primary2, fallback2]).await?;
    assert_eq!(approved.selected, Some((agent.clone(), offering.clone())));
    assert_eq!(approved.refusals.len(), 1);
    assert_eq!(
        approved.refusals[0].reason,
        "prior_attempt_failed_before_dispatch"
    );

    // Uncertain dispatch on candidates[0] halts immediately without re-selecting or advancing.
    let uncertain_primary = RouteCandidate {
        agent: agent.clone(),
        offering: offering.clone(),
        descriptor: &d,
        descriptor_account_id: None,
        supply_v1: supply("openrouter", "pi", "ordinary-api-key-v1"),
        host_proof: None,
        billing: BillingClass::Subscription,
        permitted: true,
        agent_initiated_allowed: true,
        quota_available: true,
        spend_cap_usd_micros: Some(500_000),
        estimated_cost_usd_micros: 100_000,
        serving_host_pin: Some(&pin),
        prior_attempt: CandidateAttemptState::DispatchedOrUncertain,
    };
    let untried_fallback = RouteCandidate {
        agent,
        offering,
        descriptor: &d,
        descriptor_account_id: None,
        supply_v1: supply("openrouter", "pi", "ordinary-api-key-v1"),
        host_proof: None,
        billing: BillingClass::PaidApi,
        permitted: true,
        agent_initiated_allowed: true,
        quota_available: true,
        spend_cap_usd_micros: Some(500_000),
        estimated_cost_usd_micros: 100_000,
        serving_host_pin: Some(&pin),
        prior_attempt: CandidateAttemptState::Untried,
    };
    let stopped = evaluate_route_with_fallback(
        &db,
        &approved_ctx,
        &GOOD,
        &[uncertain_primary, untried_fallback],
    )
    .await?;
    assert!(stopped.selected.is_none());
    assert_eq!(stopped.refusals.len(), 1);
    assert!(
        stopped.refusals[0]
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
    let (dir, db, agent) = setup_store_with_agent("relace", account).await?;
    let auth = ProviderAuthService::open(dir.path())?;
    let relace_proj = Projection {
        binding: Binding {
            supply_v1: supply("relace", "pi", "ordinary-api-key-v1"),
            backend: "pi.openai_chat".into(),
            owner: "owner".into(),
            account: account.into(),
            custody: "portable".into(),
            generation: 1,
        },
        descriptor_digest: relace.digest().into(),
        account_id: None,
    };
    relace_proj.enroll(&auth, &relace, "relace-opaque-1")?;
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
                serving_hosts: Vec::new(),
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
                serving_hosts: Vec::new(),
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
                &auth,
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
            &auth,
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
        &auth,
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
            &auth,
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

    // Settle op-embed-1 atomically in one transaction (hold + grant + passive_spend_ledger).
    let attr = ToolReceiptAttribution {
        owner: "owner",
        operation_id: "op-embed-1",
        receipt_id: "rcpt-embed-1",
        pricing_revision: 1,
        actual_usd_micros: validated.billed_usd_micros,
        input_tokens: Some(i64::try_from(validated.prompt_tokens)?),
        output_tokens: None,
        now_ms: 2_500,
    };
    let settled = settle_tool_call(&db, &attr).await?;
    assert_eq!(settled.state, HoldState::Settled);
    // Exact same (receipt_id, actual_usd_micros) replay is idempotent and returns existing hold.
    let replayed = settle_tool_call(&db, &attr).await?;
    assert_eq!(replayed, settled);
    // Conflicting receipt or amount replay fails closed.
    assert!(
        db.finalize_tool_grant_cost(
            "owner",
            "op-embed-1",
            ToolGrantSettlement::Settled {
                receipt_id: "rcpt-embed-conflict".into(),
                actual_usd_micros: 50,
                spend: None,
            },
            2_600,
        )
        .await
        .is_err()
    );
    assert!(
        db.finalize_tool_grant_cost(
            "owner",
            "op-embed-1",
            ToolGrantSettlement::Settled {
                receipt_id: "rcpt-embed-1".into(),
                actual_usd_micros: 51,
                spend: None,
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
        &auth,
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
            &auth,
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

    // Passive spend ledger derived account/entitlement/provider/offering/model/agent from grant.
    let spend = db.list_passive_spend("owner", 10).await?;
    assert_eq!(spend.len(), 1);
    assert_eq!(spend[0].charge_kind, ChargeKind::Tool);
    assert_eq!(spend[0].account_id, account);
    assert_eq!(spend[0].entitlement_id.as_deref(), Some("ent-1"));
    assert_eq!(spend[0].provider_key.as_deref(), Some("relace"));
    assert_eq!(
        spend[0].offering_id.as_deref(),
        Some(embed_offering.id.as_str())
    );
    assert_eq!(spend[0].model_id.as_deref(), Some(embed_model.id.as_str()));
    assert_eq!(spend[0].agent_id.as_deref(), Some(agent.id.as_str()));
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

#[tokio::test]
async fn custom_endpoint_same_origin_rev2_and_vault_first_validation() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::connect("sqlite::memory:", dir.path().join("artifacts")).await?;
    db.migrate().await?;
    let auth = ProviderAuthService::open(dir.path())?;
    let account = "22222222-2222-4222-8222-222222222222";

    let spec_v1 = CustomEndpointSpec {
        provider_key: "custom-same".into(),
        revision: 1,
        label: "Lab v1".into(),
        base_url: "https://one.example.org/v1/chat/completions".into(),
        protocol: descriptor::Protocol::OpenaiChat,
        auth: Auth::Bearer,
        models: vec!["lab-1".into()],
    };
    // Rejected tokens (sk-ant-, ya29.) must fail BEFORE any DB write.
    for bad_token in ["sk-ant-forbidden", "ya29.forbidden"] {
        assert!(
            register_custom_endpoint(
                &db,
                &auth,
                &spec_v1,
                &CustomEndpointRegistration {
                    owner: "owner",
                    account_id: account,
                    expected_revision: 0,
                    provider_head: None,
                    credential_generation: 1,
                    owner_confirmed_origin_change: false,
                    api_token: bad_token,
                    now_ms: 1_000,
                },
                &GOOD,
            )
            .await
            .is_err()
        );
        assert!(
            db.custom_endpoint_state("owner", "custom-same", None)
                .await?
                .0
                .is_none()
        );
    }

    // Retry rev 1 with valid token succeeds cleanly at expected_revision = 0.
    let v1 = register_custom_endpoint(
        &db,
        &auth,
        &spec_v1,
        &CustomEndpointRegistration {
            owner: "owner",
            account_id: account,
            expected_revision: 0,
            provider_head: None,
            credential_generation: 1,
            owner_confirmed_origin_change: false,
            api_token: "opaque-v1",
            now_ms: 1_100,
        },
        &GOOD,
    )
    .await?;
    assert_eq!(v1.record.revision, 1);

    // Same-origin rev 2 update (new label, path, models) succeeds with gen=2 and confirmed=false.
    let spec_v2 = CustomEndpointSpec {
        provider_key: "custom-same".into(),
        revision: 2,
        label: "Lab v2".into(),
        base_url: "https://one.example.org/v2/chat/completions".into(),
        protocol: descriptor::Protocol::OpenaiChat,
        auth: Auth::Bearer,
        models: vec!["lab-1".into(), "lab-2".into()],
    };
    let v2 = register_custom_endpoint(
        &db,
        &auth,
        &spec_v2,
        &CustomEndpointRegistration {
            owner: "owner",
            account_id: account,
            expected_revision: 1,
            provider_head: Some(&v1.provider_pin),
            credential_generation: 2,
            owner_confirmed_origin_change: false,
            api_token: "opaque-v2",
            now_ms: 2_000,
        },
        &GOOD,
    )
    .await?;
    assert_eq!(v2.record.revision, 2);
    assert_eq!(v2.record.origin, "https://one.example.org");
    assert_eq!(v2.record.models.len(), 2);

    // Failed origin-change attempt with rejected token preserves DB & vault origin on retry.
    let spec_v3_new_origin = CustomEndpointSpec {
        provider_key: "custom-same".into(),
        revision: 3,
        label: "Lab v3".into(),
        base_url: "https://two.example.org/v1/chat/completions".into(),
        protocol: descriptor::Protocol::OpenaiChat,
        auth: Auth::Bearer,
        models: vec!["lab-1".into()],
    };
    assert!(
        register_custom_endpoint(
            &db,
            &auth,
            &spec_v3_new_origin,
            &CustomEndpointRegistration {
                owner: "owner",
                account_id: account,
                expected_revision: 2,
                provider_head: Some(&v2.provider_pin),
                credential_generation: 3,
                owner_confirmed_origin_change: true,
                api_token: "sk-ant-rejected",
                now_ms: 3_000,
            },
            &GOOD,
        )
        .await
        .is_err()
    );
    assert_eq!(
        db.custom_endpoint_state("owner", "custom-same", None)
            .await?
            .0
            .map(|(r, o, c, _)| (r, o, c)),
        Some((2, "https://one.example.org".into(), 2))
    );
    // Retrying new origin without confirmation MUST still be refused.
    assert!(
        register_custom_endpoint(
            &db,
            &auth,
            &spec_v3_new_origin,
            &CustomEndpointRegistration {
                owner: "owner",
                account_id: account,
                expected_revision: 2,
                provider_head: Some(&v2.provider_pin),
                credential_generation: 3,
                owner_confirmed_origin_change: false,
                api_token: "opaque-v3",
                now_ms: 3_100,
            },
            &GOOD,
        )
        .await
        .is_err()
    );
    // Retrying with confirmation and fresh key succeeds cleanly.
    let v3 = register_custom_endpoint(
        &db,
        &auth,
        &spec_v3_new_origin,
        &CustomEndpointRegistration {
            owner: "owner",
            account_id: account,
            expected_revision: 2,
            provider_head: Some(&v2.provider_pin),
            credential_generation: 3,
            owner_confirmed_origin_change: true,
            api_token: "opaque-v3",
            now_ms: 3_200,
        },
        &GOOD,
    )
    .await?;
    assert_eq!(v3.record.revision, 3);
    assert_eq!(v3.record.origin, "https://two.example.org");

    // Stale provider_head fails BEFORE mutating vault (generation stays 3) or DB (rev stays 3).
    let spec_v4 = CustomEndpointSpec {
        provider_key: "custom-same".into(),
        revision: 4,
        label: "Lab v4".into(),
        base_url: "https://two.example.org/v4/chat/completions".into(),
        protocol: descriptor::Protocol::OpenaiChat,
        auth: Auth::Bearer,
        models: vec!["lab-4".into()],
    };
    assert!(
        register_custom_endpoint(
            &db,
            &auth,
            &spec_v4,
            &CustomEndpointRegistration {
                owner: "owner",
                account_id: account,
                expected_revision: 3,
                provider_head: Some(&v1.provider_pin), // stale rev 1 instead of rev 3
                credential_generation: 4,
                owner_confirmed_origin_change: false,
                api_token: "opaque-v4",
                now_ms: 4_000,
            },
            &GOOD,
        )
        .await
        .is_err()
    );
    assert_eq!(
        crate::supply::custody::vault_current_generation(&auth, account)?,
        Some(3)
    );
    assert_eq!(
        db.custom_endpoint_state("owner", "custom-same", None)
            .await?
            .0
            .map(|(r, o, c, _)| (r, o, c)),
        Some((3, "https://two.example.org".into(), 3))
    );

    // Exact idempotent replay of v3 returns the exact stored record and Provider pin cleanly.
    let v3_replay = register_custom_endpoint(
        &db,
        &auth,
        &spec_v3_new_origin,
        &CustomEndpointRegistration {
            owner: "owner",
            account_id: account,
            expected_revision: 2,
            provider_head: Some(&v2.provider_pin),
            credential_generation: 3,
            owner_confirmed_origin_change: true,
            api_token: "opaque-v3",
            now_ms: 3_200,
        },
        &GOOD,
    )
    .await?;
    assert_eq!(v3_replay.record, v3.record);
    assert_eq!(v3_replay.provider_pin, v3.provider_pin);
    assert_eq!(
        crate::supply::custody::vault_current_generation(&auth, account)?,
        Some(3)
    );
    Ok(())
}

struct TestOpenRouterPiCatalog {
    digest: String,
    manifest: crate::store::provider_accounts::agent_use::PiManifest,
}
impl crate::supply::catalog::sealed::Installed for TestOpenRouterPiCatalog {}
impl crate::supply::catalog::PiCatalog for TestOpenRouterPiCatalog {
    fn signed_pi(
        &self,
    ) -> Option<(
        String,
        crate::store::provider_accounts::agent_use::PiManifest,
    )> {
        Some((self.digest.clone(), self.manifest.clone()))
    }
}

fn test_pi_catalog_for(vendor: &str) -> Result<TestOpenRouterPiCatalog> {
    use crate::provider_catalog::sdk::{
        StandardProviderSource,
        backend::{Backend, BackendMethod, CredentialKind, Custody},
        build_package,
    };
    use sha2::{Digest, Sha256};
    let source: StandardProviderSource = serde_json::from_str(include_str!(
        "../../../plugins/matrix-pi-openai/provider.json"
    ))?;
    let mut package = build_package(source.compile()?)?;
    let m = &mut package.manifest;
    m.id = "matrix-pi".into();
    m.authentication.schema_version = 2;
    m.authentication.portable_schema = "ordinary-api-key-v1".into();
    m.authentication.projection_schema = "matrix-pi-v1".into();
    m.backends = Some(vec![Backend {
        id: format!("matrix-pi.{vendor}"),
        vendor: vendor.into(),
        available: true,
        methods: vec![BackendMethod {
            id: m.authentication.methods[0].id.clone(),
            kind: CredentialKind::ApiKey,
            credential_schema: "ordinary-api-key-v1".into(),
            custody: Custody::Portable,
            requires_host_placement_pin: false,
            service_admission_required: true,
            network_constraints: vec![],
            identity_extractor: "subject".into(),
        }],
        runtime: m.runtime.clone(),
        projection: m.authentication.clone(),
        model_catalog: Default::default(),
        presets: m.configuration.presets.clone(),
        usage_collector: "usage".into(),
    }]);
    let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(&m)?));
    Ok(TestOpenRouterPiCatalog {
        digest,
        manifest: package.manifest,
    })
}

#[tokio::test]
async fn openrouter_discovered_model_signed_pinned_launch_emits_host_and_zdr_pins() -> Result<()> {
    let d = descriptor::openrouter()?;
    let account = "33333333-3333-4333-8333-333333333333";
    let (dir, db, agent) = setup_store_with_agent("openrouter", account).await?;
    let auth = ProviderAuthService::open(dir.path())?;
    let catalog = test_pi_catalog_for(d.key())?;

    let provider = d.register(&db, "owner", None, &GOOD).await?;
    // Discovered model NOT present in openrouter.json static list.
    let remote_id = "x-ai/grok-4-discovered";
    assert!(!d.models().iter().any(|m| m == remote_id));
    let mut registry = LineageRegistry::new(1)?;
    registry.register(
        "openrouter",
        remote_id,
        LineageRecord {
            canonical_id: "grok-4".into(),
            maker: "xai".into(),
            family: ModelFamily::Grok,
            precision: Lineage::Exact,
        },
    )?;
    let ingested = ingest_openrouter_catalog(
        &db,
        "owner",
        &provider,
        &d,
        &registry,
        &[OpenRouterCatalogEntry {
            remote_id: remote_id.into(),
            context_window: 131_072,
            pricing_revision: 2,
            data_policy: "zdr".into(),
            zdr_supported: true,
            serving_hosts: vec!["fireworks".into(), "together".into()],
        }],
    )
    .await?;
    // Promote discovered offering to verified agentic capability on rev 2.
    let mut card = db
        .supply_revision("owner", crate::store::supply::Facet::Offering, &ingested[0])
        .await?;
    if let Card::Offering { capabilities, .. } = &mut card {
        capabilities.insert("agentic".into(), Evidence::Verified);
    }
    let verified_offering = db.append_supply("owner", Some(&ingested[0]), &card).await?;
    let choice = Choice {
        offering_id: verified_offering.id.clone(),
        offering_revision: verified_offering.revision,
    };
    db.bind_shortlist("owner", &agent, &choice, std::slice::from_ref(&choice))
        .await?;

    let projection = Projection {
        binding: Binding {
            supply_v1: supply(d.key(), "pi", "ordinary-api-key-v1"),
            backend: "pi.openai_chat".into(),
            owner: "owner".into(),
            account: account.into(),
            custody: "portable".into(),
            generation: 1,
        },
        descriptor_digest: d.digest().into(),
        account_id: None,
    };
    projection.enroll(&auth, &d, "or-opaque-token")?;

    let pin = ServingHostPin {
        pinned_hosts: vec!["fireworks".into()],
        allow_fallbacks: false,
        require_zdr: true,
        data_collection_deny: true,
    };
    // Plain Admission::sign() refuses discovered models BEFORE burning operation_id.
    assert!(
        Admission {
            catalog: &catalog,
            initiator: Initiator::Person,
            owner: "owner",
            agent: &agent,
            selection: Selector::Exact(&choice),
            projection: &projection,
            descriptor: &d,
            operation_id: "op-or-pinned-1",
            machine_key: "hawk-key",
            input: "Explain why sk-ant-example should never appear in provider options",
        }
        .sign(&db, &auth)
        .await
        .is_err()
    );
    // Same operation_id succeeds immediately via sign_pinned (proving sign() did not burn it).
    let signed = Admission {
        catalog: &catalog,
        initiator: Initiator::Person,
        owner: "owner",
        agent: &agent,
        selection: Selector::Exact(&choice),
        projection: &projection,
        descriptor: &d,
        operation_id: "op-or-pinned-1",
        machine_key: "hawk-key",
        input: "Explain why sk-ant-example should never appear in provider options",
    }
    .sign_pinned(&db, &auth, Some(pin.clone()))
    .await?;

    let body = signed
        .launch
        .inference(
            &d,
            "Explain why sk-ant-example should never appear in provider options",
        )
        .body()?;
    assert_eq!(body["model"], json!(remote_id));
    assert_eq!(body["provider"]["only"], json!(["fireworks"]));
    assert_eq!(body["provider"]["order"], json!(["fireworks"]));
    assert_eq!(body["provider"]["allow_fallbacks"], json!(false));
    assert_eq!(body["provider"]["zdr"], json!(true));
    assert_eq!(body["provider"]["data_collection"], json!("deny"));

    // A Serving Host pin on a descriptor that cannot represent it fails closed.
    let cf = descriptor::cloudflare()?;
    assert!(
        crate::supply::pi::Inference {
            descriptor: &cf,
            account_id: Some("0123456789abcdef0123456789abcdef"),
            model: &cf.models()[0],
            input: "hello",
        }
        .body_with_pin(
            Some(("off-cf", 1)),
            Some("zdr"),
            &["fireworks".into()],
            Some(&pin),
        )
        .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn route_reauthorization_enforces_shortlist_provider_and_cloudflare_account_id() -> Result<()>
{
    let cf = descriptor::cloudflare()?;
    let cf_acct_hex = "0123456789abcdef0123456789abcdef";
    let account = "44444444-4444-4444-8444-444444444444";
    let (_dir, db, agent) = setup_store_with_agent("cloudflare-workers-ai", account).await?;
    let cf_provider = cf.register(&db, "owner", None, &GOOD).await?;
    let model = db
        .append_supply(
            "owner",
            None,
            &Card::Model {
                canonical_id: "deepseek-r1".into(),
                maker: "deepseek".into(),
                lineage: Lineage::Exact,
            },
        )
        .await?;
    let cf_offering = db
        .append_supply(
            "owner",
            None,
            &Card::Offering {
                provider: cf_provider.clone(),
                model: model.clone(),
                remote_id: cf.models()[0].clone(),
                endpoint: cf.endpoint(Some(cf_acct_hex))?.to_string(),
                protocol: Protocol::OpenaiChat,
                pricing_revision: 1,
                context_window: 65_536,
                data_policy: "standard".into(),
                capabilities: [("agentic".into(), Evidence::Verified)].into(),
                task: Task::Agentic,
                serving_hosts: Vec::new(),
            },
        )
        .await?;
    let mut registry = LineageRegistry::new(1)?;
    registry.register(
        cf.key(),
        &cf.models()[0],
        LineageRecord {
            canonical_id: "deepseek-r1".into(),
            maker: "deepseek".into(),
            family: ModelFamily::DeepSeek,
            precision: Lineage::Exact,
        },
    )?;
    let ctx = RouteEvaluationContext {
        owner: "owner",
        route_id: "rte-cf",
        route_revision: 1,
        primary_billing: BillingClass::PaidApi,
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
    let make_candidate = |ag: Pin, off: Pin, acct: Option<&'static str>| RouteCandidate {
        agent: ag,
        offering: off,
        descriptor: &cf,
        descriptor_account_id: acct,
        supply_v1: supply(cf.key(), "pi", "ordinary-api-key-v1"),
        host_proof: None,
        billing: BillingClass::PaidApi,
        permitted: true,
        agent_initiated_allowed: true,
        quota_available: true,
        spend_cap_usd_micros: Some(500_000),
        estimated_cost_usd_micros: 10_000,
        serving_host_pin: None,
        prior_attempt: CandidateAttemptState::Untried,
    };

    // Foreign Provider card is rejected at shortlist bind time.
    let or = descriptor::openrouter()?;
    let or_provider = or.register(&db, "owner", None, &GOOD).await?;
    let foreign_offering = db
        .append_supply(
            "owner",
            None,
            &Card::Offering {
                provider: or_provider,
                model: model.clone(),
                remote_id: cf.models()[0].clone(),
                endpoint: cf.endpoint(Some(cf_acct_hex))?.to_string(),
                protocol: Protocol::OpenaiChat,
                pricing_revision: 1,
                context_window: 65_536,
                data_policy: "standard".into(),
                capabilities: [("agentic".into(), Evidence::Verified)].into(),
                task: Task::Agentic,
                serving_hosts: Vec::new(),
            },
        )
        .await?;
    let foreign_choice = Choice {
        offering_id: foreign_offering.id.clone(),
        offering_revision: foreign_offering.revision,
    };
    assert!(
        db.bind_shortlist(
            "owner",
            &agent,
            &foreign_choice,
            std::slice::from_ref(&foreign_choice),
        )
        .await
        .is_err()
    );

    // Mismatched Provider descriptor digest on same provider_key is refused in reauthorization.
    let stale_cf_provider = db
        .append_supply(
            "owner",
            Some(&cf_provider),
            &Card::Provider {
                provider_key: cf.key().into(),
                label: cf.label().into(),
                descriptor_digest: "f".repeat(64),
                endpoint: cf.origin().into(),
            },
        )
        .await?;
    let stale_offering = db
        .append_supply(
            "owner",
            None,
            &Card::Offering {
                provider: stale_cf_provider,
                model,
                remote_id: cf.models()[0].clone(),
                endpoint: cf.endpoint(Some(cf_acct_hex))?.to_string(),
                protocol: Protocol::OpenaiChat,
                pricing_revision: 1,
                context_window: 65_536,
                data_policy: "standard".into(),
                capabilities: [("agentic".into(), Evidence::Verified)].into(),
                task: Task::Agentic,
                serving_hosts: Vec::new(),
            },
        )
        .await?;

    // Unshortlisted offering is refused.
    let unshortlisted = evaluate_route_with_fallback(
        &db,
        &ctx,
        &GOOD,
        &[make_candidate(
            agent.clone(),
            cf_offering.clone(),
            Some(cf_acct_hex),
        )],
    )
    .await?;
    assert!(unshortlisted.selected.is_none());

    // Bind shortlist -> Cloudflare Workers AI candidate with 32-hex account_id succeeds!
    let choice = Choice {
        offering_id: cf_offering.id.clone(),
        offering_revision: cf_offering.revision,
    };
    let stale_choice = Choice {
        offering_id: stale_offering.id.clone(),
        offering_revision: stale_offering.revision,
    };
    db.bind_shortlist("owner", &agent, &choice, &[choice.clone(), stale_choice])
        .await?;
    let ok = evaluate_route_with_fallback(
        &db,
        &ctx,
        &GOOD,
        &[make_candidate(
            agent.clone(),
            cf_offering.clone(),
            Some(cf_acct_hex),
        )],
    )
    .await?;
    assert_eq!(ok.selected, Some((agent.clone(), cf_offering.clone())));

    let bad_provider = evaluate_route_with_fallback(
        &db,
        &ctx,
        &GOOD,
        &[make_candidate(
            agent.clone(),
            stale_offering,
            Some(cf_acct_hex),
        )],
    )
    .await?;
    assert!(bad_provider.selected.is_none());
    assert!(
        bad_provider.refusals[0]
            .reason
            .contains("provider_descriptor_mismatch")
    );

    // Superseded Agent revision fails.
    db.execute_for_test(&format!(
        "UPDATE agents SET current_revision = 2 WHERE owner_user_id = 'owner' AND id = '{}'",
        agent.id
    ))
    .await?;
    let superseded = evaluate_route_with_fallback(
        &db,
        &ctx,
        &GOOD,
        &[make_candidate(
            agent.clone(),
            cf_offering.clone(),
            Some(cf_acct_hex),
        )],
    )
    .await?;
    assert!(superseded.selected.is_none());

    // Archived Agent fails even when revision matches.
    db.execute_for_test(&format!(
        "UPDATE agents SET current_revision = 1, archived = 1 WHERE owner_user_id = 'owner' AND id = '{}'",
        agent.id
    ))
    .await?;
    let archived = evaluate_route_with_fallback(
        &db,
        &ctx,
        &GOOD,
        &[make_candidate(agent, cf_offering, Some(cf_acct_hex))],
    )
    .await?;
    assert!(archived.selected.is_none());
    Ok(())
}

#[tokio::test]
async fn relace_grant_dispatch_refuses_disabled_account_rotated_credential_and_archived_or_revised_agent()
-> Result<()> {
    let relace = descriptor::relace()?;
    let (embed_url, _) = relace.tool_endpoint(ToolTask::Embed, None)?;
    let account = "55555555-5555-4555-8555-555555555555";
    let (dir, db, agent) = setup_store_with_agent("relace", account).await?;
    let auth = ProviderAuthService::open(dir.path())?;
    let mut proj = Projection {
        binding: Binding {
            supply_v1: supply("relace", "pi", "ordinary-api-key-v1"),
            backend: "pi.openai_chat".into(),
            owner: "owner".into(),
            account: account.into(),
            custody: "portable".into(),
            generation: 1,
        },
        descriptor_digest: relace.digest().into(),
        account_id: None,
    };
    proj.enroll(&auth, &relace, "relace-gen-1")?;
    let provider = relace.register(&db, "owner", None, &GOOD).await?;
    let model = db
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
    let offering = db
        .append_supply(
            "owner",
            None,
            &Card::Offering {
                provider,
                model,
                remote_id: "relace-embed-v1".into(),
                endpoint: embed_url.to_string(),
                protocol: Protocol::EmbeddingsV1,
                pricing_revision: 1,
                context_window: 8192,
                data_policy: "standard".into(),
                capabilities: BTreeMap::from([("embed".into(), Evidence::Verified)]),
                task: Task::Embed,
                serving_hosts: Vec::new(),
            },
        )
        .await?;
    let grant = db
        .issue_tool_grant(
            "owner",
            &NewToolGrant {
                owner_confirmed: true,
                agent: agent.clone(),
                tool_id: "relace.embed".into(),
                tool_revision: 1,
                task: ToolGrantTask::Embed,
                offering: offering.clone(),
                account_id: account.into(),
                credential_generation: 1,
                entitlement_id: "ent-1".into(),
                expires_at_ms: 100_000,
                cap_usd_micros: 10_000,
                now_ms: 1_000,
            },
        )
        .await?;

    let try_hold = |op: &'static str| {
        let db = &db;
        let auth = &auth;
        let grant_id = &grant.grant_id;
        let agent = &agent;
        let offering = &offering;
        let relace = &relace;
        async move {
            authorize_and_hold_tool_call(
                db,
                auth,
                &SpecializedToolDispatch {
                    owner: "owner",
                    grant_id,
                    operation_id: op,
                    invocation_class: InvocationClass::SpecializedTool(ToolGrantTask::Embed),
                    agent,
                    tool_id: "relace.embed",
                    tool_revision: 1,
                    offering,
                    account_id: account,
                    credential_generation: 1,
                    entitlement_id: "ent-1",
                    descriptor: relace,
                    worst_case_usd_micros: Some(100),
                    narrower_cap_usd_micros: None,
                    explicit_block: false,
                    now_ms: 2_000,
                },
                &GOOD,
            )
            .await
        }
    };

    // 1. Disabled account is refused.
    db.execute_for_test(&format!(
        r#"UPDATE provider_account_registries SET revision=2, value='{{"revision":2,"accounts":[{{"id":"{account}","provider_id":"matrix-pi","label":"test","enabled":false,"portable_credentials":true}}],"defaults":{{}}}}' WHERE owner_user_id='owner'"#
    ))
    .await?;
    assert!(try_hold("op-disabled").await.is_err());

    // 2. Revoking account is refused.
    db.execute_for_test(&format!(
        r#"UPDATE provider_account_registries SET revision=3, value='{{"revision":3,"accounts":[{{"id":"{account}","provider_id":"matrix-pi","label":"test","enabled":true,"revoking":true,"portable_credentials":true}}],"defaults":{{}}}}' WHERE owner_user_id='owner'"#
    ))
    .await?;
    assert!(try_hold("op-revoking").await.is_err());

    // Restore healthy account.
    db.execute_for_test(&format!(
        r#"UPDATE provider_account_registries SET revision=4, value='{{"revision":4,"accounts":[{{"id":"{account}","provider_id":"matrix-pi","label":"test","enabled":true,"portable_credentials":true}}],"defaults":{{}}}}' WHERE owner_user_id='owner'"#
    ))
    .await?;

    // 3. Superseded Agent revision is refused.
    db.execute_for_test(&format!(
        "UPDATE agents SET current_revision = 2 WHERE owner_user_id = 'owner' AND id = '{}'",
        agent.id
    ))
    .await?;
    assert!(try_hold("op-revised-agent").await.is_err());

    // 4. Archived Agent is refused.
    db.execute_for_test(&format!(
        "UPDATE agents SET current_revision = 1, archived = 1 WHERE owner_user_id = 'owner' AND id = '{}'",
        agent.id
    ))
    .await?;
    assert!(try_hold("op-archived-agent").await.is_err());

    // Restore healthy Agent.
    db.execute_for_test(&format!(
        "UPDATE agents SET current_revision = 1, archived = 0 WHERE owner_user_id = 'owner' AND id = '{}'",
        agent.id
    ))
    .await?;

    // 5. Rotated vault credential (gen 2 while grant binds gen 1) is refused.
    proj.binding.generation = 2;
    proj.enroll(&auth, &relace, "relace-gen-2")?;
    let err = try_hold("op-rotated-cred").await.unwrap_err();
    assert!(
        err.to_string()
            .contains("rotated_or_mismatched_credential_generation")
    );
    Ok(())
}

#[tokio::test]
async fn openrouter_catalog_refresh_preserves_verified_and_invalidates_breaking_changes()
-> Result<()> {
    let d = descriptor::openrouter()?;
    let (_dir, db, _agent) =
        setup_store_with_agent("openrouter", "66666666-6666-4666-8666-666666666666").await?;
    let provider = d.register(&db, "owner", None, &GOOD).await?;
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
    let entry = OpenRouterCatalogEntry {
        remote_id: "anthropic/claude-opus-4.6".into(),
        context_window: 200_000,
        pricing_revision: 1,
        data_policy: "zdr".into(),
        zdr_supported: true,
        serving_hosts: vec!["anthropic".into()],
    };
    let first = ingest_openrouter_catalog(
        &db,
        "owner",
        &provider,
        &d,
        &registry,
        std::slice::from_ref(&entry),
    )
    .await?;
    assert_eq!(first[0].revision, 1);

    // Independently promote agentic -> Verified and tools -> Unsupported on rev 2.
    let mut card = db
        .supply_revision("owner", crate::store::supply::Facet::Offering, &first[0])
        .await?;
    if let Card::Offering { capabilities, .. } = &mut card {
        capabilities.insert("agentic".into(), Evidence::Verified);
        capabilities.insert("tools".into(), Evidence::Unsupported);
    }
    let promoted = db.append_supply("owner", Some(&first[0]), &card).await?;
    assert_eq!(promoted.revision, 2);

    // Re-ingesting identical remote catalog MUST be a no-op preserving Verified & Unsupported.
    let refreshed = ingest_openrouter_catalog(
        &db,
        "owner",
        &provider,
        &d,
        &registry,
        std::slice::from_ref(&entry),
    )
    .await?;
    assert_eq!(refreshed[0], promoted);
    let Card::Offering { capabilities, .. } = db
        .supply_revision(
            "owner",
            crate::store::supply::Facet::Offering,
            &refreshed[0],
        )
        .await?
    else {
        anyhow::bail!("expected offering");
    };
    assert_eq!(capabilities.get("agentic"), Some(&Evidence::Verified));
    assert_eq!(capabilities.get("tools"), Some(&Evidence::Unsupported));

    // Breaking change (protocol changes) invalidates Verified/Unsupported back to Discovered.
    let model_card = Card::Model {
        canonical_id: "claude-opus-4.6".into(),
        maker: "anthropic".into(),
        lineage: Lineage::Exact,
    };
    let breaking_offer = Card::Offering {
        provider: provider.clone(),
        model: Pin {
            id: "mdl_placeholder".into(),
            revision: 1,
        },
        remote_id: "anthropic/claude-opus-4.6".into(),
        endpoint: d.endpoint(None)?.to_string(),
        protocol: Protocol::OpenaiResponses, // breaking protocol change
        pricing_revision: 1,
        context_window: 200_000,
        data_policy: "zdr".into(),
        capabilities: BTreeMap::from([("agentic".into(), Evidence::Discovered)]),
        task: Task::Agentic,
        serving_hosts: vec!["anthropic".into()],
    };
    let invalidated = db
        .ingest_catalog_offerings("owner", &provider, &[(model_card.clone(), breaking_offer)])
        .await?;
    assert_eq!(invalidated[0].id, promoted.id);
    assert_eq!(invalidated[0].revision, 3);
    let Card::Offering { capabilities, .. } = db
        .supply_revision(
            "owner",
            crate::store::supply::Facet::Offering,
            &invalidated[0],
        )
        .await?
    else {
        anyhow::bail!("expected offering");
    };
    assert_eq!(capabilities.get("agentic"), Some(&Evidence::Discovered));
    assert!(!capabilities.contains_key("tools"));

    // Promote rev 3 -> rev 4 Verified, then breaking endpoint change invalidates it on rev 5.
    let mut card3 = db
        .supply_revision(
            "owner",
            crate::store::supply::Facet::Offering,
            &invalidated[0],
        )
        .await?;
    if let Card::Offering { capabilities, .. } = &mut card3 {
        capabilities.insert("agentic".into(), Evidence::Verified);
    }
    let rev4 = db
        .append_supply("owner", Some(&invalidated[0]), &card3)
        .await?;
    let breaking_ep_offer = Card::Offering {
        provider: provider.clone(),
        model: Pin {
            id: "mdl_placeholder".into(),
            revision: 1,
        },
        remote_id: "anthropic/claude-opus-4.6".into(),
        endpoint: "https://openrouter.ai/api/v2/chat/completions".into(), // breaking endpoint change
        protocol: Protocol::OpenaiResponses,
        pricing_revision: 1,
        context_window: 200_000,
        data_policy: "zdr".into(),
        capabilities: BTreeMap::from([("agentic".into(), Evidence::Discovered)]),
        task: Task::Agentic,
        serving_hosts: vec!["anthropic".into()],
    };
    let ep_invalidated = db
        .ingest_catalog_offerings("owner", &provider, &[(model_card, breaking_ep_offer)])
        .await?;
    assert_eq!(ep_invalidated[0].revision, rev4.revision + 1);
    let Card::Offering { capabilities, .. } = db
        .supply_revision(
            "owner",
            crate::store::supply::Facet::Offering,
            &ep_invalidated[0],
        )
        .await?
    else {
        anyhow::bail!("expected offering");
    };
    assert_eq!(capabilities.get("agentic"), Some(&Evidence::Discovered));
    Ok(())
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL test fixture"]
async fn postgres_p9b_concurrent_catalog_ingest_and_custom_endpoint_tx() -> Result<()> {
    let url = std::env::vars()
        .find_map(|(k, v)| k.ends_with("_TEST_POSTGRES_URL").then_some(v))
        .expect("isolated PostgreSQL gate required");
    let dir = tempfile::tempdir()?;
    let db = std::sync::Arc::new(Store::connect(&url, dir.path().join("artifacts")).await?);
    db.migrate().await?;

    let d = std::sync::Arc::new(descriptor::openrouter()?);
    let provider = d.register(&db, "owner", None, &GOOD).await?;
    let registry = std::sync::Arc::new(LineageRegistry::new(1)?);
    let entries: std::sync::Arc<Vec<OpenRouterCatalogEntry>> = std::sync::Arc::new(
        (0..40)
            .map(|i| OpenRouterCatalogEntry {
                remote_id: format!("seller-{i}/model-{i}"),
                context_window: 65_536,
                pricing_revision: 1,
                data_policy: "standard".into(),
                zdr_supported: false,
                serving_hosts: vec!["fireworks".into()],
            })
            .collect(),
    );
    let mut handles = Vec::new();
    for _ in 0..4 {
        let db = db.clone();
        let provider = provider.clone();
        let d = d.clone();
        let registry = registry.clone();
        let entries = entries.clone();
        handles.push(tokio::spawn(async move {
            ingest_openrouter_catalog(&db, "owner", &provider, &d, &registry, &entries).await
        }));
    }
    let mut first_pins: Option<Vec<Pin>> = None;
    for handle in handles {
        let pins = handle.await??;
        assert_eq!(pins.len(), 40);
        if let Some(expected) = &first_pins {
            assert_eq!(&pins, expected);
        } else {
            first_pins = Some(pins);
        }
    }
    let page = db
        .page_offerings("owner", Some(&provider.id), Some(Task::Agentic), "", 100)
        .await?;
    assert_eq!(page.len(), 40);

    // Verify single-tx custom_endpoints + providers insert and idempotent replay on PostgreSQL.
    let auth = ProviderAuthService::open(dir.path())?;
    let spec = CustomEndpointSpec {
        provider_key: "pg-custom".into(),
        revision: 1,
        label: "PG Custom".into(),
        base_url: "https://pg.example.org/v1/chat/completions".into(),
        protocol: descriptor::Protocol::OpenaiChat,
        auth: Auth::Bearer,
        models: vec!["pg-m1".into()],
    };
    let reg = CustomEndpointRegistration {
        owner: "owner",
        account_id: "77777777-7777-4777-8777-777777777777",
        expected_revision: 0,
        provider_head: None,
        credential_generation: 1,
        owner_confirmed_origin_change: false,
        api_token: "pg-opaque-1",
        now_ms: 1_000,
    };
    let r1 = register_custom_endpoint(&db, &auth, &spec, &reg, &GOOD).await?;
    let r1_replay = register_custom_endpoint(&db, &auth, &spec, &reg, &GOOD).await?;
    assert_eq!(r1_replay.record, r1.record);
    assert_eq!(r1_replay.provider_pin, r1.provider_pin);

    // Verify PostgreSQL paths for custom account provisioning, offering-embedded pin, and SQL passive spend rollup.
    let ensured = db
        .ensure_custom_endpoint_account("owner", "pg-custom-2", "PG Custom 2", None)
        .await?;
    assert_eq!(
        db.account_entitlement_id("owner", &ensured.account_id)
            .await?,
        Some(ensured.entitlement_id.clone())
    );
    let pin_target = page[0].0.clone();
    let pin_card = page[0].1.clone();
    let shp = ServingHostPin {
        pinned_hosts: vec!["fireworks".into()],
        allow_fallbacks: false,
        require_zdr: false,
        data_collection_deny: true,
    };
    let pinned_rev = db
        .append_offering_with_pin("owner", Some(&pin_target), &pin_card, Some(&shp))
        .await?;
    let (_, loaded_pin) = db
        .supply_offering_revision_with_pin("owner", &pinned_rev)
        .await?;
    assert_eq!(loaded_pin, Some(shp));

    for i in 0..3_i64 {
        db.append_passive_spend(
            "owner",
            &PassiveSpendRecord {
                receipt_id: format!("pg-rcpt-{i}"),
                contribution_key: "turn:1".into(),
                account_id: ensured.account_id.clone(),
                entitlement_id: Some(ensured.entitlement_id.clone()),
                provider_key: Some("pg-custom-2".into()),
                offering_id: None,
                offering_revision: None,
                model_id: None,
                runtime: Some("pi".into()),
                agent_id: None,
                pricing_revision: Some(1),
                downstream_host: Some("fireworks".into()),
                cost_provenance: CostProvenance::Reported,
                cost_usd_micros: Some(1_000),
                billing_mode: BillingMode::ApiUsd,
                charge_kind: ChargeKind::Turn,
                input_tokens: Some(10),
                output_tokens: Some(5),
                recorded_at_ms: 5_000 + i,
            },
        )
        .await?;
    }
    let agg = db.aggregate_passive_spend("owner").await?;
    assert_eq!(agg.total_rows, 3);
    assert!(!agg.truncated);
    assert_eq!(agg.buckets.len(), 1);
    assert_eq!(agg.buckets[0].row_count, 3);
    assert_eq!(agg.buckets[0].total_cost_usd_micros, Some(3_000));
    Ok(())
}

#[tokio::test]
async fn persisted_offering_serving_host_pin_enforced_by_prepare_launch_and_route_even_when_caller_omits_it()
-> Result<()> {
    let d = descriptor::openrouter()?;
    let account = "33333333-3333-4333-8333-333333333334";
    let (dir, db, agent) = setup_store_with_agent("openrouter", account).await?;
    let auth = ProviderAuthService::open(dir.path())?;
    let catalog = test_pi_catalog_for(d.key())?;

    let provider = d.register(&db, "owner", None, &GOOD).await?;
    let remote_id = "x-ai/grok-4-pinned";
    let mut registry = LineageRegistry::new(1)?;
    registry.register(
        "openrouter",
        remote_id,
        LineageRecord {
            canonical_id: "grok-4".into(),
            maker: "xai".into(),
            family: ModelFamily::Grok,
            precision: Lineage::Exact,
        },
    )?;
    let ingested = ingest_openrouter_catalog(
        &db,
        "owner",
        &provider,
        &d,
        &registry,
        &[OpenRouterCatalogEntry {
            remote_id: remote_id.into(),
            context_window: 131_072,
            pricing_revision: 2,
            data_policy: "zdr".into(),
            zdr_supported: true,
            serving_hosts: vec!["fireworks".into(), "together".into()],
        }],
    )
    .await?;
    let mut card = db
        .supply_revision("owner", crate::store::supply::Facet::Offering, &ingested[0])
        .await?;
    if let Card::Offering { capabilities, .. } = &mut card {
        capabilities.insert("agentic".into(), Evidence::Verified);
    }
    let persisted_pin = ServingHostPin {
        pinned_hosts: vec!["fireworks".into()],
        allow_fallbacks: false,
        require_zdr: true,
        data_collection_deny: true,
    };
    let pinned_offering = db
        .append_offering_with_pin("owner", Some(&ingested[0]), &card, Some(&persisted_pin))
        .await?;
    let choice = Choice {
        offering_id: pinned_offering.id.clone(),
        offering_revision: pinned_offering.revision,
    };
    db.bind_shortlist("owner", &agent, &choice, std::slice::from_ref(&choice))
        .await?;

    let projection = Projection {
        binding: Binding {
            supply_v1: supply(d.key(), "pi", "ordinary-api-key-v1"),
            backend: "pi.openai_chat".into(),
            owner: "owner".into(),
            account: account.into(),
            custody: "portable".into(),
            generation: 1,
        },
        descriptor_digest: d.digest().into(),
        account_id: None,
    };
    projection.enroll(&auth, &d, "or-pinned-secret")?;

    // Plain Admission::sign() refuses offerings that have a persisted serving_host_pin.
    assert!(
        Admission {
            catalog: &catalog,
            initiator: Initiator::Person,
            owner: "owner",
            agent: &agent,
            selection: Selector::Default,
            projection: &projection,
            descriptor: &d,
            operation_id: "op-sign-bypass-refused",
            machine_key: "m-1",
            input: "hello",
        }
        .sign(&db, &auth)
        .await
        .is_err()
    );

    // Caller passing serving_host_pin = None still gets the persisted pin enforced!
    let signed = Admission {
        catalog: &catalog,
        initiator: Initiator::Person,
        owner: "owner",
        agent: &agent,
        selection: Selector::Default,
        projection: &projection,
        descriptor: &d,
        operation_id: "op-persisted-pin-auto",
        machine_key: "m-1",
        input: "hello",
    }
    .sign_pinned(&db, &auth, None)
    .await?;
    assert_eq!(signed.launch.serving_host_pin, Some(persisted_pin.clone()));
    let body = signed.launch.inference(&d, "hello").body()?;
    assert_eq!(body["provider"]["only"], serde_json::json!(["fireworks"]));
    assert_eq!(body["provider"]["zdr"], serde_json::json!(true));
    assert_eq!(
        body["provider"]["allow_fallbacks"],
        serde_json::json!(false)
    );

    // Caller passing a conflicting/weaker pin fails closed.
    let weaker_pin = ServingHostPin {
        pinned_hosts: vec!["together".into()],
        allow_fallbacks: false,
        require_zdr: false,
        data_collection_deny: false,
    };
    let conflict = Admission {
        catalog: &catalog,
        initiator: Initiator::Person,
        owner: "owner",
        agent: &agent,
        selection: Selector::Default,
        projection: &projection,
        descriptor: &d,
        operation_id: "op-persisted-pin-conflict",
        machine_key: "m-1",
        input: "hello",
    }
    .sign_pinned(&db, &auth, Some(weaker_pin.clone()))
    .await;
    assert!(conflict.is_err());

    // Route evaluation (`reauthorize_candidate`) enforces persisted pin and refuses mismatch.
    let ctx = RouteEvaluationContext {
        owner: "owner",
        route_id: "rt-1",
        route_revision: 1,
        now_ms: 1_000,
        primary_billing: BillingClass::PaidApi,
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
    };
    let supply_v1 = supply(d.key(), "pi", "ordinary-api-key-v1");
    let ok_decision = evaluate_route_with_fallback(
        &db,
        &ctx,
        &GOOD,
        &[RouteCandidate {
            agent: agent.clone(),
            offering: pinned_offering.clone(),
            descriptor: &d,
            descriptor_account_id: None,
            supply_v1: supply_v1.clone(),
            host_proof: None,
            billing: BillingClass::PaidApi,
            permitted: true,
            agent_initiated_allowed: true,
            quota_available: true,
            estimated_cost_usd_micros: 100,
            spend_cap_usd_micros: Some(1_000),
            prior_attempt: CandidateAttemptState::Untried,
            serving_host_pin: None,
        }],
    )
    .await?;
    assert!(ok_decision.selected.is_some());

    let bad_decision = evaluate_route_with_fallback(
        &db,
        &ctx,
        &GOOD,
        &[RouteCandidate {
            agent,
            offering: pinned_offering,
            descriptor: &d,
            descriptor_account_id: None,
            supply_v1,
            host_proof: None,
            billing: BillingClass::PaidApi,
            permitted: true,
            agent_initiated_allowed: true,
            quota_available: true,
            estimated_cost_usd_micros: 100,
            spend_cap_usd_micros: Some(1_000),
            prior_attempt: CandidateAttemptState::Untried,
            serving_host_pin: Some(&weaker_pin),
        }],
    )
    .await?;
    assert!(bad_decision.selected.is_none());
    assert!(
        bad_decision.refusals[0]
            .reason
            .contains("serving_host_pin_mismatch")
    );
    Ok(())
}

#[tokio::test]
async fn custom_endpoint_provisioned_account_and_offerings_pass_admission_and_revoke_via_registry()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::connect("sqlite::memory:", dir.path().join("artifacts")).await?;
    db.migrate().await?;
    let auth = ProviderAuthService::open(dir.path())?;

    let ensured = db
        .ensure_custom_endpoint_account("owner", "custom-lab", "Custom Lab", None)
        .await?;
    assert!(ensured.created);
    assert!(ensured.entitlement_id.starts_with("ent-"));
    assert_eq!(
        db.account_entitlement_id("owner", &ensured.account_id)
            .await?,
        Some(ensured.entitlement_id.clone())
    );

    let spec = CustomEndpointSpec {
        provider_key: "custom-lab".into(),
        revision: 1,
        label: "Custom Lab".into(),
        base_url: "https://lab.example.org/v1/chat/completions".into(),
        protocol: descriptor::Protocol::OpenaiChat,
        auth: Auth::Bearer,
        models: vec!["lab-model-1".into()],
    };
    let reg = CustomEndpointRegistration {
        owner: "owner",
        account_id: &ensured.account_id,
        expected_revision: 0,
        provider_head: None,
        credential_generation: 1,
        owner_confirmed_origin_change: false,
        api_token: "custom-lab-secret-token",
        now_ms: 1_000,
    };
    let registered = register_custom_endpoint(&db, &auth, &spec, &reg, &GOOD).await?;
    let endpoint_url = registered.verified.endpoint(None)?.to_string();
    let offer_pins = db
        .ingest_catalog_offerings(
            "owner",
            &registered.provider_pin,
            &[(
                Card::Model {
                    canonical_id: "lab-model-1".into(),
                    maker: "custom-lab".into(),
                    lineage: Lineage::Exact,
                },
                Card::Offering {
                    provider: registered.provider_pin.clone(),
                    model: Pin {
                        id: "mdl-placeholder".into(),
                        revision: 1,
                    },
                    remote_id: "lab-model-1".into(),
                    endpoint: endpoint_url,
                    protocol: Protocol::OpenaiChat,
                    pricing_revision: 1,
                    context_window: 128_000,
                    data_policy: "custom".into(),
                    capabilities: [("agentic".into(), Evidence::Verified)].into(),
                    task: Task::Agentic,
                    serving_hosts: Vec::new(),
                },
            )],
        )
        .await?;
    assert_eq!(offer_pins.len(), 1);

    let def = serde_json::from_value(serde_json::json!({
        "runtime": "pi",
        "backend_id": "pi.openai_chat",
        "account_id": ensured.account_id,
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
    let agent_id = db
        .create_agent("owner", "Custom Lab Agent", &def, None)
        .await?;
    let agent = Pin {
        id: agent_id,
        revision: 1,
    };
    let choice = Choice {
        offering_id: offer_pins[0].id.clone(),
        offering_revision: offer_pins[0].revision,
    };
    db.bind_shortlist("owner", &agent, &choice, std::slice::from_ref(&choice))
        .await?;

    let catalog = test_pi_catalog_for("custom-lab")?;
    let signed = Admission {
        catalog: &catalog,
        initiator: Initiator::Person,
        owner: "owner",
        agent: &agent,
        selection: Selector::Default,
        projection: &registered.projection,
        descriptor: &registered.verified,
        operation_id: "op-custom-lab-admit",
        machine_key: "m-1",
        input: "hello",
    }
    .sign(&db, &auth)
    .await?;
    assert_eq!(signed.launch.remote_id, "lab-model-1");

    // Revoking / disabling the Account via registry immediately fails Admission.
    let current_reg = db.provider_accounts("owner").await?;
    let parsed_id: crate::provider_account::ProviderAccountId =
        serde_json::from_value(serde_json::Value::String(ensured.account_id.clone()))?;
    db.mutate_provider_accounts(
        "owner",
        "op-disable-custom-lab",
        &crate::store::provider_accounts::Mutation {
            expected_revision: current_reg.revision,
            change: crate::store::provider_accounts::Change::SetEnabled {
                id: parsed_id,
                enabled: false,
            },
        },
    )
    .await?;
    let denied = Admission {
        catalog: &catalog,
        initiator: Initiator::Person,
        owner: "owner",
        agent: &agent,
        selection: Selector::Default,
        projection: &registered.projection,
        descriptor: &registered.verified,
        operation_id: "op-custom-lab-denied",
        machine_key: "m-1",
        input: "hello",
    }
    .sign(&db, &auth)
    .await;
    assert!(denied.is_err());
    Ok(())
}

#[tokio::test]
async fn new_launch_refuses_stale_unpinned_offering_after_serving_host_pin_saved() -> Result<()> {
    let d = descriptor::openrouter()?;
    let account = "33333333-3333-4333-8333-333333333335";
    let (dir, db, agent) = setup_store_with_agent("openrouter", account).await?;
    let auth = ProviderAuthService::open(dir.path())?;
    let catalog = test_pi_catalog_for(d.key())?;

    let provider = d.register(&db, "owner", None, &GOOD).await?;
    let remote_id = "x-ai/grok-4-stale-pin";
    let mut registry = LineageRegistry::new(1)?;
    registry.register(
        "openrouter",
        remote_id,
        LineageRecord {
            canonical_id: "grok-4".into(),
            maker: "xai".into(),
            family: ModelFamily::Grok,
            precision: Lineage::Exact,
        },
    )?;
    let ingested = ingest_openrouter_catalog(
        &db,
        "owner",
        &provider,
        &d,
        &registry,
        &[OpenRouterCatalogEntry {
            remote_id: remote_id.into(),
            context_window: 131_072,
            pricing_revision: 2,
            data_policy: "zdr".into(),
            zdr_supported: true,
            serving_hosts: vec!["fireworks".into(), "together".into()],
        }],
    )
    .await?;
    let mut card = db
        .supply_revision("owner", crate::store::supply::Facet::Offering, &ingested[0])
        .await?;
    if let Card::Offering { capabilities, .. } = &mut card {
        capabilities.insert("agentic".into(), Evidence::Verified);
    }
    // 1. Bind shortlist FIRST to unpinned rev 2.
    let unpinned_rev = db.append_supply("owner", Some(&ingested[0]), &card).await?;
    let stale_choice = Choice {
        offering_id: unpinned_rev.id.clone(),
        offering_revision: unpinned_rev.revision,
    };
    db.bind_shortlist(
        "owner",
        &agent,
        &stale_choice,
        std::slice::from_ref(&stale_choice),
    )
    .await?;

    // 2. Owner saves a Serving Host / ZDR pin SECOND -> appends rev 3 with serving_host_pin.
    let saved_pin = ServingHostPin {
        pinned_hosts: vec!["fireworks".into()],
        allow_fallbacks: false,
        require_zdr: true,
        data_collection_deny: true,
    };
    let _pinned_head = db
        .append_offering_with_pin("owner", Some(&unpinned_rev), &card, Some(&saved_pin))
        .await?;

    let projection = Projection {
        binding: Binding {
            supply_v1: supply(d.key(), "pi", "ordinary-api-key-v1"),
            backend: "pi.openai_chat".into(),
            owner: "owner".into(),
            account: account.into(),
            custody: "portable".into(),
            generation: 1,
        },
        descriptor_digest: d.digest().into(),
        account_id: None,
    };
    projection.enroll(&auth, &d, "or-stale-secret")?;

    // 3. New launch against stale unpinned rev 2 MUST be refused with stale_offering_serving_host_pin.
    let launch_err = Admission {
        catalog: &catalog,
        initiator: Initiator::Person,
        owner: "owner",
        agent: &agent,
        selection: Selector::Default,
        projection: &projection,
        descriptor: &d,
        operation_id: "op-stale-unpinned-launch",
        machine_key: "m-1",
        input: "hello",
    }
    .sign_pinned(&db, &auth, None)
    .await
    .err()
    .expect("stale unpinned offering must be refused on new launch");
    assert!(
        launch_err
            .to_string()
            .contains("stale_offering_serving_host_pin"),
        "unexpected error: {launch_err}"
    );

    // 4. Route evaluation against stale unpinned rev 2 MUST also refuse.
    let ctx = RouteEvaluationContext {
        owner: "owner",
        route_id: "rt-stale",
        route_revision: 1,
        now_ms: 1_000,
        primary_billing: BillingClass::PaidApi,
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
    };
    let decision = evaluate_route_with_fallback(
        &db,
        &ctx,
        &GOOD,
        &[RouteCandidate {
            agent,
            offering: unpinned_rev,
            descriptor: &d,
            descriptor_account_id: None,
            supply_v1: supply(d.key(), "pi", "ordinary-api-key-v1"),
            host_proof: None,
            billing: BillingClass::PaidApi,
            permitted: true,
            agent_initiated_allowed: true,
            quota_available: true,
            estimated_cost_usd_micros: 100,
            spend_cap_usd_micros: Some(1_000),
            prior_attempt: CandidateAttemptState::Untried,
            serving_host_pin: None,
        }],
    )
    .await?;
    assert!(decision.selected.is_none());
    assert!(
        decision.refusals[0]
            .reason
            .contains("stale_offering_serving_host_pin"),
        "unexpected refusal: {:?}",
        decision.refusals
    );
    Ok(())
}
