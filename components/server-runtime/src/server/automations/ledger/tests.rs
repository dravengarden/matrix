//! Automations over their real Pack. No test starts a session or a worker.
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::server::AppState;
use crate::server::automations::now_ms;
use crate::server::capability_exposure::test_support::{Fixture, OWNER_ID};
use crate::server::home_admission_http::Automations;
use crate::server::peer_notices::tests::fixture;
use crate::store::automations::fixtures::{NOW, agent, stage_input};
use crate::store::automations::{
    AdmissionLimits, AdmitManualRunInput, AdmitRunOutcome, ApprovalStatus, BindRunLaunchInput,
    ClaimScheduledSlotInput, MarkSeenOutcome, RecordRunReportInput, RunState, SettleRunInput,
    StageRevisionInput, StageRevisionResult,
};

const LIMITS: AdmissionLimits = AdmissionLimits {
    max_concurrent_runs: 4,
    max_concurrent_per_account: 1,
    manual_run_min_interval_ms: 60_000,
};

pub(in crate::server) async fn rig() -> (Fixture, Automations) {
    let fixture = fixture().await;
    let home = Automations::install(&fixture.state).await;
    (fixture, home)
}

pub(in crate::server) fn ledger(state: &AppState) -> &Ledger {
    state.automations.ledger().unwrap()
}

fn manual() -> Value {
    json!({"kind": "manual"})
}

/// What the approval page sends for a staged revision.
fn approval(staged: &StageRevisionResult) -> CreateChallengeInput {
    let (automation, revision) = (&staged.automation, &staged.revision);
    CreateChallengeInput {
        automation_id: automation.id.clone(),
        owner_user_id: automation.owner_user_id.clone(),
        kind: ChallengeKind::Challenge,
        action: ChallengeAction::Approve,
        revision_id: Some(revision.id.clone()),
        expected_definition_digest: Some(revision.definition_digest.clone()),
        expected_context_tree_digest: Some(revision.context_tree_digest.clone()),
        expected_pause_epoch: automation.pause_epoch,
        expected_state: automation.state.as_str().into(),
        operation_id: format!("approve-{}", revision.id),
        browser_session_id: Some("browser".into()),
        token_sha256: format!("token-{}", revision.id),
        expires_at_ms: NOW + 60_000,
        now_ms: NOW,
    }
}

fn consent(challenge: &ApprovalChallengeRecord, next: Option<(i64, i64)>) -> ConsumeChallengeInput {
    let revision = challenge.revision_id.clone();
    ConsumeChallengeInput {
        challenge_id: challenge.challenge_id.clone(),
        automation_id: challenge.automation_id.clone(),
        owner_user_id: challenge.owner_user_id.clone(),
        action: challenge.action,
        token_sha256: format!("token-{}", revision.as_deref().unwrap_or_default()),
        browser_session_id: "browser".into(),
        operation_id: challenge.operation_id.clone(),
        expected_revision_id: revision,
        expected_definition_digest: challenge.expected_definition_digest.clone(),
        expected_context_tree_digest: challenge.expected_context_tree_digest.clone(),
        expected_pause_epoch: challenge.expected_pause_epoch,
        next_slot_at_ms: next.map(|next| next.0),
        next_due_at_ms: next.map(|next| next.1),
        now_ms: NOW + 1,
    }
}

async fn approve(
    ledger: &Ledger,
    staged: &StageRevisionResult,
    next: Option<(i64, i64)>,
) -> Result<AutomationRecord> {
    let challenge = ledger
        .create_automation_approval_challenge(&approval(staged))
        .await?;
    ledger
        .consume_automation_approval_challenge(&consent(&challenge, next))
        .await
}

/// Take a decision as its owner would on the approval page.
pub(in crate::server) async fn decide(
    ledger: &Ledger,
    automation: &str,
    action: ChallengeAction,
) -> Result<AutomationRecord> {
    let automation = ledger.get_automation_by_id(automation).await?;
    let automation = automation.context("no automation")?;
    let head = automation.pending_revision_id.as_ref();
    let head = head.or(automation.active_revision_id.as_ref());
    let revision = ledger.get_automation_revision(head.context("no revision")?);
    let staged = StageRevisionResult {
        revision: revision.await?.context("no revision")?,
        automation,
        replayed: false,
    };
    let input = CreateChallengeInput {
        action,
        ..approval(&staged)
    };
    let challenge = ledger.create_automation_approval_challenge(&input).await?;
    let consent = consent(&challenge, None);
    ledger.consume_automation_approval_challenge(&consent).await
}

