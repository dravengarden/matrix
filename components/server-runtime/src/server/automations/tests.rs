//! Runtime security, HTTP route classification, step-up approval ceremony,
//! quota billing-provider admission, WS exact-owner isolation, Hub prompt/token
//! fencing, and Push v2 generation/capability tests for Cowboy Automations.

use std::collections::HashSet;

use axum::http::{Method, StatusCode};
use cowboy_provider_sdk::AutomationRuntimeProfile;
use matrix_server_auth::server::{RouteAuth, classify_route, principal_can_see_session_meta};
use serde_json::json;

use super::super::{AuthenticatedProductRequest, client_ws, principal_owned_sync_state};
use super::auth::{
    build_intent_url, hash_token, mint_challenge_token, require_interactive_browser,
    require_stepped_up_browser,
};
use super::engine::{
    QuotaGate, bounded_defer_backoff_ms, canonical_billing_provider,
    evaluate_quota_from_observation,
};
use crate::admin::AdminRole;
use crate::automations::spec::StaleQuotaPolicy;
use crate::core::{AutomationDispatchToken, Hub, Outbound, SessionOrigin, SessionRegistration};
use crate::execution_environment::{
    AUTOMATION_RUN_BINDING_PHASE, AutomationRunV1, ExecutionBinding,
};
use crate::product_auth::ProductPrincipal;
use crate::prompt_origin::RequestCaller;
use crate::store::Store;
use crate::store::automations::{
    AdmissionLimits, AdmitManualRunInput, AdmitRunOutcome, ChallengeAction, ChallengeKind,
    ConsumeChallengeInput, CreateChallengeInput, MarkSeenOutcome, RunState, SettleRunInput,
    StageRevisionInput, StateDisposition,
};
use crate::store::task_notifications::StoredSubscription;

fn make_cookie_session(
    session_id: &str,
    user_id: &str,
    principal_class: &str,
    passkey_verified_at_ms: Option<i64>,
    primary_authenticated_at_ms: i64,
) -> crate::store::ProductUserSession {
    crate::store::ProductUserSession {
        token_hash: "tok-hash".into(),
        session_id: session_id.into(),
        user_id: user_id.into(),
        client_kind: "web".into(),
        principal_class: principal_class.into(),
        created_at_ms: primary_authenticated_at_ms,
        expires_at_ms: i64::MAX,
        last_seen_at_ms: primary_authenticated_at_ms,
        user_agent: None,
        passkey_verified_at_ms,
        primary_authenticated_at_ms,
        primary_auth_method: Some("passkey".into()),
        revoked_at_ms: None,
        revoke_reason: None,
        auth_provider_id: None,
        auth_issuer: None,
        auth_subject: None,
        auth_sid: None,
        id_token_ciphertext: None,
    }
}

#[test]
fn automation_routes_classify_accurately_for_read_and_operator_mutations() {
    // Read routes classify as Product (Viewer+ authenticated users).
    for path in [
        "/api/automations",
        "/api/automations/triage",
        "/api/automations/auto_1",
        "/api/automations/auto_1/runs",
        "/api/automations/auto_1/runs/arun_1",
        "/api/automations/auto_1/intents/aint_1",
    ] {
        assert_eq!(
            classify_route(&Method::GET, path),
            RouteAuth::Product,
            "GET {path} must classify as RouteAuth::Product"
        );
    }

    // Mutating routes classify as ProductOperator (rejects Viewer at HTTP middleware).
    for (method, path) in [
        (Method::POST, "/api/automations/auto_1/stage"),
        (Method::POST, "/api/automations/auto_1/intents"),
        (Method::POST, "/api/automations/auto_1/challenges"),
        (Method::POST, "/api/automations/auto_1/approve"),
        (Method::POST, "/api/automations/auto_1/reject"),
        (Method::POST, "/api/automations/auto_1/pause"),
        (Method::POST, "/api/automations/auto_1/resume"),
        (Method::POST, "/api/automations/auto_1/archive"),
        (Method::POST, "/api/automations/auto_1/run-now"),
        (Method::POST, "/api/automations/auto_1/runs/arun_1/seen"),
        (Method::POST, "/api/automations/auto_1/runs/arun_1/continue"),
        (Method::PUT, "/api/automations/push-preferences"),
    ] {
        assert_eq!(
            classify_route(&method, path),
            RouteAuth::ProductOperator,
            "{method} {path} must classify as RouteAuth::ProductOperator"
        );
    }

    // Unknown automation subpaths fail closed as AdminOperator (default deny).
    assert_eq!(
        classify_route(&Method::POST, "/api/automations/auto_1/unknown-verb"),
        RouteAuth::AdminOperator
    );
}

