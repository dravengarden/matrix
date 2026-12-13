//! SQLite and PostgreSQL tests verifying Cowboy Automations migrations,
//! staging quotas, single-use action-bound approval CAS, circuit latch across
//! pause, uniform lock ordering, overlap stop-fencing, deferred capacity
//! re-admission, atomic mark-seen, and enrollment-bound Push v2 delivery.

#![allow(clippy::too_many_lines)]

use crate::model::short_id::{TIER_L, TIER_M, TIER_S, is_prefixed_crockford};
use crate::store::Store;
use crate::store::automations::{
    AdmissionLimits, AdmitManualRunInput, AdmitRunOutcome, ApprovalStatus, AutomationState,
    CallerMachinePlacement, ChallengeAction, ChallengeKind, ClaimScheduledSlotInput,
    ConsumeChallengeInput, CreateChallengeInput, MarkSeenOutcome, RunState, SettleRunInput,
    StageRevisionInput, StateDisposition,
};
use crate::store::task_notifications::StoredSubscription;

async fn test_store() -> Store {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("test.sqlite");
    let url = format!("sqlite://{}?mode=rwc", db_path.display());
    let artifacts = dir.path().join("artifacts");
    let _ = Box::leak(Box::new(dir));
    let store = Store::connect(&url, artifacts).await.unwrap();
    store.migrate().await.unwrap();
    store
}

fn sample_stage_input(owner: &str, slug: &str, op: &str, digest: &str) -> StageRevisionInput {
    StageRevisionInput {
        owner_user_id: owner.to_owned(),
        operation_id: op.to_owned(),
        request_hash: format!("hash-{op}-{digest}"),
        existing_automation_id: None,
        slug: slug.to_owned(),
        title: format!("Title for {slug}"),
        description: "Automated task".to_owned(),
        definition_digest: format!("sha256:def-{digest}"),
        bundle_definition_digest: format!("sha256:bdef-{digest}"),
        context_tree_digest: format!("sha256:tree-{digest}"),
        bundle_bytes: 1024,
        canonical_config_json: r#"{"schema":"cowboy.automation/v1"}"#.to_owned(),
        prompt_text: "# Prompt\nDo work".to_owned(),
        context_files_json: r##"{"prompt.md":"# Prompt\nDo work"}"##.to_owned(),
        pinned_files_json: r#"{"prompt.md":"sha256:abc"}"#.to_owned(),
        execution_machine_id: "hawk".to_owned(),
        execution_machine_fingerprint: "sha256:fp-hawk".to_owned(),
        runtime_machine_id: "hawk".to_owned(),
        runtime_machine_fingerprint: "sha256:fp-hawk".to_owned(),
        workspace_id: "ws-main".to_owned(),
        workspace_canonical_path: "/srv/workspace".to_owned(),
        pinned_runtime_id: None,
        pinned_exec_sha256: None,
        execution_profile: "read_only_offline".to_owned(),
        provider_id: "codex".to_owned(),
        provider_account_id: Some("acct-1".to_owned()),
        staged_by_session_id: None,
        caller_placement: None,
        max_automations_per_owner: 64,
        max_pending_revisions_per_automation: 5,
        max_owner_bytes: 32 * 1024 * 1024,
        now_ms: 1_700_000_000_000,
    }
}

async fn stage_and_approve(store: &Store, owner: &str, slug: &str) -> (String, String) {
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let staged = store
        .stage_automation_revision(&sample_stage_input(
            owner,
            slug,
            &format!("op-{slug}-{nonce}"),
            "v1",
        ))
        .await
        .unwrap();
    let op_approve = format!("op-approve-{slug}-{nonce}");
    let tok_sha = format!("tok-sha-{slug}-{nonce}");
    let challenge = store
        .create_automation_approval_challenge(&CreateChallengeInput {
            automation_id: staged.automation.id.clone(),
            owner_user_id: owner.to_owned(),
            kind: ChallengeKind::Challenge,
            action: ChallengeAction::Approve,
            revision_id: Some(staged.revision.id.clone()),
            expected_definition_digest: Some(staged.revision.definition_digest.clone()),
            expected_context_tree_digest: Some(staged.revision.context_tree_digest.clone()),
            expected_pause_epoch: staged.automation.pause_epoch,
            expected_state: staged.automation.state.as_str().to_owned(),
            operation_id: op_approve.clone(),
            browser_session_id: Some("bsess-1".to_owned()),
            token_sha256: tok_sha.clone(),
            expires_at_ms: 1_700_000_600_000,
            now_ms: 1_700_000_000_100,
        })
        .await
        .unwrap();
    let approved = store
        .consume_automation_approval_challenge(&ConsumeChallengeInput {
            challenge_id: challenge.challenge_id,
            automation_id: staged.automation.id.clone(),
            owner_user_id: owner.to_owned(),
            action: ChallengeAction::Approve,
            token_sha256: tok_sha,
            browser_session_id: "bsess-1".to_owned(),
            operation_id: op_approve,
            expected_revision_id: Some(staged.revision.id.clone()),
            expected_definition_digest: Some(staged.revision.definition_digest.clone()),
            expected_context_tree_digest: Some(staged.revision.context_tree_digest.clone()),
            expected_pause_epoch: staged.automation.pause_epoch,
            next_slot_at_ms: Some(1_700_000_300_000),
            next_due_at_ms: Some(1_700_000_305_000),
            now_ms: 1_700_000_000_200,
        })
        .await
        .unwrap();
    assert_eq!(approved.state, AutomationState::Active);
    (approved.id, staged.revision.id)
}