fn run_now(automation: &str, operation: &str) -> AdmitManualRunInput {
    AdmitManualRunInput {
        automation_id: automation.into(),
        owner_user_id: OWNER_ID.into(),
        operation_id: operation.into(),
        request_hash: operation.into(),
        overlap_policy: "skip".into(),
        caller_placement: None,
        limits: LIMITS,
        now_ms: NOW + 10,
    }
}

/// Ask for a run by hand.
pub(in crate::server) async fn admit(
    ledger: &Ledger,
    automation: &str,
    operation: &str,
) -> Result<AdmitRunOutcome> {
    let input = run_now(automation, operation);
    ledger.admit_manual_automation_run(&input).await
}

pub(in crate::server) fn settle(run: &str, state: RunState) -> SettleRunInput {
    SettleRunInput {
        run_id: run.into(),
        terminal_state: state,
        max_consecutive_failures: 5,
        headline: None,
        summary_md: None,
        outcome_json: None,
        artifacts_json: None,
        unstructured: false,
        usage_json: Some("{\"tokens\":1}".into()),
        error_code: None,
        error_detail: None,
        committed_state_version: None,
        state_digest: None,
        state_disposition: None,
        notify_category: Some("completed".into()),
        notify_expires_at_ms: Some(i64::MAX),
        next_slot_after_completion: None,
        update_schedule_anchor: false,
        now_ms: NOW + 40,
    }
}

pub(in crate::server) fn admitted(outcome: AdmitRunOutcome) -> AutomationRunRecord {
    match outcome {
        AdmitRunOutcome::Admitted { run, .. } => run,
        other => panic!("{other:?}"),
    }
}

/// An approved automation with a run that is ready to send its prompt.
pub(in crate::server) async fn prepared(ledger: &Ledger, slug: &str) -> String {
    let input = stage_input(OWNER_ID, slug, slug, &manual());
    let staged = ledger.stage_automation_revision(&input).await.unwrap();
    approve(ledger, &staged, None).await.unwrap();
    let limits = AdmissionLimits {
        max_concurrent_per_account: 9,
        ..LIMITS
    };
    let run = AdmitManualRunInput {
        limits,
        ..run_now(&staged.automation.id, &format!("run-{slug}"))
    };
    let run = admitted(ledger.admit_manual_automation_run(&run).await.unwrap());
    let claimed = ledger.claim_admitted_run_for_dispatch(&run.id, limits, NOW + 11);
    assert!(claimed.await.unwrap().is_some());
    run.id
}