#[test]
fn browser_step_up_boundary_rejects_cli_stale_sessions_agents_and_viewers() {
    let now = 1_700_000_000_000_i64;
    let fresh_ts = now - 30_000;
    let stale_ts = now - 60 * 60 * 1_000; // 1 hour ago -> past recent step-up window

    let owner = ProductPrincipal {
        user_id: "u-1".into(),
        username: "draven".into(),
        role: AdminRole::Owner,
    };

    // CLI Bearer token (no cookie session) -> 403 browser_approval_required.
    let cli_auth = AuthenticatedProductRequest {
        principal: owner.clone(),
        caller: RequestCaller::Person,
        cookie_session: None,
        device_identity: None,
        permissions: None,
    };
    assert_eq!(
        require_interactive_browser(&cli_auth),
        Err((StatusCode::FORBIDDEN, "browser_approval_required"))
    );
    assert_eq!(
        require_stepped_up_browser(&cli_auth, now),
        Err((StatusCode::FORBIDDEN, "browser_approval_required"))
    );

    // Automation caller -> 403 browser_approval_required.
    let fresh_cookie = make_cookie_session("cs-fresh", "u-1", "owner", Some(fresh_ts), fresh_ts);
    let agent_auth = AuthenticatedProductRequest {
        principal: owner.clone(),
        caller: RequestCaller::Automation,
        cookie_session: Some(fresh_cookie.clone()),
        device_identity: None,
        permissions: None,
    };
    assert_eq!(
        require_interactive_browser(&agent_auth),
        Err((StatusCode::FORBIDDEN, "browser_approval_required"))
    );

    // Viewer browser session -> 403 permission_denied.
    let viewer_browser = AuthenticatedProductRequest {
        principal: ProductPrincipal {
            user_id: "u-2".into(),
            username: "viewer".into(),
            role: AdminRole::Viewer,
        },
        caller: RequestCaller::Person,
        cookie_session: Some(fresh_cookie.clone()),
        device_identity: None,
        permissions: None,
    };
    assert_eq!(
        require_interactive_browser(&viewer_browser),
        Err((StatusCode::FORBIDDEN, "permission_denied"))
    );

    // Stale step-up browser session -> interactive ok (can inspect intent), step-up -> 428!
    let stale_cookie = make_cookie_session("cs-stale", "u-1", "owner", Some(stale_ts), stale_ts);
    let stale_browser = AuthenticatedProductRequest {
        principal: owner.clone(),
        caller: RequestCaller::Person,
        cookie_session: Some(stale_cookie),
        device_identity: None,
        permissions: None,
    };
    assert_eq!(require_interactive_browser(&stale_browser), Ok("cs-stale"));
    assert_eq!(
        require_stepped_up_browser(&stale_browser, now),
        Err((StatusCode::PRECONDITION_REQUIRED, "step_up_required"))
    );

    // Fresh stepped-up browser session -> Ok("cs-fresh").
    let fresh_browser = AuthenticatedProductRequest {
        principal: owner,
        caller: RequestCaller::Person,
        cookie_session: Some(fresh_cookie),
        device_identity: None,
        permissions: None,
    };
    assert_eq!(
        require_stepped_up_browser(&fresh_browser, now),
        Ok("cs-fresh")
    );
}