async fn run_core_store_contract(store: &Store) {
    let input = sample_stage_input("u-1", "daily-news", "op-stage-1", "r1");
    let staged = store.stage_automation_revision(&input).await.unwrap();
    assert!(!staged.replayed);
    assert!(is_prefixed_crockford(&staged.automation.id, "auto", TIER_S));
    assert!(is_prefixed_crockford(&staged.revision.id, "arev", TIER_M));
    assert_eq!(staged.automation.state, AutomationState::PendingApproval);
    assert_eq!(staged.revision.approval_status, ApprovalStatus::Pending);

    // Same operation_id + same hash replays cleanly.
    let replayed = store.stage_automation_revision(&input).await.unwrap();
    assert!(replayed.replayed);
    assert_eq!(replayed.revision.id, staged.revision.id);

    // Same operation_id + different hash fails closed.
    let mut conflicting = input.clone();
    conflicting.request_hash = "different-hash".to_owned();
    assert!(store.stage_automation_revision(&conflicting).await.is_err());

    // Intent (CLI-created) can NEVER be consumed as proof!
    let intent = store
        .create_automation_approval_challenge(&CreateChallengeInput {
            automation_id: staged.automation.id.clone(),
            owner_user_id: "u-1".to_owned(),
            kind: ChallengeKind::Intent,
            action: ChallengeAction::Approve,
            revision_id: Some(staged.revision.id.clone()),
            expected_definition_digest: Some(staged.revision.definition_digest.clone()),
            expected_context_tree_digest: Some(staged.revision.context_tree_digest.clone()),
            expected_pause_epoch: 0,
            expected_state: "pending_approval".to_owned(),
            operation_id: "op-int-1".to_owned(),
            browser_session_id: None,
            token_sha256: "intent:none".to_owned(),
            expires_at_ms: 1_700_000_600_000,
            now_ms: 1_700_000_000_100,
        })
        .await
        .unwrap();
    assert!(is_prefixed_crockford(&intent.challenge_id, "aint", TIER_M));
    assert!(
        store
            .consume_automation_approval_challenge(&ConsumeChallengeInput {
                challenge_id: intent.challenge_id,
                automation_id: staged.automation.id.clone(),
                owner_user_id: "u-1".to_owned(),
                action: ChallengeAction::Approve,
                token_sha256: "intent:none".to_owned(),
                browser_session_id: "bsess-1".to_owned(),
                operation_id: "op-int-1".to_owned(),
                expected_revision_id: Some(staged.revision.id.clone()),
                expected_definition_digest: Some(staged.revision.definition_digest.clone()),
                expected_context_tree_digest: Some(staged.revision.context_tree_digest.clone()),
                expected_pause_epoch: 0,
                next_slot_at_ms: Some(1_700_000_300_000),
                next_due_at_ms: Some(1_700_000_305_000),
                now_ms: 1_700_000_000_200,
            })
            .await
            .is_err()
    );

    // Stage a second automation B to prove challenge for A cannot be posted to B.
    let staged_b = store
        .stage_automation_revision(&sample_stage_input("u-1", "auto-b", "op-b", "rb1"))
        .await
        .unwrap();

    let ch = store
        .create_automation_approval_challenge(&CreateChallengeInput {
            automation_id: staged.automation.id.clone(),
            owner_user_id: "u-1".to_owned(),
            kind: ChallengeKind::Challenge,
            action: ChallengeAction::Approve,
            revision_id: Some(staged.revision.id.clone()),
            expected_definition_digest: Some(staged.revision.definition_digest.clone()),
            expected_context_tree_digest: Some(staged.revision.context_tree_digest.clone()),
            expected_pause_epoch: 0,
            expected_state: "pending_approval".to_owned(),
            operation_id: "op-app-a".to_owned(),
            browser_session_id: Some("bsess-a".to_owned()),
            token_sha256: "tok-a".to_owned(),
            expires_at_ms: 1_700_000_600_000,
            now_ms: 1_700_000_000_100,
        })
        .await
        .unwrap();

    assert!(is_prefixed_crockford(&ch.challenge_id, "achg", TIER_M));
    // Posting challenge for A to URL target B must fail!
    assert!(
        store
            .consume_automation_approval_challenge(&ConsumeChallengeInput {
                challenge_id: ch.challenge_id.clone(),
                automation_id: staged_b.automation.id.clone(),
                owner_user_id: "u-1".to_owned(),
                action: ChallengeAction::Approve,
                token_sha256: "tok-a".to_owned(),
                browser_session_id: "bsess-a".to_owned(),
                operation_id: "op-app-a".to_owned(),
                expected_revision_id: Some(staged.revision.id.clone()),
                expected_definition_digest: Some(staged.revision.definition_digest.clone()),
                expected_context_tree_digest: Some(staged.revision.context_tree_digest.clone()),
                expected_pause_epoch: 0,
                next_slot_at_ms: Some(1_700_000_300_000),
                next_due_at_ms: Some(1_700_000_305_000),
                now_ms: 1_700_000_000_200,
            })
            .await
            .is_err()
    );

    // Wrong browser session or omitted digest must fail!
    assert!(
        store
            .consume_automation_approval_challenge(&ConsumeChallengeInput {
                challenge_id: ch.challenge_id.clone(),
                automation_id: staged.automation.id.clone(),
                owner_user_id: "u-1".to_owned(),
                action: ChallengeAction::Approve,
                token_sha256: "tok-a".to_owned(),
                browser_session_id: "bsess-other".to_owned(),
                operation_id: "op-app-a".to_owned(),
                expected_revision_id: Some(staged.revision.id.clone()),
                expected_definition_digest: None,
                expected_context_tree_digest: Some(staged.revision.context_tree_digest.clone()),
                expected_pause_epoch: 0,
                next_slot_at_ms: Some(1_700_000_300_000),
                next_due_at_ms: Some(1_700_000_305_000),
                now_ms: 1_700_000_000_200,
            })
            .await
            .is_err()
    );

    // Valid consume activates A and is single-use.
    let approved = store
        .consume_automation_approval_challenge(&ConsumeChallengeInput {
            challenge_id: ch.challenge_id.clone(),
            automation_id: staged.automation.id.clone(),
            owner_user_id: "u-1".to_owned(),
            action: ChallengeAction::Approve,
            token_sha256: "tok-a".to_owned(),
            browser_session_id: "bsess-a".to_owned(),
            operation_id: "op-app-a".to_owned(),
            expected_revision_id: Some(staged.revision.id.clone()),
            expected_definition_digest: Some(staged.revision.definition_digest.clone()),
            expected_context_tree_digest: Some(staged.revision.context_tree_digest.clone()),
            expected_pause_epoch: 0,
            next_slot_at_ms: Some(1_700_000_300_000),
            next_due_at_ms: Some(1_700_000_305_000),
            now_ms: 1_700_000_000_200,
        })
        .await
        .unwrap();
    assert_eq!(approved.state, AutomationState::Active);

    // Replay of consumed challenge fails.
    assert!(
        store
            .consume_automation_approval_challenge(&ConsumeChallengeInput {
                challenge_id: ch.challenge_id,
                automation_id: staged.automation.id.clone(),
                owner_user_id: "u-1".to_owned(),
                action: ChallengeAction::Approve,
                token_sha256: "tok-a".to_owned(),
                browser_session_id: "bsess-a".to_owned(),
                operation_id: "op-app-a".to_owned(),
                expected_revision_id: Some(staged.revision.id.clone()),
                expected_definition_digest: Some(staged.revision.definition_digest.clone()),
                expected_context_tree_digest: Some(staged.revision.context_tree_digest.clone()),
                expected_pause_epoch: 0,
                next_slot_at_ms: Some(1_700_000_300_000),
                next_due_at_ms: Some(1_700_000_305_000),
                now_ms: 1_700_000_000_300,
            })
            .await
            .is_err()
    );
}