async fn until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    for _ in 0..1_000 {
        if done().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("timed out waiting for {what}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_revision_is_staged_approved_and_runs_on_its_schedule() {
    let (fixture, home) = rig().await;
    let ledger = ledger(&fixture.state);
    let input = stage_input(OWNER_ID, "daily", "stage", &manual());
    let staged = ledger.stage_automation_revision(&input).await.unwrap();
    assert_eq!(staged.revision.approval_status, ApprovalStatus::Pending);
    let again = ledger.stage_automation_revision(&input).await.unwrap();
    assert!(again.replayed && again.revision.id == staged.revision.id);
    let other = StageRevisionInput {
        request_hash: "other".into(),
        ..input.clone()
    };
    let conflict = ledger.stage_automation_revision(&other).await.unwrap_err();
    assert!(conflict.to_string().starts_with("operation_id_conflict"));
    let id = staged.automation.id.as_str();
    let early = admit(ledger, id, "early");
    assert!(matches!(
        early.await.unwrap(),
        AdmitRunOutcome::NotRunnable { .. }
    ));

    // A token is for one browser and one use.
    let challenge = ledger
        .create_automation_approval_challenge(&approval(&staged))
        .await
        .unwrap();
    let slot = (NOW + 100, NOW + 105);
    let good = consent(&challenge, Some(slot));
    let foreign = ConsumeChallengeInput {
        browser_session_id: "another".into(),
        ..good.clone()
    };
    let refused = ledger.consume_automation_approval_challenge(&foreign).await;
    assert!(refused.is_err());
    let active = ledger.consume_automation_approval_challenge(&good).await;
    let active = active.unwrap();
    assert_eq!(active.state, AutomationState::Active);
    assert_eq!(active.active_revision_id, Some(staged.revision.id.clone()));
    let used = ledger.consume_automation_approval_challenge(&good).await;
    assert!(used.is_err());

    assert!(ledger.due_automations(NOW, 32).await.unwrap().is_empty());
    let due = ledger.due_automations(slot.1, 32).await.unwrap();
    assert_eq!(due.len(), 1);
    let claim = ClaimScheduledSlotInput {
        automation_id: id.into(),
        expected_revision_id: staged.revision.id.clone(),
        expected_pause_epoch: active.pause_epoch,
        expected_next_slot_at_ms: slot.0,
        expected_next_due_at_ms: slot.1,
        nominal_slot_ms: slot.0,
        due_at_ms: slot.1,
        next_slot_at_ms: None,
        next_due_at_ms: None,
        next_slot_on_skip: None,
        overlap_policy: "skip".into(),
        limits: LIMITS,
        now_ms: slot.1,
    };
    let run = admitted(
        ledger
            .claim_scheduled_automation_slot(&claim)
            .await
            .unwrap(),
    );
    let twice = ledger.claim_scheduled_automation_slot(&claim).await;
    assert!(matches!(twice.unwrap(), AdmitRunOutcome::StaleSnapshot));

    // The other automation's run counts towards the Account's limit.
    let second = stage_input(OWNER_ID, "second", "stage-2", &manual());
    let second = ledger.stage_automation_revision(&second).await.unwrap();
    approve(ledger, &second, None).await.unwrap();
    let waits = admit(ledger, &second.automation.id, "now");
    assert!(matches!(
        waits.await.unwrap(),
        AdmitRunOutcome::DeferredCapacity { .. }
    ));
    let replayed = admit(ledger, &second.automation.id, "now");
    assert!(matches!(
        replayed.await.unwrap(),
        AdmitRunOutcome::Replayed { .. }
    ));

    let claimed = ledger.claim_admitted_run_for_dispatch(&run.id, LIMITS, NOW + 200);
    assert!(claimed.await.unwrap().is_some());
    assert!(
        ledger
            .start_automation_run(&run.id, NOW + 200)
            .await
            .unwrap()
    );
    assert!(
        !ledger
            .start_automation_run(&run.id, NOW + 200)
            .await
            .unwrap()
    );
    fixture.add("session", "codex", false).await;
    let bind = BindRunLaunchInput {
        run_id: &run.id,
        expected_pause_epoch: active.pause_epoch,
        session_id: "session",
        turn_id: "turn",
        worker_epoch: "epoch",
        command_id: "command",
        provider_generation_digest: "generation",
        target_executor_digest: "",
        workspace_incarnation_id: "",
        base_state_version: 0,
        now_ms: NOW + 201,
    };
    assert!(ledger.bind_automation_run_launch(&bind).await.unwrap());
    let mut report = RecordRunReportInput {
        run_id: &run.id,
        turn_id: "another",
        headline: "Done",
        summary_md: Some("All good"),
        outcome_json: "{}",
        artifacts_json: None,
        now_ms: NOW + 202,
    };
    assert!(!ledger.record_automation_run_report(&report).await.unwrap());
    report.turn_id = "turn";
    assert!(ledger.record_automation_run_report(&report).await.unwrap());
    let ended = settle(&run.id, RunState::Completed);
    assert!(
        ledger
            .settle_automation_run_terminal(&ended)
            .await
            .unwrap()
            .settled
    );
    let once = ledger.settle_automation_run_terminal(&ended).await.unwrap();
    assert!(!once.settled);
    let run = ledger.get_automation_run_by_session("session").await;
    let run = run.unwrap().unwrap();
    assert_eq!(run.headline.as_deref(), Some("Done"));
    assert_eq!(run.summary_md.as_deref(), Some("All good"));
    assert_eq!(run.usage_json.as_deref(), Some("{\"tokens\":1}"));

    let triage = ledger.list_automation_triage_runs(OWNER_ID, true, 9).await;
    assert_eq!(triage.unwrap()[0].run.id, run.id);
    let foreign = ledger.mark_automation_run_seen("u2", id, &run.id, NOW + 300);
    assert!(matches!(foreign.await.unwrap(), MarkSeenOutcome::NotFound));
    let seen = ledger.mark_automation_run_seen(OWNER_ID, id, &run.id, NOW + 300);
    assert!(matches!(seen.await.unwrap(), MarkSeenOutcome::Marked));
    let triage = ledger.list_automation_triage_runs(OWNER_ID, true, 9).await;
    assert!(triage.unwrap().is_empty());
    assert!(
        ledger
            .list_automations("u2", true)
            .await
            .unwrap()
            .is_empty()
    );
    home.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_grant_neither_runs_nor_starves_the_others() {
    let (fixture, home) = rig().await;
    let ledger = ledger(&fixture.state);
    let due = Some((1, 1));
    // The host's own policy refuses these Providers without a pinned Machine.
    for provider in ["claude-code", "antigravity"] {
        assert!(!ledger.automation_placed(provider, "hawk"));
        let input = StageRevisionInput {
            provider_id: provider.into(),
            ..stage_input(OWNER_ID, provider, provider, &manual())
        };
        let staged = ledger.stage_automation_revision(&input).await.unwrap();
        let refused = approve(ledger, &staged, due).await.unwrap_err();
        assert!(binding_refused(&refused), "{refused}");
    }
    for slug in ["first", "second", "third"] {
        let input = stage_input(OWNER_ID, slug, slug, &manual());
        let staged = ledger.stage_automation_revision(&input).await.unwrap();
        approve(ledger, &staged, due).await.unwrap();
        if slug == "third" {
            break;
        }
        // Text that is not what was approved. The digest no longer covers it.
        let (revision, _) = ledger
            .find_revision(&staged.revision.id)
            .await
            .unwrap()
            .unwrap();
        let mut body = json!(RevisionBody {
            canonical_config_json: revision.canonical_config_json,
            prompt_text: revision.prompt_text,
            context_files_json: revision.context_files_json,
            pinned_files_json: revision.pinned_files_json,
            binding: None,
        });
        body["binding"] = json!(BindingCopy {
            payload: "{}".into(),
            digest: "sha256:0".into(),
            agent_id: "g".into(),
            agent_revision: 1,
            source: 1,
            agent: agent(),
        });
        ledger.put_body(&revision.id, body).await.unwrap();
    }
    let due = ledger.due_automations(NOW, 1).await.unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].slug, "third");
    home.close().await;
}