#[test]
fn intent_url_contains_no_confirmation_secrets_and_challenge_tokens_are_unique() {
    let (tok1, hash1) = mint_challenge_token().unwrap();
    let (tok2, hash2) = mint_challenge_token().unwrap();
    assert_eq!(tok1.len(), 64);
    assert_ne!(tok1, tok2);
    assert_eq!(hash1, hash_token(&tok1));
    assert_ne!(hash1, hash2);

    let url = build_intent_url(
        &["https://cowboy.example/".to_owned()],
        "auto_1",
        "aint_opaque",
    );
    assert_eq!(
        url,
        "https://cowboy.example/?automation=auto_1&approval_intent=aint_opaque"
    );
    assert!(!url.contains("token="));
    assert!(!url.contains(&tok1));
}

#[test]
fn quota_billing_provider_mapping_and_active_blocking_window_precedence() {
    assert_eq!(canonical_billing_provider("codex"), "openai");
    assert_eq!(canonical_billing_provider("claude-code"), "anthropic");

    let now = 1_700_000_000_000_i64;
    let now_sec = now / 1_000;
    let fresh_obs = now - 60_000;
    let stale_obs = now - 30 * 60_000;

    // Fresh blocking window without resetsAt beats on_stale = Allow.
    let fresh_blocking = json!({
        "rateLimits": {
            "primary": { "usedPercent": 35.0, "windowDurationMins": 300 },
            "secondary": { "usedPercent": 88.5, "windowDurationMins": 10080 }
        }
    });
    assert_eq!(
        evaluate_quota_from_observation(
            Some(80),
            StaleQuotaPolicy::Allow,
            Some(&fresh_blocking),
            Some(fresh_obs),
            false,
            now
        ),
        QuotaGate::Defer {
            reason: "quota_threshold_exceeded"
        }
    );

    // Still-current blocking window (resetsAt in the future, Unix seconds) beats
    // BOTH stale observation age AND marked_stale = true (failed refresh)!
    let future_reset_blocking = json!({
        "rateLimits": {
            "primary": { "usedPercent": 96.0, "resetsAt": now_sec + 3600 }
        }
    });
    assert_eq!(
        evaluate_quota_from_observation(
            Some(80),
            StaleQuotaPolicy::Allow,
            Some(&future_reset_blocking),
            Some(stale_obs),
            true,
            now
        ),
        QuotaGate::Defer {
            reason: "quota_threshold_exceeded"
        }
    );

    // Already-reset window (resetsAt in the past) is no longer blocking -> falls through to on_stale.
    let expired_reset_blocking = json!({
        "rateLimits": {
            "primary": { "usedPercent": 96.0, "resetsAt": now_sec - 60 }
        }
    });
    assert_eq!(
        evaluate_quota_from_observation(
            Some(80),
            StaleQuotaPolicy::Allow,
            Some(&expired_reset_blocking),
            Some(stale_obs),
            false,
            now
        ),
        QuotaGate::Allow
    );

    // Fresh healthy window allows immediately.
    let healthy_usage = json!({
        "windows": [
            { "name": "5h", "used_percent": 40.0 },
            { "name": "7d", "used_percent": 65.0 }
        ]
    });
    assert_eq!(
        evaluate_quota_from_observation(
            Some(80),
            StaleQuotaPolicy::Fail,
            Some(&healthy_usage),
            Some(fresh_obs),
            false,
            now
        ),
        QuotaGate::Allow
    );

    // Stale healthy observation honors on_stale = Defer / Fail.
    assert_eq!(
        evaluate_quota_from_observation(
            Some(80),
            StaleQuotaPolicy::Defer,
            Some(&healthy_usage),
            Some(stale_obs),
            false,
            now
        ),
        QuotaGate::Defer {
            reason: "quota_observation_stale"
        }
    );
    assert_eq!(
        evaluate_quota_from_observation(Some(80), StaleQuotaPolicy::Fail, None, None, true, now),
        QuotaGate::Fail {
            code: "quota_observation_stale"
        }
    );

    // Bounded exponential backoff: 60s -> 120s -> 240s -> 480s -> 900s (cap).
    assert_eq!(bounded_defer_backoff_ms(0), 60_000);
    assert_eq!(bounded_defer_backoff_ms(1), 120_000);
    assert_eq!(bounded_defer_backoff_ms(2), 240_000);
    assert_eq!(bounded_defer_backoff_ms(3), 480_000);
    assert_eq!(bounded_defer_backoff_ms(4), 900_000);
    assert_eq!(bounded_defer_backoff_ms(99), 900_000);
}