#[tokio::test]
async fn sqlite_core_approval_and_replay_contract() {
    let store = test_store().await;
    run_core_store_contract(&store).await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL fixture: just test-postgres"]
async fn postgres_core_approval_and_first_stage_contract() {
    let url =
        std::env::var("COWBOY_TEST_POSTGRES_URL").expect("run nix develop -c just test-postgres");
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect(&url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    run_core_store_contract(&store).await;
    run_binding_contract(&store).await;
    run_round3_store_contract(&store).await;
}

#[tokio::test]
async fn legacy_automation_ids_remain_addressable_after_short_id_migration() {
    let store = test_store().await;
    let old = "auto_0123456789abcdef0123456789abcdef";
    store.execute_sql_for_test(
        "INSERT INTO automations(id, owner_user_id, slug, title, state, created_at_ms, updated_at_ms) \
         VALUES ('auto_0123456789abcdef0123456789abcdef', 'u-1', 'legacy', 'Legacy', 'pending_approval', 1, 1)"
    ).await.unwrap();
    let auto = store.get_automation("u-1", old).await.unwrap().unwrap();
    assert_eq!(auto.id, old);
    let mut stage = sample_stage_input("u-1", "legacy", "legacy-stage", "r1");
    stage.existing_automation_id = Some(old.to_owned());
    let staged = store.stage_automation_revision(&stage).await.unwrap();
    assert_eq!(staged.automation.id, old);
    assert!(is_prefixed_crockford(&staged.revision.id, "arev", TIER_M));
    // Run rows created by an older Controller use underscores and 32 hex
    // characters. Lookups retain those exact identities.
    store.execute_sql_for_test(&format!(
        "INSERT INTO automation_runs(id, automation_id, revision_id, owner_user_id, trigger_source, execution_machine_id, runtime_machine_id, state, created_at_ms, updated_at_ms) \
         VALUES ('arun_0123456789abcdef0123456789abcdef', '{old}', '{}', 'u-1', 'manual', 'hawk', 'hawk', 'completed', 2, 2)",
        staged.revision.id
    )).await.unwrap();
    let run = store
        .get_automation_run("arun_0123456789abcdef0123456789abcdef")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(run.automation_id, old);
    assert_eq!(run.revision_id, staged.revision.id);
}

#[tokio::test]
async fn pause_preserves_circuit_latch_and_blocks_manual_run_until_browser_resume() {
    let store = test_store().await;
    let (auto_id, rev_id) = stage_and_approve(&store, "u-1", "circuit-auto").await;
    let limits = AdmissionLimits {
        max_concurrent_runs: 4,
        max_concurrent_per_account: 2,
        manual_run_min_interval_ms: 1_000,
    };

    // Admit & fail 2 runs to trip circuit (max_consecutive_failures = 2).
    for i in 0..2_i64 {
        let out = store
            .claim_scheduled_automation_slot(&ClaimScheduledSlotInput {
                automation_id: auto_id.clone(),
                expected_revision_id: rev_id.clone(),
                expected_pause_epoch: 0,
                expected_next_slot_at_ms: 1_700_000_300_000 + i * 60_000,
                expected_next_due_at_ms: 1_700_000_305_000 + i * 60_000,
                nominal_slot_ms: 1_700_000_300_000 + i * 60_000,
                due_at_ms: 1_700_000_305_000 + i * 60_000,
                next_slot_at_ms: Some(1_700_000_360_000 + i * 60_000),
                next_due_at_ms: Some(1_700_000_365_000 + i * 60_000),
                next_slot_on_skip: None,
                overlap_policy: "skip".to_owned(),
                limits,
                now_ms: 1_700_000_310_000 + i * 60_000,
            })
            .await
            .unwrap();
        let AdmitRunOutcome::Admitted { run, .. } = out else {
            panic!("expected Admitted, got {out:?}");
        };
        assert!(is_prefixed_crockford(&run.id, "arun", TIER_L));
        let settled = store
            .settle_automation_run_terminal(&SettleRunInput {
                run_id: run.id,
                terminal_state: RunState::Failed,
                max_consecutive_failures: 2,
                headline: Some("boom".to_owned()),
                summary_md: None,
                outcome_json: None,
                artifacts_json: None,
                unstructured: false,
                usage_json: None,
                error_code: Some("err".to_owned()),
                error_detail: None,
                committed_state_version: None,
                state_digest: None,
                state_disposition: Some(StateDisposition::Discarded),
                notify_category: Some("failed".to_owned()),
                notify_expires_at_ms: Some(1_700_090_000_000),
                next_slot_after_completion: None,
                update_schedule_anchor: false,
                now_ms: 1_700_000_320_000 + i * 60_000,
            })
            .await
            .unwrap();
        assert_eq!(settled.circuit_opened, i == 1);
    }

    // Ordinary Pause must preserve circuit_open_latched!
    let (paused, _) = store
        .pause_automation(
            "u-1",
            &auto_id,
            None,
            "op-pause-circuit",
            "hash-pause",
            1_700_000_500_000,
        )
        .await
        .unwrap();
    assert_eq!(paused.state, AutomationState::Paused);
    assert!(paused.circuit_open_latched);

    // Manual run_now must STILL be refused with circuit_open!
    let manual = store
        .admit_manual_automation_run(&AdmitManualRunInput {
            automation_id: auto_id.clone(),
            owner_user_id: "u-1".to_owned(),
            operation_id: "op-manual-bypass".to_owned(),
            request_hash: "hash-manual".to_owned(),
            overlap_policy: "skip".to_owned(),
            caller_placement: None,
            limits,
            now_ms: 1_700_000_510_000,
        })
        .await
        .unwrap();
    assert!(matches!(
        manual,
        AdmitRunOutcome::NotRunnable { ref reason } if reason == "circuit_open"
    ));

    // Browser step-up resume_circuit clears the latch!
    let ch = store
        .create_automation_approval_challenge(&CreateChallengeInput {
            automation_id: auto_id.clone(),
            owner_user_id: "u-1".to_owned(),
            kind: ChallengeKind::Challenge,
            action: ChallengeAction::ResumeCircuit,
            revision_id: None,
            expected_definition_digest: None,
            expected_context_tree_digest: None,
            expected_pause_epoch: paused.pause_epoch,
            expected_state: "paused".to_owned(),
            operation_id: "op-resume".to_owned(),
            browser_session_id: Some("bsess-1".to_owned()),
            token_sha256: "tok-resume".to_owned(),
            expires_at_ms: 1_700_001_000_000,
            now_ms: 1_700_000_520_000,
        })
        .await
        .unwrap();
    let resumed = store
        .consume_automation_approval_challenge(&ConsumeChallengeInput {
            challenge_id: ch.challenge_id,
            automation_id: auto_id,
            owner_user_id: "u-1".to_owned(),
            action: ChallengeAction::ResumeCircuit,
            token_sha256: "tok-resume".to_owned(),
            browser_session_id: "bsess-1".to_owned(),
            operation_id: "op-resume".to_owned(),
            expected_revision_id: None,
            expected_definition_digest: None,
            expected_context_tree_digest: None,
            expected_pause_epoch: paused.pause_epoch,
            next_slot_at_ms: Some(1_700_000_600_000),
            next_due_at_ms: Some(1_700_000_605_000),
            now_ms: 1_700_000_530_000,
        })
        .await
        .unwrap();
    assert_eq!(resumed.state, AutomationState::Active);
    assert!(!resumed.circuit_open_latched);
}

#[tokio::test]
async fn cancel_previous_retains_slot_in_stopping_and_mark_seen_is_atomic() {
    let store = test_store().await;
    let (auto_id, rev_id) = stage_and_approve(&store, "u-1", "overlap-auto").await;
    let (other_id, _) = stage_and_approve(&store, "u-1", "other-auto").await;
    let limits = AdmissionLimits {
        max_concurrent_runs: 4,
        max_concurrent_per_account: 2,
        manual_run_min_interval_ms: 1_000,
    };

    // Admit run 1 and transition it into Running.
    let AdmitRunOutcome::Admitted { run: run1, .. } = store
        .claim_scheduled_automation_slot(&ClaimScheduledSlotInput {
            automation_id: auto_id.clone(),
            expected_revision_id: rev_id.clone(),
            expected_pause_epoch: 0,
            expected_next_slot_at_ms: 1_700_000_300_000,
            expected_next_due_at_ms: 1_700_000_305_000,
            nominal_slot_ms: 1_700_000_300_000,
            due_at_ms: 1_700_000_305_000,
            next_slot_at_ms: Some(1_700_000_360_000),
            next_due_at_ms: Some(1_700_000_365_000),
            next_slot_on_skip: None,
            overlap_policy: "cancel_previous".to_owned(),
            limits,
            now_ms: 1_700_000_310_000,
        })
        .await
        .unwrap()
    else {
        panic!("expected run 1 admitted");
    };
    assert!(
        store
            .transition_automation_run_state(
                &run1.id,
                &[RunState::Admitted],
                RunState::Running,
                1_700_000_315_000
            )
            .await
            .unwrap()
    );

    // Mark seen on active running run must return NotTerminal and NOT mutate it!
    assert_eq!(
        store
            .mark_automation_run_seen("u-1", &auto_id, &run1.id, 1_700_000_316_000)
            .await
            .unwrap(),
        MarkSeenOutcome::NotTerminal
    );
    assert!(
        store
            .get_automation_run(&run1.id)
            .await
            .unwrap()
            .unwrap()
            .seen_at_ms
            .is_none()
    );

    // Triggering cancel_previous while run1 is Running must keep run1 in Stopping
    // with a pending Machine stop fence and queue replacement as QueuedFollowup!
    let overlap = store
        .admit_manual_automation_run(&AdmitManualRunInput {
            automation_id: auto_id.clone(),
            owner_user_id: "u-1".to_owned(),
            operation_id: "op-cancel-prev".to_owned(),
            request_hash: "hash-cp".to_owned(),
            overlap_policy: "cancel_previous".to_owned(),
            caller_placement: Some(CallerMachinePlacement {
                execution_machine_id: "hawk".to_owned(),
                runtime_machine_id: "hawk".to_owned(),
            }),
            limits,
            now_ms: 1_700_000_320_000,
        })
        .await
        .unwrap();
    let AdmitRunOutcome::QueuedFollowup {
        run: replacement,
        stopping_previous_run_id,
    } = overlap
    else {
        panic!("expected QueuedFollowup with stopping_previous_run_id, got {overlap:?}");
    };
    assert_eq!(stopping_previous_run_id.as_deref(), Some(run1.id.as_str()));
    assert_eq!(
        store
            .get_automation_run(&run1.id)
            .await
            .unwrap()
            .unwrap()
            .state,
        RunState::Stopping
    );
    let fences = store
        .list_pending_automation_fences(Some("hawk"), 10)
        .await
        .unwrap();
    assert_eq!(fences.len(), 1);
    assert_eq!(fences[0].run_id, run1.id);

    // Settling run1 as Cancelled must NOT auto-confirm the Machine fence (R2-M5),
    // and replacement stays blocked from dispatch until the fence is explicitly confirmed!
    let settled = store
        .settle_automation_run_terminal(&SettleRunInput {
            run_id: run1.id.clone(),
            terminal_state: RunState::Cancelled,
            max_consecutive_failures: 3,
            headline: Some("Cancelled".to_owned()),
            summary_md: None,
            outcome_json: None,
            artifacts_json: None,
            unstructured: false,
            usage_json: None,
            error_code: Some("cancelled_by_overlap".to_owned()),
            error_detail: None,
            committed_state_version: None,
            state_digest: None,
            state_disposition: Some(StateDisposition::Discarded),
            notify_category: None,
            notify_expires_at_ms: None,
            next_slot_after_completion: None,
            update_schedule_anchor: false,
            now_ms: 1_700_000_330_000,
        })
        .await
        .unwrap();
    assert_eq!(
        settled.promoted_followup_run_id.as_deref(),
        Some(replacement.id.as_str())
    );
    assert_eq!(
        store
            .list_pending_automation_fences(Some("hawk"), 10)
            .await
            .unwrap()
            .len(),
        1,
        "terminal settlement alone must not confirm an unacknowledged Machine stop fence"
    );
    assert!(
        store
            .claim_admitted_run_for_dispatch(
                &replacement.id,
                RunState::PreflightRunning,
                limits,
                1_700_000_331_000,
            )
            .await
            .unwrap()
            .is_none(),
        "dispatch must defer while a pending stop fence remains unconfirmed"
    );
    assert_eq!(
        store
            .get_automation_run(&replacement.id)
            .await
            .unwrap()
            .unwrap()
            .defer_reason
            .as_deref(),
        Some("pending_stop_fence")
    );
    // Confirm fence upon Machine quiescence, then re-admit replacement cleanly.
    assert!(
        store
            .confirm_automation_fence(&run1.id, 1_700_000_332_000)
            .await
            .unwrap()
    );
    assert!(
        store
            .list_pending_automation_fences(Some("hawk"), 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .re_admit_deferred_automation_run(&replacement.id, limits, 60_000, 1_700_000_333_000,)
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(
        store.list_admitted_automation_runs(10).await.unwrap().len(),
        1
    );

    // Complete replacement, then verify wrong-automation mark_seen returns NotFound without mutating!
    let _ = store
        .settle_automation_run_terminal(&SettleRunInput {
            run_id: replacement.id.clone(),
            terminal_state: RunState::Completed,
            max_consecutive_failures: 3,
            headline: Some("Done".to_owned()),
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
            notify_category: Some("completed".to_owned()),
            notify_expires_at_ms: Some(1_700_090_000_000),
            next_slot_after_completion: Some((9_999_999, 9_999_999)),
            update_schedule_anchor: true,
            now_ms: 1_700_000_340_000,
        })
        .await
        .unwrap();
    // Manual run settlement MUST NOT overwrite scheduled next_slot_at_ms!
    let auto_after = store.get_automation_by_id(&auto_id).await.unwrap().unwrap();
    assert_eq!(auto_after.next_slot_at_ms, Some(1_700_000_360_000));

    // Wrong URL automation_id -> NotFound, seen_at_ms stays None!
    assert_eq!(
        store
            .mark_automation_run_seen("u-1", &other_id, &replacement.id, 1_700_000_350_000)
            .await
            .unwrap(),
        MarkSeenOutcome::NotFound
    );
    assert!(
        store
            .get_automation_run(&replacement.id)
            .await
            .unwrap()
            .unwrap()
            .seen_at_ms
            .is_none()
    );
    assert_eq!(
        store
            .mark_automation_run_seen("u-1", &auto_id, &replacement.id, 1_700_000_350_000)
            .await
            .unwrap(),
        MarkSeenOutcome::Marked
    );
}

#[tokio::test]
async fn push_enrollment_generation_prevents_key_confusion_and_late_410_delete() {
    let store = test_store().await;
    let (auto_id, rev_id) = stage_and_approve(&store, "u-1", "push-auto").await;

    // Enroll endpoint for u-1 (generation 1).
    let sub1 = StoredSubscription {
        endpoint_sha256: "ep-hash-1".to_owned(),
        endpoint: "https://push.example/1".to_owned(),
        owner_user_id: "u-1".to_owned(),
        p256dh: "key-u1".to_owned(),
        auth: "auth-u1".to_owned(),
        preferences: "{}".to_owned(),
    };
    store
        .upsert_web_push_subscription(&sub1, None, 1_700_000_000_000)
        .await
        .unwrap();

    // Preferences-only update without explicit capability advertisement must NOT enroll v2!
    let generation = store
        .upsert_automation_push_settings(
            "ep-hash-1",
            "u-1",
            None,
            Some(true),
            Some(true),
            Some(true),
            1_700_000_001_000,
        )
        .await
        .unwrap();
    assert_eq!(generation, 1);

    // Explicit capability v2 advertisement enables v2 on generation 1 without
    // clobbering existing explicit category toggles (`completed = true` preserved!).
    store
        .upsert_automation_push_settings(
            "ep-hash-1",
            "u-1",
            Some(2),
            None,
            None,
            None,
            1_700_000_002_000,
        )
        .await
        .unwrap();

    let limits = AdmissionLimits {
        max_concurrent_runs: 4,
        max_concurrent_per_account: 2,
        manual_run_min_interval_ms: 1_000,
    };
    let AdmitRunOutcome::Admitted { run, .. } = store
        .claim_scheduled_automation_slot(&ClaimScheduledSlotInput {
            automation_id: auto_id.clone(),
            expected_revision_id: rev_id,
            expected_pause_epoch: 0,
            expected_next_slot_at_ms: 1_700_000_300_000,
            expected_next_due_at_ms: 1_700_000_305_000,
            nominal_slot_ms: 1_700_000_300_000,
            due_at_ms: 1_700_000_305_000,
            next_slot_at_ms: None,
            next_due_at_ms: None,
            next_slot_on_skip: None,
            overlap_policy: "skip".to_owned(),
            limits,
            now_ms: 1_700_000_310_000,
        })
        .await
        .unwrap()
    else {
        panic!("expected admitted");
    };
    let _ = store
        .settle_automation_run_terminal(&SettleRunInput {
            run_id: run.id.clone(),
            terminal_state: RunState::Completed,
            max_consecutive_failures: 3,
            headline: Some("Daily ready".to_owned()),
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
            notify_category: Some("completed".to_owned()),
            notify_expires_at_ms: Some(1_700_090_000_000),
            next_slot_after_completion: None,
            update_schedule_anchor: false,
            now_ms: 1_700_000_320_000,
        })
        .await
        .unwrap();

    let dedupe = format!("auto:{}:completed", run.id);
    assert_eq!(
        store
            .expand_automation_notification_intent(&dedupe, 1_700_000_321_000)
            .await
            .unwrap(),
        1
    );

    // Before re-enrollment, joined target query returns u-1's keys at generation 1.
    let target = store
        .fetch_eligible_automation_delivery_target(
            &dedupe,
            &run.id,
            "ep-hash-1",
            1,
            "completed",
            1_700_000_322_000,
        )
        .await
        .unwrap()
        .expect("eligible before re-enrollment");
    assert_eq!(target.p256dh, "key-u1");

    // Re-enroll endpoint under u-2 with new keys -> generation advances to 2!
    let sub2 = StoredSubscription {
        endpoint_sha256: "ep-hash-1".to_owned(),
        endpoint: "https://push.example/1".to_owned(),
        owner_user_id: "u-2".to_owned(),
        p256dh: "key-u2".to_owned(),
        auth: "auth-u2".to_owned(),
        preferences: "{}".to_owned(),
    };
    store
        .upsert_web_push_subscription(&sub2, None, 1_700_000_325_000)
        .await
        .unwrap();

    // Pending generation-1 delivery for u-1 MUST be rejected (never encrypt to u-2's keys!).
    assert!(
        store
            .fetch_eligible_automation_delivery_target(
                &dedupe,
                &run.id,
                "ep-hash-1",
                1,
                "completed",
                1_700_000_326_000,
            )
            .await
            .unwrap()
            .is_none()
    );

    // Late 410 for generation 1 MUST NOT delete u-2's generation-2 subscription!
    assert!(
        !store
            .remove_web_push_subscription_if_generation("ep-hash-1", 1)
            .await
            .unwrap()
    );
    assert!(
        store
            .web_push_subscription("ep-hash-1")
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn paused_resume_run_now_consistency_wake_backoff_and_archived_slug_reuse() {
    let store = test_store().await;
    let (auto_id, _rev_id) = stage_and_approve(&store, "u-1", "reusable-slug").await;
    let limits = AdmissionLimits {
        max_concurrent_runs: 4,
        max_concurrent_per_account: 2,
        manual_run_min_interval_ms: 1_000,
    };

    // Pause automation -> run_now must refuse with automation_state_paused (R2-M6).
    let (paused, _) = store
        .pause_automation(
            "u-1",
            &auto_id,
            None,
            "op-pause-1",
            "hash-pause-1",
            1_700_000_100_000,
        )
        .await
        .unwrap();
    assert_eq!(paused.state, AutomationState::Paused);
    let blocked = store
        .admit_manual_automation_run(&AdmitManualRunInput {
            owner_user_id: "u-1".to_owned(),
            automation_id: auto_id.clone(),
            operation_id: "op-manual-paused".to_owned(),
            request_hash: "hash-manual-paused".to_owned(),
            overlap_policy: "skip".to_owned(),
            caller_placement: None,
            limits,
            now_ms: 1_700_000_110_000,
        })
        .await
        .unwrap();
    assert!(
        matches!(blocked, AdmitRunOutcome::NotRunnable { ref reason } if reason == "automation_state_paused"),
        "paused automation must refuse manual run_now; got {blocked:?}"
    );

    // Fresh browser step-up resumes plainly Paused automation cleanly (R2-M6)!
    let ch = store
        .create_automation_approval_challenge(&CreateChallengeInput {
            automation_id: auto_id.clone(),
            owner_user_id: "u-1".to_owned(),
            kind: ChallengeKind::Challenge,
            action: ChallengeAction::ResumeCircuit,
            revision_id: None,
            expected_definition_digest: None,
            expected_context_tree_digest: None,
            expected_pause_epoch: paused.pause_epoch,
            expected_state: "paused".to_owned(),
            operation_id: "op-resume-paused".to_owned(),
            browser_session_id: Some("bsess-1".to_owned()),
            token_sha256: "tok-resume-hash".to_owned(),
            expires_at_ms: 1_700_000_500_000,
            now_ms: 1_700_000_120_000,
        })
        .await
        .unwrap();
    let resumed = store
        .consume_automation_approval_challenge(&ConsumeChallengeInput {
            challenge_id: ch.challenge_id,
            owner_user_id: "u-1".to_owned(),
            automation_id: auto_id.clone(),
            action: ChallengeAction::ResumeCircuit,
            browser_session_id: "bsess-1".to_owned(),
            token_sha256: "tok-resume-hash".to_owned(),
            operation_id: "op-resume-paused".to_owned(),
            expected_revision_id: None,
            expected_definition_digest: None,
            expected_context_tree_digest: None,
            expected_pause_epoch: paused.pause_epoch,
            next_slot_at_ms: Some(1_700_000_900_000),
            next_due_at_ms: Some(1_700_000_905_000),
            now_ms: 1_700_000_125_000,
        })
        .await
        .unwrap();
    assert_eq!(resumed.state, AutomationState::Active);
    assert_eq!(resumed.next_due_at_ms, Some(1_700_000_905_000));

    // R2-L10: earliest_automation_wake_ms(false) returns None when disabled, and
    // stopping/settling runs do NOT cause unconditional 0ms polling.
    assert_eq!(
        store.earliest_automation_wake_ms(false).await.unwrap(),
        None
    );
    assert_eq!(
        store.earliest_automation_wake_ms(true).await.unwrap(),
        Some(1_700_000_905_000)
    );
    let AdmitRunOutcome::Admitted { run, .. } = store
        .admit_manual_automation_run(&AdmitManualRunInput {
            owner_user_id: "u-1".to_owned(),
            automation_id: auto_id.clone(),
            operation_id: "op-manual-resumed".to_owned(),
            request_hash: "hash-manual-resumed".to_owned(),
            overlap_policy: "skip".to_owned(),
            caller_placement: None,
            limits,
            now_ms: 1_700_000_130_000,
        })
        .await
        .unwrap()
    else {
        panic!("resumed automation should admit manual run");
    };
    assert_eq!(
        store.earliest_automation_wake_ms(false).await.unwrap(),
        None
    );
    assert_eq!(
        store.earliest_automation_wake_ms(true).await.unwrap(),
        Some(0)
    );
    assert!(
        store
            .request_stop_automation_run(&run.id, "user_stopped", 1_700_000_135_000)
            .await
            .unwrap()
    );
    // Stopping run must NOT force Some(0) tight polling.
    assert_eq!(
        store.earliest_automation_wake_ms(true).await.unwrap(),
        Some(1_700_000_905_000)
    );

    // R2-L11: Archive frees the slug so a new Automation can reuse it cleanly.
    let arch_ch = store
        .create_automation_approval_challenge(&CreateChallengeInput {
            automation_id: auto_id.clone(),
            owner_user_id: "u-1".to_owned(),
            kind: ChallengeKind::Challenge,
            action: ChallengeAction::Archive,
            revision_id: None,
            expected_definition_digest: None,
            expected_context_tree_digest: None,
            expected_pause_epoch: resumed.pause_epoch,
            expected_state: "active".to_owned(),
            operation_id: "op-archive-1".to_owned(),
            browser_session_id: Some("bsess-1".to_owned()),
            token_sha256: "tok-archive-hash".to_owned(),
            expires_at_ms: 1_700_000_500_000,
            now_ms: 1_700_000_140_000,
        })
        .await
        .unwrap();
    let archived = store
        .consume_automation_approval_challenge(&ConsumeChallengeInput {
            challenge_id: arch_ch.challenge_id,
            owner_user_id: "u-1".to_owned(),
            automation_id: auto_id.clone(),
            action: ChallengeAction::Archive,
            browser_session_id: "bsess-1".to_owned(),
            token_sha256: "tok-archive-hash".to_owned(),
            operation_id: "op-archive-1".to_owned(),
            expected_revision_id: None,
            expected_definition_digest: None,
            expected_context_tree_digest: None,
            expected_pause_epoch: resumed.pause_epoch,
            next_slot_at_ms: None,
            next_due_at_ms: None,
            now_ms: 1_700_000_145_000,
        })
        .await
        .unwrap();
    assert_eq!(archived.state, AutomationState::Archived);

    // Re-staging the same slug creates a brand-new Automation while archived remains viewable by ID.
    let (reused_id, _) = stage_and_approve(&store, "u-1", "reusable-slug").await;
    assert_ne!(reused_id, auto_id);
    assert_eq!(
        store
            .get_automation("u-1", "reusable-slug")
            .await
            .unwrap()
            .unwrap()
            .id,
        reused_id
    );
    assert_eq!(
        store
            .get_automation("u-1", &auto_id)
            .await
            .unwrap()
            .unwrap()
            .state,
        AutomationState::Archived
    );
}

async fn run_round3_store_contract(store: &Store) {
    let limits = AdmissionLimits {
        max_concurrent_runs: 8,
        max_concurrent_per_account: 4,
        manual_run_min_interval_ms: 1_000,
    };

    // R3-H1: Settling runs must NOT be returned by list_stopping_automation_runs
    // (only by active_automation_runs_for_recovery).
    let (h1_auto, _) = stage_and_approve(store, "u-r3", "r3-settling").await;
    let AdmitRunOutcome::Admitted { run: h1_run, .. } = store
        .admit_manual_automation_run(&AdmitManualRunInput {
            owner_user_id: "u-r3".to_owned(),
            automation_id: h1_auto.clone(),
            operation_id: "op-r3-h1".to_owned(),
            request_hash: "hash-r3-h1".to_owned(),
            overlap_policy: "skip".to_owned(),
            caller_placement: None,
            limits,
            now_ms: 1_700_000_200_000,
        })
        .await
        .unwrap()
    else {
        panic!("expected h1 run admitted");
    };
    assert!(
        store
            .transition_automation_run_state(
                &h1_run.id,
                &[RunState::Admitted],
                RunState::Settling,
                1_700_000_205_000,
            )
            .await
            .unwrap()
    );
    assert!(
        !store
            .list_stopping_automation_runs(32)
            .await
            .unwrap()
            .iter()
            .any(|r| r.id == h1_run.id),
        "Settling run must never appear in list_stopping_automation_runs"
    );
    assert!(
        store
            .active_automation_runs_for_recovery()
            .await
            .unwrap()
            .iter()
            .any(|r| r.id == h1_run.id && r.state == RunState::Settling),
        "Settling run must remain visible to active_automation_runs_for_recovery"
    );
    let _ = store
        .settle_automation_run_terminal(&SettleRunInput {
            run_id: h1_run.id.clone(),
            terminal_state: RunState::Completed,
            max_consecutive_failures: 3,
            headline: Some("Settled".to_owned()),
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
            notify_category: None,
            notify_expires_at_ms: None,
            next_slot_after_completion: None,
            update_schedule_anchor: false,
            now_ms: 1_700_000_210_000,
        })
        .await
        .unwrap();

    // R3-H2: Deferring a run clears stale started_at_ms; re-claim & bind stamp fresh timestamps.
    let (h2_auto, _) = stage_and_approve(store, "u-r3", "r3-defer-clock").await;
    let AdmitRunOutcome::Admitted { run: h2_run, .. } = store
        .admit_manual_automation_run(&AdmitManualRunInput {
            owner_user_id: "u-r3".to_owned(),
            automation_id: h2_auto.clone(),
            operation_id: "op-r3-h2".to_owned(),
            request_hash: "hash-r3-h2".to_owned(),
            overlap_policy: "skip".to_owned(),
            caller_placement: None,
            limits,
            now_ms: 1_700_000_300_000,
        })
        .await
        .unwrap()
    else {
        panic!("expected h2 run admitted");
    };
    let claimed_1 = store
        .claim_admitted_run_for_dispatch(
            &h2_run.id,
            RunState::PreflightRunning,
            limits,
            1_700_000_310_000,
        )
        .await
        .unwrap()
        .expect("first claim should succeed");
    assert_eq!(claimed_1.started_at_ms, Some(1_700_000_310_000));
    assert!(
        store
            .defer_automation_run(
                &h2_run.id,
                RunState::DeferredCapacity,
                1_700_000_370_000,
                1_700_003_910_000,
                "machine_offline",
                1_700_000_311_000,
            )
            .await
            .unwrap()
    );
    assert_eq!(
        store
            .get_automation_run(&h2_run.id)
            .await
            .unwrap()
            .unwrap()
            .started_at_ms,
        None,
        "deferring must clear started_at_ms so later relaunch gets a fresh timeout budget"
    );
    assert!(
        store
            .re_admit_deferred_automation_run(&h2_run.id, limits, 60_000, 1_700_001_000_000)
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(
        store
            .get_automation_run(&h2_run.id)
            .await
            .unwrap()
            .unwrap()
            .started_at_ms,
        None
    );
    let claimed_2 = store
        .claim_admitted_run_for_dispatch(
            &h2_run.id,
            RunState::PreflightRunning,
            limits,
            1_700_001_005_000,
        )
        .await
        .unwrap()
        .expect("second claim should succeed");
    assert_eq!(claimed_2.started_at_ms, Some(1_700_001_005_000));
    store
        .insert_session(&crate::store::storage_contract_tests::session(
            "asess-r3-h2",
        ))
        .await
        .unwrap();
    assert!(
        store
            .bind_automation_run_launch(&crate::store::automations::BindRunLaunchInput {
                run_id: &h2_run.id,
                expected_pause_epoch: claimed_2.pause_epoch,
                session_id: "asess-r3-h2",
                turn_id: "aturn-r3-h2",
                worker_epoch: "epoch-r3-h2",
                command_id: "cmd-r3-h2",
                provider_generation_digest: "sha256:gen",
                target_executor_digest: "sha256:exec",
                workspace_incarnation_id: "winc-1",
                base_state_version: 0,
                now_ms: 1_700_001_010_000,
            })
            .await
            .unwrap()
    );
    assert!(
        store
            .load_restore_recovery_pins()
            .await
            .unwrap()
            .contains("asess-r3-h2")
    );
    assert_eq!(
        store
            .get_automation_run(&h2_run.id)
            .await
            .unwrap()
            .unwrap()
            .started_at_ms,
        Some(1_700_001_010_000)
    );

    // R3-H3: Queued follow-up refreshes base_state_version when predecessor commits state.
    let AdmitRunOutcome::QueuedFollowup { run: followup, .. } = store
        .admit_manual_automation_run(&AdmitManualRunInput {
            owner_user_id: "u-r3".to_owned(),
            automation_id: h2_auto.clone(),
            operation_id: "op-r3-h3-followup".to_owned(),
            request_hash: "hash-r3-h3-followup".to_owned(),
            overlap_policy: "queue_one".to_owned(),
            caller_placement: None,
            limits,
            now_ms: 1_700_001_015_000,
        })
        .await
        .unwrap()
    else {
        panic!("expected queued follow-up");
    };
    assert_eq!(followup.base_state_version, 0);
    let settled_pred = store
        .settle_automation_run_terminal(&SettleRunInput {
            run_id: h2_run.id.clone(),
            terminal_state: RunState::Completed,
            max_consecutive_failures: 3,
            headline: Some("Committed v1".to_owned()),
            summary_md: None,
            outcome_json: None,
            artifacts_json: None,
            unstructured: false,
            usage_json: None,
            error_code: None,
            error_detail: None,
            committed_state_version: Some(1),
            state_digest: Some("sha256:v1".to_owned()),
            state_disposition: Some(StateDisposition::Committed),
            notify_category: None,
            notify_expires_at_ms: None,
            next_slot_after_completion: None,
            update_schedule_anchor: false,
            now_ms: 1_700_001_020_000,
        })
        .await
        .unwrap();
    assert_eq!(
        settled_pred.promoted_followup_run_id.as_deref(),
        Some(followup.id.as_str())
    );
    let promoted = store
        .get_automation_run(&followup.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(promoted.state, RunState::Admitted);
    assert_eq!(
        promoted.base_state_version, 1,
        "promoted follow-up must carry predecessor's committed state_version"
    );
    let claimed_followup = store
        .claim_admitted_run_for_dispatch(
            &followup.id,
            RunState::PreflightRunning,
            limits,
            1_700_001_025_000,
        )
        .await
        .unwrap()
        .expect("promoted follow-up should claim cleanly");
    assert_eq!(claimed_followup.base_state_version, 1);

    // R3-M5: Pending stop fence on Machine `hawk` does NOT block claiming a new revision
    // running on healthy Machine `sparrow`.
    assert!(
        store
            .request_stop_automation_run(&followup.id, "user_stopped", 1_700_001_030_000)
            .await
            .unwrap()
    );
    let _ = store
        .settle_automation_run_terminal(&SettleRunInput {
            run_id: followup.id.clone(),
            terminal_state: RunState::Cancelled,
            max_consecutive_failures: 3,
            headline: Some("Stopped on hawk".to_owned()),
            summary_md: None,
            outcome_json: None,
            artifacts_json: None,
            unstructured: false,
            usage_json: None,
            error_code: Some("user_stopped".to_owned()),
            error_detail: None,
            committed_state_version: None,
            state_digest: None,
            state_disposition: Some(StateDisposition::Discarded),
            notify_category: None,
            notify_expires_at_ms: None,
            next_slot_after_completion: None,
            update_schedule_anchor: false,
            now_ms: 1_700_001_035_000,
        })
        .await
        .unwrap();
    // Fence on hawk remains pending!
    assert_eq!(
        store
            .list_pending_automation_fences(Some("hawk"), 10)
            .await
            .unwrap()
            .len(),
        1
    );
    // Stage & approve revision 2 on `sparrow`.
    let mut rev2_in = sample_stage_input("u-r3", "r3-defer-clock", "op-r3-m5-sparrow", "v2");
    rev2_in.existing_automation_id = Some(h2_auto.clone());
    rev2_in.execution_machine_id = "sparrow".to_owned();
    rev2_in.execution_machine_fingerprint = "sha256:fp-sparrow".to_owned();
    rev2_in.runtime_machine_id = "sparrow".to_owned();
    rev2_in.runtime_machine_fingerprint = "sha256:fp-sparrow".to_owned();
    let staged_v2 = store.stage_automation_revision(&rev2_in).await.unwrap();
    let ch_v2 = store
        .create_automation_approval_challenge(&CreateChallengeInput {
            automation_id: h2_auto.clone(),
            owner_user_id: "u-r3".to_owned(),
            kind: ChallengeKind::Challenge,
            action: ChallengeAction::Approve,
            revision_id: Some(staged_v2.revision.id.clone()),
            expected_definition_digest: Some(staged_v2.revision.definition_digest.clone()),
            expected_context_tree_digest: Some(staged_v2.revision.context_tree_digest.clone()),
            expected_pause_epoch: staged_v2.automation.pause_epoch,
            expected_state: staged_v2.automation.state.as_str().to_owned(),
            operation_id: "op-r3-m5-approve".to_owned(),
            browser_session_id: Some("bsess-1".to_owned()),
            token_sha256: "tok-r3-m5-approve".to_owned(),
            expires_at_ms: 1_700_005_000_000,
            now_ms: 1_700_001_040_000,
        })
        .await
        .unwrap();
    let _ = store
        .consume_automation_approval_challenge(&ConsumeChallengeInput {
            challenge_id: ch_v2.challenge_id,
            automation_id: h2_auto.clone(),
            owner_user_id: "u-r3".to_owned(),
            action: ChallengeAction::Approve,
            token_sha256: "tok-r3-m5-approve".to_owned(),
            browser_session_id: "bsess-1".to_owned(),
            operation_id: "op-r3-m5-approve".to_owned(),
            expected_revision_id: Some(staged_v2.revision.id.clone()),
            expected_definition_digest: Some(staged_v2.revision.definition_digest.clone()),
            expected_context_tree_digest: Some(staged_v2.revision.context_tree_digest.clone()),
            expected_pause_epoch: staged_v2.automation.pause_epoch,
            next_slot_at_ms: None,
            next_due_at_ms: None,
            now_ms: 1_700_001_045_000,
        })
        .await
        .unwrap();
    let AdmitRunOutcome::Admitted {
        run: sparrow_run, ..
    } = store
        .admit_manual_automation_run(&AdmitManualRunInput {
            owner_user_id: "u-r3".to_owned(),
            automation_id: h2_auto.clone(),
            operation_id: "op-r3-m5-run".to_owned(),
            request_hash: "hash-r3-m5-run".to_owned(),
            overlap_policy: "skip".to_owned(),
            caller_placement: None,
            limits,
            now_ms: 1_700_001_050_000,
        })
        .await
        .unwrap()
    else {
        panic!("expected sparrow run admitted");
    };
    assert_eq!(sparrow_run.execution_machine_id, "sparrow");
    let claimed_sparrow = store
        .claim_admitted_run_for_dispatch(
            &sparrow_run.id,
            RunState::PreflightRunning,
            limits,
            1_700_001_055_000,
        )
        .await
        .unwrap()
        .expect("pending fence on hawk must not block sparrow dispatch");
    assert_eq!(claimed_sparrow.execution_machine_id, "sparrow");
}

#[tokio::test]
async fn sqlite_round3_settling_defer_followup_and_machine_scoped_fences() {
    let store = test_store().await;
    run_round3_store_contract(&store).await;
}

#[tokio::test]
async fn revision_binding_enforcement_matrix() {
    run_binding_contract(&test_store().await).await;
}

async fn run_binding_contract(store: &Store) {
    use cowboy_wire::automations::{
        binding::AutomationBindingV1, capture::build_canonical_bundle,
        compute_placement_bound_definition_digest,
    };
    use serde_json::json;
    let files=std::collections::BTreeMap::from([
        ("automation.jsonc".into(),json!({
            "schema":"cowboy.automation/v1","slug":"bound","title":"Bound",
            "trigger":{"kind":"manual"},"target":{"machine":"hawk","workspace":{"mode":"context_only"}},
            "agent":{"provider":"codex","account":"acct-1","execution_profile":"read_only_offline","read_confinement":"strict_inputs"},
            "prompt":{"file":"PROMPT.md"}
        }).to_string()),
        ("PROMPT.md".into(),"Do work".into())
    ]);
    let capture = build_canonical_bundle(
        files,
        cowboy_wire::automations::spec::ValidationPolicy::default(),
    )
    .unwrap();
    let mut input = sample_stage_input("binding-owner", "bound", "binding-op", "bound");
    input.bundle_definition_digest = capture.definition_digest;
    input.context_tree_digest = capture.context_tree_digest;
    input.bundle_bytes = i64::try_from(capture.bundle_bytes).unwrap();
    input.canonical_config_json = capture.canonical_config_json;
    input.prompt_text = capture.prompt_text;
    input.context_files_json = serde_json::to_string(&capture.files).unwrap();
    input.pinned_files_json = serde_json::to_string(&capture.pinned_files).unwrap();
    let staged = store.stage_automation_revision(&input).await.unwrap();
    let id = staged.revision.id;
    let aid = staged.automation.id;
    let placement = json!({"provider_id":"codex","provider_account_id":"acct-1","execution_machine_id":"hawk","runtime_machine_id":"hawk",
        "execution_machine_fingerprint":"sha256:fp-hawk","runtime_machine_fingerprint":"sha256:fp-hawk","workspace_id":"ws-main","workspace_canonical_path":"/srv/workspace",
        "pinned_runtime_id":null,"pinned_exec_sha256":null});
    let payload = json!({"schema":1,"owner_user_id":"binding-owner","automation_id":aid,"revision_id":id,"agent_id":"g","agent_revision":1,
        "runtime":"codex","backend_id":"codex.openai","account_id":"acct-1","placement":placement,"model":null,"effort":null,"preset":null,
        "tools":[],"mcp_bindings":[],"skills":[],"constraints":{},"execution_profile":"read_only_offline","read_confinement":"strict_inputs","session_mode":"fresh_isolated"});
    let agent = json!({"runtime":"codex","backend_id":"codex.openai","account_id":"acct-1","placement":placement,"model":null,"effort":null,"override_policy":{},
        "tools":[],"mcp_bindings":[],"skills":[],"budgets":{},"concurrency":1,"roles":[],"unattended_eligible":true});
    let legacy = compute_placement_bound_definition_digest(
        &input.bundle_definition_digest,
        &input.context_tree_digest,
        &serde_json::from_value(placement).unwrap(),
    );
    let (snapshot, def) = AutomationBindingV1::parse(&payload.to_string())
        .unwrap()
        .digests(&legacy)
        .unwrap();
    let insert = format!(
        "INSERT INTO automation_revision_bindings(revision_id,owner_user_id,snapshot_id,digest_version,snapshot_digest) VALUES ('{id}','binding-owner','snap',2,'{snapshot}')"
    );
    for sql in [
        "INSERT INTO agents VALUES ('binding-owner','g','Agent',FALSE,1,NULL)".to_owned(),
        format!("INSERT INTO agent_revisions VALUES ('binding-owner','g',1,1,'{agent}')"),
        format!(
            "INSERT INTO binding_snapshots VALUES ('binding-owner','snap','g',1,1,'{payload}','{snapshot}')"
        ),
        insert.clone(),
    ] {
        store.execute_for_test(&sql).await.unwrap();
    }
    assert!(super::binding_refused(
        &store.executable_automation_revision(&id).await.unwrap_err()
    ));
    store
        .execute_for_test(&format!(
            "UPDATE automation_revisions SET definition_digest='{def}' WHERE id='{id}'"
        ))
        .await
        .unwrap();
    store
        .executable_automation_revision(&id)
        .await
        .unwrap()
        .unwrap();
    store
        .execute_for_test(
            "UPDATE agents SET current_revision=2 WHERE owner_user_id='binding-owner'",
        )
        .await
        .unwrap();
    store
        .executable_automation_revision(&id)
        .await
        .unwrap()
        .unwrap();
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let owner = "binding-owner";
    let slug = "bound";
    let op_approve = format!("op-approve-{slug}-{nonce}");
    let tok_sha = format!("tok-sha-{slug}-{nonce}");
    let challenge = store
        .create_automation_approval_challenge(&CreateChallengeInput {
            automation_id: aid.clone(),
            owner_user_id: owner.to_owned(),
            kind: ChallengeKind::Challenge,
            action: ChallengeAction::Approve,
            revision_id: Some(id.clone()),
            expected_definition_digest: Some(def.clone()),
            expected_context_tree_digest: Some(staged.revision.context_tree_digest.clone()),
            expected_pause_epoch: staged.automation.pause_epoch,
            expected_state: staged.automation.state.as_str().to_owned(),
            operation_id: op_approve.clone(),
            browser_session_id: Some("bsess-1".to_owned()),
            token_sha256: tok_sha.clone(),
            expires_at_ms: 1_700_000_600_000,
            now_ms: 1_700_000_000_100,
        })
        .await
        .unwrap();
    store
        .execute_for_test(
            "UPDATE binding_snapshots SET payload='{}' WHERE owner_user_id='binding-owner'",
        )
        .await
        .unwrap();
    let failure = store
        .consume_automation_approval_challenge(&ConsumeChallengeInput {
            challenge_id: challenge.challenge_id,
            automation_id: aid.clone(),
            owner_user_id: owner.to_owned(),
            action: ChallengeAction::Approve,
            token_sha256: tok_sha,
            browser_session_id: "bsess-1".to_owned(),
            operation_id: op_approve,
            expected_revision_id: Some(id.clone()),
            expected_definition_digest: Some(def.clone()),
            expected_context_tree_digest: Some(staged.revision.context_tree_digest.clone()),
            expected_pause_epoch: staged.automation.pause_epoch,
            next_slot_at_ms: Some(1_700_000_300_000),
            next_due_at_ms: Some(1_700_000_305_000),
            now_ms: 1_700_000_000_200,
        })
        .await
        .unwrap_err();
    assert!(super::binding_refused(&failure));
    assert_eq!(
        store
            .get_automation_revision(&id)
            .await
            .unwrap()
            .unwrap()
            .approval_status,
        ApprovalStatus::Pending
    );
    assert!(super::binding_refused(
        &store.executable_automation_revision(&id).await.unwrap_err()
    ));
    store
        .execute_for_test(&format!(
            "UPDATE binding_snapshots SET payload='{payload}' WHERE owner_user_id='binding-owner'"
        ))
        .await
        .unwrap();
    store
        .execute_for_test(&format!(
            "DELETE FROM automation_revision_bindings WHERE revision_id='{id}'"
        ))
        .await
        .unwrap();
    assert!(super::binding_refused(
        &store.executable_automation_revision(&id).await.unwrap_err()
    ));
    store.execute_for_test(&insert).await.unwrap();
    store
        .execute_for_test(&format!(
            "UPDATE automations SET pending_revision_id=NULL WHERE id='{aid}'"
        ))
        .await
        .unwrap();
    store
        .execute_for_test(&format!("DELETE FROM automation_revisions WHERE id='{id}'"))
        .await
        .unwrap();
    assert!(
        store
            .automation_binding("binding-owner", &id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .binding_snapshot("binding-owner", "snap")
            .await
            .unwrap()
            .is_some()
    );

    // Exercise the actual transactional writer against the same R2 evidence.
    store
        .execute_for_test(
            "UPDATE agents SET current_revision=1 WHERE owner_user_id='binding-owner'",
        )
        .await
        .unwrap();
    input.existing_automation_id = Some(aid);
    input.operation_id = "bound-stage-new".into();
    input.request_hash = "bound-stage-hash".into();
    input.definition_digest = legacy;
    assert!(store.stage_bound_automation(&input, "g", 2).await.is_err());
    let written = store.stage_bound_automation(&input, "g", 1).await.unwrap();
    assert!(written.revision.definition_digest.starts_with("v2:sha256:"));
    let binding = store
        .automation_binding(owner, &written.revision.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(binding.agent_id, "g");
    assert_eq!(binding.agent_revision, 1);
    assert!(
        store
            .executable_automation_revision(&written.revision.id)
            .await
            .unwrap()
            .is_some()
    );
    let replay = store.stage_bound_automation(&input, "g", 1).await.unwrap();
    assert!(replay.replayed);
    assert_eq!(written.revision.id, replay.revision.id);

    // A reusable interactive Agent can carry a preset, but its R2 revision
    // must still verify with exactly the approved placement and no preset.
    let mut interactive = store.agent(owner, "g").await.unwrap().unwrap().definition;
    interactive.placement.clear();
    interactive.model = json!("interactive-model");
    interactive.effort = json!("high");
    interactive
        .override_policy
        .insert("preset".into(), json!("codex/example"));
    let agent_id = store
        .create_agent(owner, "Interactive", &interactive, None)
        .await
        .unwrap();
    input.operation_id = "interactive-stage".into();
    input.request_hash = "interactive-hash".into();
    let staged = store
        .stage_bound_automation(&input, &agent_id, 1)
        .await
        .unwrap();
    let head = staged.revision.id;
    let evidence = store
        .automation_binding(owner, &head)
        .await
        .unwrap()
        .unwrap();
    let projected = store
        .agent_revision(owner, &agent_id, evidence.agent_revision)
        .await
        .unwrap()
        .unwrap();
    assert!(
        projected.model.is_null()
            && projected.effort.is_null()
            && projected.override_policy.is_empty()
    );
    assert_eq!(projected.placement["workspace_id"], "ws-main");
    assert_eq!(
        store.automation_agent_source(owner, &head).await.unwrap(),
        Some((agent_id.clone(), 1))
    );
    assert_eq!(
        store
            .agent(owner, &agent_id)
            .await
            .unwrap()
            .unwrap()
            .definition,
        interactive
    );
    interactive.effort = json!("low");
    store
        .revise_agent(owner, &agent_id, 1, "Interactive", &interactive, false)
        .await
        .unwrap();
    let targets = store
        .automation_agent_targets(owner, &agent_id)
        .await
        .unwrap();
    assert_eq!(targets, vec![(staged.automation.id, head.clone())]);
    assert!(
        store
            .revise_agent_with_automations(owner, &agent_id, 2, "Interactive", &interactive, &[])
            .await
            .is_err()
    );

    interactive.account_id = "acct-2".into();
    input.operation_id = "agent-binding-only".into();
    input.request_hash = "agent-binding-only-hash".into();
    input.provider_account_id = Some("acct-2".into());
    let mut files: std::collections::BTreeMap<String, String> =
        serde_json::from_str(&input.context_files_json).unwrap();
    let cfg = files.get_mut("automation.jsonc").unwrap();
    *cfg = cfg.replace("acct-1", "acct-2");
    let bundle = build_canonical_bundle(
        files,
        cowboy_wire::automations::spec::ValidationPolicy::default(),
    )
    .unwrap();
    input.bundle_definition_digest = bundle.definition_digest;
    input.context_tree_digest = bundle.context_tree_digest;
    input.context_files_json = serde_json::to_string(&bundle.files).unwrap();
    input.canonical_config_json = bundle.canonical_config_json;
    input.pinned_files_json = serde_json::to_string(&bundle.pinned_files).unwrap();
    let mut placement = projected.placement;
    placement.insert("provider_account_id".into(), json!("acct-2"));
    input.definition_digest = compute_placement_bound_definition_digest(
        &input.bundle_definition_digest,
        &input.context_tree_digest,
        &serde_json::from_value(json!(placement)).unwrap(),
    );
    let mut plan = super::Restage {
        head: head.clone(),
        input,
    };
    plan.input.max_owner_bytes = 0;
    assert!(
        store
            .revise_agent_with_automations(
                owner,
                &agent_id,
                2,
                "Interactive",
                &interactive,
                std::slice::from_ref(&plan)
            )
            .await
            .is_err()
    );
    assert_eq!(
        store
            .agent(owner, &agent_id)
            .await
            .unwrap()
            .unwrap()
            .current_revision,
        2
    );
    plan.input.max_owner_bytes = 32 * 1024 * 1024;
    let ids = store
        .revise_agent_with_automations(owner, &agent_id, 2, "Interactive", &interactive, &[plan])
        .await
        .unwrap();
    assert_eq!(ids.len(), 1);
    assert_eq!(
        store.automation_agent_source(owner, &ids[0]).await.unwrap(),
        Some((agent_id, 3))
    );
    for (id, account) in [(&head, "acct-1"), (&ids[0], "acct-2")] {
        let rev = store
            .executable_automation_revision(id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(rev.provider_account_id.as_deref(), Some(account));
        assert_eq!(rev.prompt_text, "Do work");
    }
}