/// The Agent edit and the revision staged for it are two commits. Stop between
/// them, as a crash would.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_crash_before_the_agent_is_saved_leaves_the_approved_revision_running() {
    let (fixture, home) = rig().await;
    let state = &fixture.state;
    let ledger = ledger(state);
    let store = state.store.clone().unwrap();
    let whole = agent();
    let id = store.create_agent(OWNER_ID, "Agent", &whole, None).await;
    let id = id.unwrap();
    let input = stage_input(OWNER_ID, "bound", "stage", &manual());
    let staged = ledger.stage_bound_automation(&input, &id, 1).await.unwrap();
    let slot = (NOW + 100, NOW + 105);
    approve(ledger, &staged, Some(slot)).await.unwrap();
    let (automation, approved) = (&staged.automation.id, &staged.revision.id);
    let in_use = store
        .revise_agent(OWNER_ID, &id, 1, "Agent", &agent(), true)
        .await;
    assert_eq!(in_use.unwrap_err().to_string(), "agent_in_use");

    let mut changed = agent();
    changed.effort = json!("low");
    let plan = |operation: &str, head: &str| Restage {
        head: head.into(),
        input: StageRevisionInput {
            existing_automation_id: Some(automation.clone()),
            ..stage_input(OWNER_ID, "bound", operation, &manual())
        },
    };
    let from = || Rebind {
        source: &id,
        selected: None,
        expected: None,
    };
    let plans = [plan("edit", approved)];
    let reached = tokio::sync::Notify::new();
    let to = (id.as_str(), 2, &changed);
    let edit = ledger.restage(OWNER_ID, from(), to, &plans, async |_, _| {
        reached.notify_one();
        std::future::pending::<Result<()>>().await
    });
    tokio::select! {
        done = edit => panic!("{:?}", done.err()),
        () = reached.notified() => {}
    }

    // The next start tells the owner. The approved revision keeps running.
    let ledger = Ledger::open(home.service(), store.clone()).await.unwrap();
    let found = ledger.get_automation(OWNER_ID, automation).await;
    let found = found.unwrap().unwrap();
    assert_eq!(found.restage_reason.as_deref(), Some(NEVER_SAVED));
    assert_eq!(found.state, AutomationState::Active);
    assert_eq!(found.active_revision_id.as_ref(), Some(approved));
    let orphan = found.pending_revision_id.clone().unwrap();
    assert_ne!(&orphan, approved);
    let due = ledger.due_automations(slot.1, 32).await.unwrap();
    assert_eq!(due.len(), 1);
    let run = admit(&ledger, automation, "now");
    assert_eq!(&admitted(run.await.unwrap()).revision_id, approved);

    // Nobody can approve what the Agent never became.
    let revision = ledger.get_automation_revision(&orphan).await;
    let lost = StageRevisionResult {
        automation: found,
        revision: revision.unwrap().unwrap(),
        replayed: false,
    };
    let lost = approval(&lost);
    let refused = ledger.create_automation_approval_challenge(&lost).await;
    let refused = refused.unwrap_err();
    assert!(refused.to_string().contains(NEVER_SAVED), "{refused}");

    // A failed edit leaves nothing behind, and a complete one clears the mark.
    let plans = [plan("failed", &orphan)];
    let failed = ledger.restage(OWNER_ID, from(), to, &plans, async |_, _| {
        anyhow::bail!("agent_conflict") as Result<()>
    });
    assert!(failed.await.is_err());
    let after = ledger.get_automation(OWNER_ID, automation).await;
    let after = after.unwrap().unwrap();
    assert_eq!(after.pending_revision_id.as_ref(), Some(&orphan));
    let plans = [plan("complete", &orphan)];
    let done = ledger.restage(OWNER_ID, from(), to, &plans, async |private, staged| {
        store
            .revise_bound_agent(OWNER_ID, &id, 1, "Agent", &changed, &private)
            .await?;
        Ok(staged)
    });
    let staged = done.await.unwrap();
    let after = ledger.get_automation(OWNER_ID, automation).await;
    let after = after.unwrap().unwrap();
    assert_eq!(after.pending_revision_id.as_ref(), staged.first());
    assert_eq!(after.restage_reason, None);
    assert_eq!(after.active_revision_id.as_ref(), Some(approved));
    home.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prompt_is_sent_once_and_never_after_a_restart() {
    let (first, home) = rig().await;
    let old = ledger(&first.state);
    let run = prepared(old, "waiting").await;
    let sent = Arc::new(AtomicUsize::new(0));
    let launch = |state: &AppState, run: &str| {
        let sent = sent.clone();
        let start = Box::new(move || {
            sent.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok(()) }) as BoxFuture<'static, _>
        });
        state.automations.launches.lock().insert(run.into(), start);
    };
    launch(&first.state, &run);
    assert!(old.start_automation_run(&run, NOW + 20).await.unwrap());

    // The Controller stops before the prompt's turn. The next one has nothing
    // to send for it, and leaves the run to the scheduler.
    let second = fixture().await;
    let state = &second.state;
    let (home, stop) = home.restart(state).await;
    let effect = format!("{run}:start");
    until("the refusal", async || {
        home.effect(&effect)
            .is_some_and(|(outcome, _)| outcome == "NotApplied")
    })
    .await;
    assert_eq!(home.effect(&effect).unwrap().1, 1);
    assert_eq!(sent.load(Ordering::SeqCst), 0);
    let ledger = ledger(state);
    let orphan = ledger.get_automation_run(&run).await.unwrap().unwrap();
    assert_eq!(orphan.state, RunState::SessionStarting);
    assert!(orphan.session_id.is_none());

    let run = prepared(ledger, "live").await;
    launch(state, &run);
    assert!(ledger.start_automation_run(&run, NOW + 20).await.unwrap());
    let effect = format!("{run}:start");
    until("the prompt", async || {
        home.effect(&effect)
            .is_some_and(|(outcome, _)| outcome == "Applied")
    })
    .await;
    assert_eq!(sent.load(Ordering::SeqCst), 1);
    assert_eq!(home.effect(&effect).unwrap().1, 1);
    stop.send_replace(true);
    home.close().await;
}