#[test]
fn automation_run_sessions_and_seen_patches_are_strictly_owner_scoped() {
    assert!(principal_owned_sync_state("automation_run_seen"));
    let hub = Hub::new();

    let binding = AutomationRunV1 {
        schema: 1,
        phase: AUTOMATION_RUN_BINDING_PHASE.to_owned(),
        automation_id: "auto_1".to_owned(),
        run_id: "arun_1".to_owned(),
        revision_id: "arev_1".to_owned(),
        session_id: "asess_iso".to_owned(),
        execution_machine_id: "hawk".to_owned(),
        runtime_machine_id: "hawk".to_owned(),
        workspace_id: None,
        workspace_incarnation_id: "winc_1".to_owned(),
        cwd: "/srv/workspace".to_owned(),
        profile: AutomationRuntimeProfile::ReadOnlyV1,
        provider_generation_digest:
            "sha256:1111111111111111111111111111111111111111111111111111111111111111".to_owned(),
        target_executor_digest:
            "sha256:2222222222222222222222222222222222222222222222222222222222222222".to_owned(),
    };
    hub.create_session(SessionRegistration {
        id: "asess_iso".to_owned(),
        provider: "codex".to_owned(),
        provider_version: "1.0.0".to_owned(),
        provider_generation_digest: binding.provider_generation_digest.clone(),
        provider_account_id: Default::default(),
        provider_auth_generation: None,
        provider_behavior: None,
        machine_id: "hawk".to_owned(),
        workspace_id: None,
        workspace_name: None,
        workspace_source_path: None,
        execution_binding: Some(ExecutionBinding::from_record(
            serde_json::to_value(binding).unwrap(),
        )),
        cwd: "/srv/workspace".to_owned(),
        title: "[Auto] private".to_owned(),
        origin: SessionOrigin::Api,
        system: false,
        owner_user_id: Some("u-owner".to_owned()),
        owner_username: Some("draven".to_owned()),
    });

    let meta = hub.session_info("asess_iso").expect("session exists").meta;
    let owner = ProductPrincipal {
        user_id: "u-owner".into(),
        username: "draven".into(),
        role: AdminRole::Owner,
    };
    let other_owner = ProductPrincipal {
        user_id: "u-other-owner".into(),
        username: "other-owner".into(),
        role: AdminRole::Owner,
    };

    // F25: Even another AdminRole::Owner cannot view another user's automation_run session!
    assert!(principal_can_see_session_meta(&owner, &meta));
    assert!(!principal_can_see_session_meta(&other_owner, &meta));

    // WS SessionUpdated frame for an automation_run is dropped for other owners
    // AND excluded from shared fanout.
    let session_update = Outbound::SessionUpdated {
        session: Box::new(meta),
    };
    assert!(!client_ws::fanout_sends_shared_frame(
        &other_owner,
        &session_update
    ));
    assert!(
        client_ws::project_outbound(&hub, &other_owner, &HashSet::new(), session_update.clone())
            .is_none(),
        "other AdminRole::Owner must not receive automation_run SessionUpdated"
    );

    // automation_run_seen sync patch is strictly owner-scoped.
    let mut rx = hub.subscribe();
    hub.announce_automation_run_seen("u-owner", "auto_1", "arun_1", 1_700_000_999_000);
    let frame = rx.try_recv().expect("sync patch broadcast");
    let outbound = frame.outbound().clone();
    assert!(!client_ws::fanout_sends_shared_frame(&owner, &outbound));
    let delivered = client_ws::project_outbound(&hub, &owner, &HashSet::new(), outbound.clone())
        .expect("owner receives automation_run_seen");
    match delivered {
        Outbound::SyncPatch { state, value, .. } => {
            assert_eq!(state, "automation_run_seen");
            assert_eq!(value["run_id"], "arun_1");
            assert_eq!(value["automation_id"], "auto_1");
        }
        other => panic!("unexpected outbound {other:?}"),
    }
    assert!(
        client_ws::project_outbound(&hub, &other_owner, &HashSet::new(), outbound).is_none(),
        "other user must never see owner's automation_run_seen patch"
    );
}

#[test]
fn hub_prompt_fencing_and_single_use_dispatch_tokens_for_automation_runs() {
    let hub = Hub::new();
    let binding = AutomationRunV1 {
        schema: 1,
        phase: AUTOMATION_RUN_BINDING_PHASE.to_owned(),
        automation_id: "auto_1".to_owned(),
        run_id: "arun_1".to_owned(),
        revision_id: "arev_1".to_owned(),
        session_id: "asess_gate".to_owned(),
        execution_machine_id: "hawk".to_owned(),
        runtime_machine_id: "hawk".to_owned(),
        workspace_id: None,
        workspace_incarnation_id: "winc_1".to_owned(),
        cwd: "/srv/workspace".to_owned(),
        profile: AutomationRuntimeProfile::ReadOnlyV1,
        provider_generation_digest:
            "sha256:1111111111111111111111111111111111111111111111111111111111111111".to_owned(),
        target_executor_digest:
            "sha256:2222222222222222222222222222222222222222222222222222222222222222".to_owned(),
    };
    hub.create_session(SessionRegistration {
        id: "asess_gate".to_owned(),
        provider: "codex".to_owned(),
        provider_version: "1.0.0".to_owned(),
        provider_generation_digest: binding.provider_generation_digest.clone(),
        provider_account_id: Default::default(),
        provider_auth_generation: None,
        provider_behavior: None,
        machine_id: "hawk".to_owned(),
        workspace_id: None,
        workspace_name: None,
        workspace_source_path: None,
        execution_binding: Some(ExecutionBinding::from_record(
            serde_json::to_value(binding).unwrap(),
        )),
        cwd: "/srv/workspace".to_owned(),
        title: "[Auto] test".to_owned(),
        origin: SessionOrigin::Api,
        system: false,
        owner_user_id: Some("u-1".to_owned()),
        owner_username: Some("draven".to_owned()),
    });
    assert!(hub.is_automation_run("asess_gate"));

    // Ordinary drafts cannot be added to an automation_run session.
    hub.add_draft(
        "asess_gate",
        "injected human draft".to_owned(),
        Vec::new(),
        None,
        &RequestCaller::Person,
    );
    assert_eq!(hub.session_info("asess_gate").unwrap().drafts_count, 0);

    // Single-use dispatch token requires exact (session_id, command_id, content_digest) and consumes once.
    hub.register_automation_dispatch_token(
        "asess_gate",
        AutomationDispatchToken {
            run_id: "arun_1".into(),
            turn_id: "aturn_1".into(),
            command_id: "auto:arun_1:aturn_1".into(),
            content_digest: "sha256:abc".into(),
        },
    );
    assert!(!hub.consume_automation_dispatch_token(
        "asess_gate",
        "auto:arun_1:aturn_1",
        "sha256:wrong"
    ));
    assert!(!hub.consume_automation_dispatch_token(
        "asess_gate",
        "auto:wrong:aturn_1",
        "sha256:abc"
    ));
    assert!(hub.consume_automation_dispatch_token(
        "asess_gate",
        "auto:arun_1:aturn_1",
        "sha256:abc"
    ));
    // Replay of the exact same token must fail.
    assert!(!hub.consume_automation_dispatch_token(
        "asess_gate",
        "auto:arun_1:aturn_1",
        "sha256:abc"
    ));
}