/// Fails if `work` waits for something that is never released.
async fn soon<T>(work: impl Future<Output = T>) -> T {
    let limit = Duration::from_secs(20);
    tokio::time::timeout(limit, work).await.expect("blocked")
}

async fn write_store(ledger: &Ledger, key: &str) {
    let sql = format!("INSERT INTO settings(key,value,updated_at_ms) VALUES('{key}','1',1)");
    ledger.store.execute_for_test(&sql).await.unwrap();
}

/// The lock orders decisions only: neither the Store nor a run that is under
/// way waits for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_lock_delays_only_other_decisions() {
    let (fixture, home) = rig().await;
    let ledger = ledger(&fixture.state);
    let run = prepared(ledger, "running").await;
    let held = ledger.lock().await;

    let input = stage_input(OWNER_ID, "next", "next", &manual());
    let mut stage = std::pin::pin!(ledger.stage_automation_revision(&input));
    let early = tokio::time::timeout(Duration::from_millis(200), stage.as_mut()).await;
    assert!(early.is_err());

    soon(write_store(ledger, "beside-a-decision")).await;
    let end = settle(&run, RunState::Completed);
    soon(ledger.settle_automation_run_terminal(&end))
        .await
        .unwrap();
    let ended = soon(ledger.get_automation_run(&run)).await.unwrap();
    assert_eq!(ended.unwrap().state, RunState::Completed);

    drop(held);
    soon(stage).await.unwrap();
    home.close().await;
}