#[tokio::test]
async fn push_v2_eligibility_respects_generation_prefs_and_seen_state() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();

    // Enroll a Web Push subscription (starts at subscription_generation = 1).
    let sub = StoredSubscription {
        endpoint_sha256: "ep-sha-1".to_owned(),
        endpoint: "https://push.example/sub1".to_owned(),
        owner_user_id: "u-1".to_owned(),
        p256dh: "p256".to_owned(),
        auth: "auth".to_owned(),
        preferences: "{}".to_owned(),
    };
    store
        .upsert_web_push_subscription(&sub, None, 1_700_000_000_000)
        .await
        .unwrap();
    let gen1 = store
        .upsert_automation_push_settings(
            "ep-sha-1",
            "u-1",
            Some(2),
            Some(true),
            Some(true),
            Some(false),
            1_700_000_000_000,
        )
        .await
        .unwrap();
    assert_eq!(gen1, 1);

    // Stage, approve, admit, and settle a run with notify_category = "completed".
    let staged = store
        .stage_automation_revision(&StageRevisionInput {
            owner_user_id: "u-1".into(),
            operation_id: "op-s1".into(),
            request_hash: "h-s1".into(),
            existing_automation_id: None,
            slug: "push-job".into(),
            title: "Push Job".into(),
            description: String::new(),
            definition_digest: "sha256:d1".into(),
            bundle_definition_digest: "sha256:bd1".into(),
            context_tree_digest: "sha256:t1".into(),
            bundle_bytes: 256,
            canonical_config_json: "{}".into(),
            prompt_text: "hi".into(),
            context_files_json: "{}".into(),
            pinned_files_json: "{}".into(),
            execution_machine_id: "hawk".into(),
            execution_machine_fingerprint: "sha256:fp-hawk".into(),
            runtime_machine_id: "hawk".into(),
            runtime_machine_fingerprint: "sha256:fp-hawk".into(),
            workspace_id: String::new(),
            workspace_canonical_path: String::new(),
            pinned_runtime_id: None,
            pinned_exec_sha256: None,
            execution_profile: "read_only_offline".into(),
            provider_id: "codex".into(),
            provider_account_id: None,
            staged_by_session_id: None,
            caller_placement: None,
            max_automations_per_owner: 64,
            max_pending_revisions_per_automation: 5,
            max_owner_bytes: 32 * 1024 * 1024,
            now_ms: 1_700_000_000_000,
        })
        .await
        .unwrap();
    let ch = store
        .create_automation_approval_challenge(&CreateChallengeInput {
            automation_id: staged.automation.id.clone(),
            owner_user_id: "u-1".into(),
            kind: ChallengeKind::Challenge,
            action: ChallengeAction::Approve,
            revision_id: Some(staged.revision.id.clone()),
            expected_definition_digest: Some("sha256:d1".into()),
            expected_context_tree_digest: Some("sha256:t1".into()),
            expected_pause_epoch: staged.automation.pause_epoch,
            expected_state: staged.automation.state.as_str().into(),
            operation_id: "op-app-push".into(),
            browser_session_id: Some("bsess-1".into()),
            token_sha256: "t-push".into(),
            expires_at_ms: 1_700_000_600_000,
            now_ms: 1_700_000_000_100,
        })
        .await
        .unwrap();
    store
        .consume_automation_approval_challenge(&ConsumeChallengeInput {
            challenge_id: ch.challenge_id,
            automation_id: staged.automation.id.clone(),
            token_sha256: "t-push".into(),
            owner_user_id: "u-1".into(),
            action: ChallengeAction::Approve,
            browser_session_id: "bsess-1".into(),
            operation_id: "op-app-push".into(),
            expected_revision_id: Some(staged.revision.id.clone()),
            expected_definition_digest: Some("sha256:d1".into()),
            expected_context_tree_digest: Some("sha256:t1".into()),
            expected_pause_epoch: staged.automation.pause_epoch,
            next_slot_at_ms: None,
            next_due_at_ms: None,
            now_ms: 1_700_000_000_200,
        })
        .await
        .unwrap();
    let run_id = match store
        .admit_manual_automation_run(&AdmitManualRunInput {
            automation_id: staged.automation.id.clone(),
            owner_user_id: "u-1".into(),
            operation_id: "op-r1".into(),
            request_hash: "h-r1".into(),
            overlap_policy: "skip".into(),
            caller_placement: None,
            limits: AdmissionLimits {
                max_concurrent_runs: 4,
                max_concurrent_per_account: 2,
                manual_run_min_interval_ms: 60_000,
            },
            now_ms: 1_700_000_001_000,
        })
        .await
        .unwrap()
    {
        AdmitRunOutcome::Admitted { run, .. } => run.id,
        other => panic!("unexpected {other:?}"),
    };
    store
        .settle_automation_run_terminal(&SettleRunInput {
            run_id: run_id.clone(),
            terminal_state: RunState::Completed,
            max_consecutive_failures: 5,
            headline: Some("Done".into()),
            summary_md: None,
            outcome_json: None,
            artifacts_json: None,
            unstructured: false,
            usage_json: None,
            error_code: None,
            error_detail: None,
            committed_state_version: None,
            state_digest: None,
            state_disposition: Some(StateDisposition::Unchanged),
            notify_category: Some("completed".into()),
            notify_expires_at_ms: Some(1_700_090_000_000),
            next_slot_after_completion: None,
            update_schedule_anchor: false,
            now_ms: 1_700_000_002_000,
        })
        .await
        .unwrap();

    // Expand intent -> creates 1 delivery bound to generation 1.
    let intents = store
        .due_automation_notification_intents(1_700_000_003_000, 10)
        .await
        .unwrap();
    assert_eq!(intents.len(), 1);
    let dedupe_key = intents[0].dedupe_key.clone();
    let expanded = store
        .expand_automation_notification_intent(&dedupe_key, 1_700_000_003_000)
        .await
        .unwrap();
    assert_eq!(expanded, 1);

    // Eligible for completed @ gen1, NOT eligible for failed (disabled in prefs).
    assert!(
        store
            .fetch_eligible_automation_delivery_target(
                &dedupe_key,
                &run_id,
                "ep-sha-1",
                gen1,
                "completed",
                1_700_000_003_500
            )
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        store
            .fetch_eligible_automation_delivery_target(
                &dedupe_key,
                &run_id,
                "ep-sha-1",
                gen1,
                "failed",
                1_700_000_003_500
            )
            .await
            .unwrap()
            .is_none()
    );

    // Key rotation bumps subscription_generation -> old gen1 delivery becomes ineligible.
    let rotated = StoredSubscription {
        p256dh: "p256-rotated".to_owned(),
        ..sub
    };
    store
        .upsert_web_push_subscription(&rotated, None, 1_700_000_004_000)
        .await
        .unwrap();
    let gen2 = store
        .upsert_automation_push_settings(
            "ep-sha-1",
            "u-1",
            Some(2),
            Some(true),
            Some(true),
            Some(false),
            1_700_000_004_100,
        )
        .await
        .unwrap();
    assert_eq!(gen2, 2);
    assert!(
        store
            .fetch_eligible_automation_delivery_target(
                &dedupe_key,
                &run_id,
                "ep-sha-1",
                gen1,
                "completed",
                1_700_000_004_500
            )
            .await
            .unwrap()
            .is_none()
    );

    // Marking run seen immediately makes even gen2 ineligible (prevents stale push retry).
    assert!(matches!(
        store
            .mark_automation_run_seen("u-1", &staged.automation.id, &run_id, 1_700_000_005_000)
            .await
            .unwrap(),
        MarkSeenOutcome::Marked
    ));
    assert!(
        store
            .fetch_eligible_automation_delivery_target(
                &dedupe_key,
                &run_id,
                "ep-sha-1",
                gen2,
                "completed",
                1_700_000_005_500
            )
            .await
            .unwrap()
            .is_none()
    );
}

#[test]
fn coordinator_backoff_bounds_retries_prunes_expired_and_clears_on_machine_reconnect() {
    let coord = super::Coordinator::default();
    let now = 1_700_000_000_000;
    assert!(!coord.is_backed_off("arun_1", now));
    assert_eq!(coord.earliest_retry_ms(now), None);

    let r1 = coord.record_backoff("arun_1", "hawk", now);
    assert_eq!(r1, now + 2_000);
    assert!(coord.is_backed_off("arun_1", now + 1_000));
    assert!(!coord.is_backed_off("arun_1", now + 2_000));

    let r2 = coord.record_backoff("arun_1", "hawk", now + 2_000);
    assert_eq!(r2, now + 7_000);
    let r3 = coord.record_backoff("arun_1", "hawk", now + 7_000);
    assert_eq!(r3, now + 22_000);
    let r4 = coord.record_backoff("arun_1", "hawk", now + 22_000);
    assert_eq!(r4, now + 52_000);
    assert_eq!(coord.earliest_retry_ms(now + 22_000), Some(now + 52_000));

    // Reconnecting another Machine leaves hawk's backoff intact; reconnecting hawk clears it.
    coord.on_machine_connected("sparrow");
    assert!(coord.is_backed_off("arun_1", now + 25_000));
    coord.on_machine_connected("hawk");
    assert!(!coord.is_backed_off("arun_1", now + 25_000));
    assert_eq!(coord.earliest_retry_ms(now + 25_000), None);

    // R3-L7: Expired entries eligible at or before tick start are pruned so they
    // never pin the scheduler loop to 250ms polling, while entries expiring
    // after tick start remain scheduled.
    let stale_retry = coord.record_backoff("arun_stale", "hawk", now);
    assert_eq!(stale_retry, now + 2_000);
    assert_eq!(coord.earliest_retry_ms(now + 1_500), Some(now + 2_000));
    assert_eq!(coord.earliest_retry_ms(now + 2_000), None);
}