/// While a prompt is on its way, decisions and the Store go on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_prompt_holds_neither_the_lock_nor_the_store() {
    let (_first, home) = rig().await;
    let second = fixture().await;
    let state = &second.state;
    let (home, stop) = home.restart(state).await;
    let ledger = ledger(state);
    let run = prepared(ledger, "slow").await;
    let (sending, mut sent) = tokio::sync::oneshot::channel();
    let (answer, answered) = tokio::sync::oneshot::channel::<()>();
    let start = Box::new(move || {
        Box::pin(async move {
            sending.send(()).unwrap();
            answered.await.unwrap();
            Ok(())
        }) as BoxFuture<'static, _>
    });
    state.automations.launches.lock().insert(run.clone(), start);
    assert!(ledger.start_automation_run(&run, NOW + 20).await.unwrap());
    soon(&mut sent).await.unwrap();

    // Staging, approval, admission and dispatch of another automation, and
    // the check an Agent edit makes, all take the lock.
    let other = soon(prepared(ledger, "other")).await;
    assert_ne!(other, run);
    drop(soon(ledger.agent_use(OWNER_ID, "agt-none")).await.unwrap());
    soon(write_store(ledger, "beside-a-prompt")).await;
    let effect = format!("{run}:start");
    assert_eq!(home.effect(&effect).unwrap().0, "Unknown");

    answer.send(()).unwrap();
    until("the answer", async || {
        home.effect(&effect)
            .is_some_and(|(outcome, _)| outcome == "Applied")
    })
    .await;
    assert_eq!(home.effect(&effect).unwrap().1, 1);
    stop.send_replace(true);
    home.close().await;
}

/// Downtime over many slots: the scheduler of the next start runs at most one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missed_slots_run_at_most_once() {
    let (fixture, home) = rig().await;
    let state = &fixture.state;
    let ledger = ledger(state);
    let enabled = crate::config::check_text(
        crate::config::Scope::Service,
        "schema = 1\n[automations]\nenabled = true\n",
        None,
    );
    state.service_config.reload(&enabled).unwrap();
    let hour = 3_600_000;
    // The slots follow the approval at `NOW + 1`. Half an hour after one, none
    // is recent enough to count as on time.
    let real = super::super::now_ms();
    let now = real - (real - NOW - 1).rem_euclid(hour) + hour / 2;
    let missed = now - 48 * hour;
    for (slug, misfire) in [
        ("skip", json!({"policy": "skip"})),
        ("once", json!({"policy": "run_once_within", "window": "7d"})),
    ] {
        let trigger = json!({"kind": "interval", "every": "1h", "misfire": misfire});
        let input = stage_input(OWNER_ID, slug, slug, &trigger);
        let staged = ledger.stage_automation_revision(&input).await.unwrap();
        approve(ledger, &staged, Some((missed, missed)))
            .await
            .unwrap();
    }
    for _ in 0..3 {
        super::super::engine::tick(state, ledger, now, now).await;
    }
    for (slug, expected) in [("skip", 0), ("once", 1)] {
        let automation = ledger.get_automation(OWNER_ID, slug).await;
        let automation = automation.unwrap().unwrap();
        assert!(automation.next_due_at_ms.unwrap() > now, "{slug}");
        let runs = ledger.list_automation_runs(&automation.id, 50).await;
        let runs = runs.unwrap();
        assert_eq!(runs.len(), expected, "{slug}");
        assert!(runs.iter().all(|run| run.session_id.is_none()));
    }
    assert!(state.automations.launches.lock().is_empty());
    home.close().await;
}

/// An automation of an earlier release that has no actor would be missing
/// without a word. So none is offered, and the owner is told why.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn automations_stay_off_while_an_old_one_has_no_actor() {
    let (first, home) = rig().await;
    let moved = stage_input(OWNER_ID, "moved", "stage", &manual());
    let moved = ledger(&first.state).stage_automation_revision(&moved);
    let moved = moved.await.unwrap().automation.id;
    let moved_ledger = ledger(&first.state);
    // An actor is never deleted. Archiving is all an owner can do.
    let archived = decide(moved_ledger, &moved, ChallengeAction::Archive).await;
    assert_eq!(archived.unwrap().state, AutomationState::Archived);
    let old = async |state: &AppState, id: &str| {
        let row = format!(
            "INSERT INTO automations(id,owner_user_id,slug,title,state,created_at_ms,updated_at_ms) VALUES('{id}','{OWNER_ID}','{id}','Old','active',1,2)"
        );
        let store = state.store.as_ref().unwrap();
        store.execute_for_test(&row).await.unwrap();
    };

    // One without an actor, among one with.
    let second = fixture().await;
    let state = &second.state;
    old(state, &moved).await;
    old(state, "auto-lost").await;
    let (home, stop) = home.restart(state).await;
    assert!(state.automations.ledger().is_none());
    assert_eq!(state.automations.not_moved().unwrap().0, 1);
    let reason = "Automations of an earlier release are missing in this Home: 1.";
    let told = |error: anyhow::Error| assert!(error.to_string().starts_with(reason), "{error}");
    told(state.automations.rows(OWNER_ID, true).await.unwrap_err());
    told(
        state
            .automations
            .triage(OWNER_ID, false, 9)
            .await
            .unwrap_err(),
    );
    let answer = crate::server::automations::api::closed(state, "otherwise");
    assert_eq!(answer.status(), axum::http::StatusCode::SERVICE_UNAVAILABLE);
    let body = axum::body::to_bytes(answer.into_body(), 4096)
        .await
        .unwrap();
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["error"]["code"], "automations_not_moved");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .starts_with(reason)
    );
    // The old row is as it was, and got no actor.
    let store = state.store.as_ref().unwrap();
    assert_eq!(store.old_automations().await.unwrap().len(), 2);
    let lost = home.service().local_state("automation:auto-lost").await;
    assert!(lost.unwrap().is_none());
    stop.send_replace(true);

    // With an actor for each old row they open, and keep what the actor says.
    let third = fixture().await;
    let state = &third.state;
    old(state, &moved).await;
    let (home, stop) = home.restart(state).await;
    let kept = ledger(state)
        .list_automations(OWNER_ID, true)
        .await
        .unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(
        (kept[0].id.as_str(), kept[0].slug.as_str()),
        (moved.as_str(), "moved")
    );
    assert!(state.automations.not_moved().is_none());
    stop.send_replace(true);
    home.close().await;
}