#[tokio::test]
async fn phase_1a_rejects_split_placement_and_detects_revoked_machines() {
    // R3-M6: Split runtime/execution Machine placement fails closed across all Phase 1A gates.
    assert!(super::validate_phase_1a_placement("hawk", "hawk").is_ok());
    let (code, _) = super::validate_phase_1a_placement("hawk", "sparrow")
        .expect_err("split placement must be refused in Phase 1A");
    assert_eq!(code, "split_runtime_unavailable_in_phase_1a");

    // R3-M5: Revoked or missing Machines are recognized so fences/stopping runs never wedge,
    // while active enrolled offline Machines and `local` stay protected.
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("r3-m5.sqlite");
    let store = Store::connect(
        &format!("sqlite://{}?mode=rwc", db.display()),
        dir.path().join("art"),
    )
    .await
    .unwrap();
    store.migrate().await.unwrap();

    use base64::Engine as _;
    let mut key_hawk = [0_u8; 32];
    key_hawk[0] = 9;
    let enc_hawk = base64::engine::general_purpose::STANDARD.encode(key_hawk);
    let mut key_retired = [0_u8; 32];
    key_retired[0] = 11;
    let enc_retired = base64::engine::general_purpose::STANDARD.encode(key_retired);

    let tok_hawk = store
        .create_machine_enrollment("hawk", "Hawk", 60)
        .await
        .unwrap();
    store
        .consume_machine_enrollment(&tok_hawk, &format!("ssh-ed25519 {enc_hawk}"), &enc_hawk)
        .await
        .unwrap();

    let tok_dead = store
        .create_machine_enrollment("retired", "Retired", 60)
        .await
        .unwrap();
    store
        .consume_machine_enrollment(
            &tok_dead,
            &format!("ssh-ed25519 {enc_retired}"),
            &enc_retired,
        )
        .await
        .unwrap();
    store.revoke_machine("retired").await.unwrap();

    assert!(!super::engine::is_machine_revoked_or_missing(&store, "hawk").await);
    assert!(!super::engine::is_machine_revoked_or_missing(&store, "local").await);
    assert!(super::engine::is_machine_revoked_or_missing(&store, "retired").await);
    assert!(super::engine::is_machine_revoked_or_missing(&store, "never-enrolled").await);
}