/// What a backup brings back may have run since. Nothing of it starts until the
/// owner resumes it, and one notice says so for all.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_restore_nothing_runs_until_its_owner_resumes_it() {
    let (first, home) = rig().await;
    let old = ledger(&first.state);
    let make = async |ledger: &Ledger, slug: &str, next: Option<(i64, i64)>| {
        let input = stage_input(OWNER_ID, slug, slug, &manual());
        let staged = ledger.stage_automation_revision(&input).await.unwrap();
        approve(ledger, &staged, next).await.unwrap().id
    };
    let of = async |ledger: &Ledger, run: &str| {
        let run = ledger.get_automation_run(run).await.unwrap().unwrap();
        (run.automation_id.clone(), run)
    };
    let waiting = make(old, "waiting", None).await;
    let admitted = admitted(admit(old, &waiting, "now").await.unwrap()).id;
    let deferred = prepared(old, "deferred").await;
    let later = old.defer_automation_run(
        &deferred,
        RunState::DeferredCapacity,
        NOW + 20,
        i64::MAX / 2,
        "busy",
        NOW + 12,
    );
    assert!(later.await.unwrap());
    let live = prepared(old, "live").await;
    let due = make(old, "due", Some((NOW + 20, NOW + 25))).await;
    let by_hand = make(old, "by-hand", None).await;
    let paused = old.pause_automation(OWNER_ID, &by_hand, None, "mine", "hash", NOW + 13);
    paused.await.unwrap();
    let (delayed, _) = of(old, &deferred).await;
    let (running, _) = of(old, &live).await;
    let all = [&waiting, &delayed, &running, &due];
    home.back_up();

    let second = fixture().await;
    let state = &second.state;
    let (home, stop) = home.restore(state).await;
    let restored = ledger(state);
    let check = async |ledger: &Ledger| {
        for id in all {
            let found = ledger.require(id).await.unwrap();
            assert_eq!(found.automation.state, AutomationState::Paused);
            assert_eq!(found.automation.next_due_at_ms, None);
            let reason = ledger.pause_reason(id).await.unwrap();
            assert_eq!(reason, Some("restored from a backup"));
        }
        assert_eq!(ledger.pause_reason(&by_hand).await.unwrap(), None);
        for run in [&admitted, &deferred] {
            let (_, run) = of(ledger, run).await;
            assert_eq!(run.state, RunState::Skipped);
            assert_eq!(run.error_code.as_deref(), Some("restored_from_backup"));
        }
    };
    check(restored).await;
    let (_, run) = of(restored, &live).await;
    assert_eq!(run.state, RunState::Stopping);
    assert_eq!(run.stop_reason.as_deref(), Some("restored_from_backup"));
    let rows = state.automations.rows(OWNER_ID, true).await.unwrap();
    let told = rows
        .iter()
        .filter(|row| row["pause_reason"] == "restored from a backup");
    assert_eq!(told.count(), 4);
    // One notice for all of them, and then none.
    until("the notice", async || {
        restored.untold_of_restore().await.unwrap().is_empty()
    })
    .await;

    // Nothing starts, and the run that may live ends.
    for _ in 0..3 {
        super::super::engine::tick(state, restored, NOW, now_ms()).await;
    }
    assert!(state.automations.launches.lock().is_empty());
    let (_, run) = of(restored, &live).await;
    assert_eq!(run.state, RunState::Cancelled);
    check(restored).await;

    // A new one runs, and so does one that its owner resumed. The next start
    // leaves both alone.
    let new = prepared(restored, "new").await;
    let (new, _) = of(restored, &new).await;
    let resumed = decide(restored, &waiting, ChallengeAction::ResumeCircuit).await;
    assert_eq!(resumed.unwrap().state, AutomationState::Active);
    assert_eq!(restored.pause_reason(&waiting).await.unwrap(), None);
    stop.send_replace(true);
    let third = fixture().await;
    let (home, stop) = home.restart(&third.state).await;
    for id in [&new, &waiting] {
        let kept = ledger(&third.state).require(id).await.unwrap();
        assert_eq!(kept.automation.state, AutomationState::Active);
    }
    stop.send_replace(true);

    // The same backup once more: a restore like any other.
    let fourth = fixture().await;
    let (home, stop) = home.restore(&fourth.state).await;
    check(ledger(&fourth.state)).await;
    stop.send_replace(true);
    home.close().await;
}

/// One notice says how many automations of an owner were paused, also if the
/// Controller stopped halfway.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pause_that_was_cut_short_is_finished_and_counted_in_full() {
    let (first, home) = rig().await;
    for slug in ["one", "two", "three"] {
        prepared(ledger(&first.state), slug).await;
    }
    home.back_up();
    let second = fixture().await;
    let (home, stop) = home.restore(&second.state).await;
    let ledger = ledger(&second.state);
    until("the notice", async || {
        ledger.untold_of_restore().await.unwrap().is_empty()
    })
    .await;
    // As if it had stopped after the last pause: the record is not written.
    ledger
        .put_body("restore", json!({"dealt_with": null, "untold": {}}))
        .await
        .unwrap();
    ledger.pause_after_restore(now_ms()).await.unwrap();
    let untold = ledger.untold_of_restore().await.unwrap();
    assert_eq!(
        untold.into_iter().collect::<Vec<_>>(),
        [(OWNER_ID.to_owned(), 3)]
    );
    ledger.pause_after_restore(now_ms()).await.unwrap();
    ledger.told_of_restore().await.unwrap();
    ledger.pause_after_restore(now_ms()).await.unwrap();
    assert!(
        ledger.untold_of_restore().await.unwrap().is_empty(),
        "told again"
    );
    stop.send_replace(true);
    home.close().await;
}
