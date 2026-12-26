use super::*;
use crate::machine_protocol::plugin_install::{
    InstallPhase as MachinePhase, InstallRejection, InstallTarget, InstallUncertainty,
};
use crate::plugin_operation::installation::machine_fixture;
use crate::plugin_operation::installation::{
    InstallStagingResolutionIntent, InstallStagingResolutionPermit,
};
use crate::store::observed_sql as sql;

pub(in crate::store) fn staging_resolution_permit(
    before: &InstallOperation,
    target: InstallTarget,
) -> InstallStagingResolutionPermit {
    let intent = InstallStagingResolutionIntent {
        schema: 1,
        resolution_id: "install-staging-resolution-fixture-0001".into(),
        operation_id: before.intent.operation_id.clone(),
        service_id: before.intent.service_id.clone(),
        actor: crate::plugin_operation::Actor::Admin {
            account: "local-operator".into(),
        },
        machine_id: before.intent.machine_id.clone(),
        plugin_id: before.intent.plugin_id.clone(),
        operation_digest: crate::machine_protocol::plugin_step::digest(
            &serde_json::to_vec(before).unwrap(),
        ),
        observed_target: target,
    };
    InstallStagingResolutionPermit::new(
        intent,
        crate::operation_budget::OperationBudget::new(
            chrono::Utc::now().timestamp_millis() + 60_000,
            std::time::Duration::from_mins(1),
            crate::operation_budget::TimeSample::now(),
        ),
    )
}

pub(in crate::store) fn receipt(intent: &InstallIntent, outcome: InstallOutcome) -> InstallReceipt {
    let step = intent.machine_step().unwrap();
    InstallReceipt {
        request_digest: step.request_digest().unwrap(),
        step,
        outcome,
    }
}

fn applied() -> InstallOutcome {
    InstallOutcome::Applied {
        revision: format!("installation-{}", "d".repeat(64))
            .try_into()
            .unwrap(),
    }
}

pub(in crate::store) async fn installing(store: &Store, intent: &InstallIntent) {
    store.begin_plugin_install(intent).await.unwrap();
    store
        .advance_plugin_install(
            intent,
            InstallPhase::Prepared,
            InstallPhase::Installing,
            None,
        )
        .await
        .unwrap();
}

async fn contract(store: &Store) {
    store.migrate().await.unwrap();
    for (index, outcome) in [
        applied(),
        InstallOutcome::Rejected {
            reason: InstallRejection::TargetChanged,
        },
        InstallOutcome::Pending {
            phase: MachinePhase::Staging,
        },
        InstallOutcome::Unknown {
            phase: MachinePhase::Activating,
            reason: InstallUncertainty::Interrupted,
        },
    ]
    .into_iter()
    .enumerate()
    {
        let mut intent = machine_fixture(&format!("receipt-{index}"));
        intent.plugin_id = format!("receipt-plugin-{index}");
        installing(store, &intent).await;
        assert!(
            store
                .advance_plugin_install(
                    &intent,
                    InstallPhase::Installing,
                    InstallPhase::MachineAcknowledged,
                    None
                )
                .await
                .is_err(),
            "generic ACK cannot certify schema two"
        );
        assert!(
            store
                .advance_plugin_install(
                    &intent,
                    InstallPhase::Installing,
                    InstallPhase::Aborted,
                    Some(InstallProblem::MachineRejected)
                )
                .await
                .is_err(),
            "rejection needs a full receipt"
        );
        let receipt = receipt(&intent, outcome.clone());
        reject_changed_intent(store, &intent, &receipt).await;
        let saved = store
            .record_plugin_install_receipt(&intent, &receipt)
            .await
            .unwrap();
        assert_eq!(saved.machine_receipt, Some(receipt.clone()));
        let expected = match outcome {
            InstallOutcome::Applied { .. } => InstallPhase::MachineAcknowledged,
            InstallOutcome::Rejected { .. } => InstallPhase::Aborted,
            _ => InstallPhase::NeedsAttention,
        };
        assert_eq!(saved.phase, expected);
        assert!(
            store
                .record_plugin_install_receipt(&intent, &receipt)
                .await
                .is_err(),
            "observation is not a fresh writer"
        );
        assert_eq!(
            store
                .plugin_install_operation(&intent.operation_id)
                .await
                .unwrap()
                .unwrap(),
            saved
        );
        if expected == InstallPhase::MachineAcknowledged {
            store
                .advance_plugin_install(&intent, expected, InstallPhase::Completed, None)
                .await
                .unwrap();
        }
        let mut next = intent.clone();
        next.operation_id.push('n');
        next.request_id.push('n');
        assert_eq!(
            store.begin_plugin_install(&next).await.is_ok(),
            expected != InstallPhase::NeedsAttention
        );
    }
    let recovered = store.recover_plugin_installs("service-test").await.unwrap();
    assert_eq!(recovered.len(), 4);
    assert_eq!(
        store.recover_plugin_installs("service-test").await.unwrap(),
        recovered
    );
}

async fn reject_changed_intent(store: &Store, intent: &InstallIntent, receipt: &InstallReceipt) {
    for change in ["actor", "target", "envelope", "deadline", "operation"] {
        let mut changed = intent.clone();
        match change {
            "actor" => {
                changed.actor = crate::plugin_operation::Actor::Product {
                    user_id: "another-operator".into(),
                }
            }
            "target" => {
                changed.machine_target = Some(InstallTarget::Removed {
                    revision: format!("installation-{}", "e".repeat(64))
                        .try_into()
                        .unwrap(),
                });
            }
            "envelope" => changed.envelope_digest = format!("sha256:{}", "e".repeat(64)),
            "deadline" => changed.expires_at_ms += 1,
            _ => {
                changed.operation_id.push('x');
                changed.request_id.push('x');
            }
        }
        assert!(
            store
                .record_plugin_install_receipt(&changed, receipt)
                .await
                .is_err(),
            "{change}"
        );
    }
}

#[tokio::test]
async fn sqlite_machine_receipt_atomic_contract() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", root.path().join("artifacts"))
        .await
        .unwrap();
    contract(&store).await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL fixture: just test-postgres"]
async fn postgres_machine_receipt_atomic_contract() {
    let root = tempfile::tempdir().unwrap();
    let url = std::env::var("COWBOY_TEST_POSTGRES_URL").expect("isolated PostgreSQL fixture");
    let store = Store::connect(&url, root.path().join("artifacts"))
        .await
        .unwrap();
    contract(&store).await;
}

async fn unresolved(store: &Store) -> (Vec<InstallOperation>, usize) {
    let service = "service-test";
    (
        store
            .unresolved_plugin_install_operations(service, 5)
            .await
            .unwrap(),
        store
            .unresolved_plugin_install_count(service)
            .await
            .unwrap(),
    )
}

async fn staging_resolution_contract(store: &Store) {
    store.migrate().await.unwrap();
    let intent = machine_fixture("staging-resolution");
    installing(store, &intent).await;
    let uncertain = receipt(
        &intent,
        InstallOutcome::Unknown {
            phase: MachinePhase::Staging,
            reason: InstallUncertainty::EffectFailure,
        },
    );
    let before = store
        .record_plugin_install_receipt(&intent, &uncertain)
        .await
        .unwrap();
    let target = intent.machine_target.clone().unwrap();

    let wrong = staging_resolution_permit(
        &before,
        InstallTarget::Removed {
            revision: format!("installation-{}", "e".repeat(64))
                .try_into()
                .unwrap(),
        },
    );
    assert!(
        store
            .resolve_plugin_install_staging(&wrong, &before)
            .await
            .is_err(),
        "a current target observation cannot replace the original CAS"
    );

    assert_eq!(unresolved(store).await, (vec![before.clone()], 1));
    let permit = staging_resolution_permit(&before, target);
    let expected = permit.intent().clone();
    let resolution = store
        .resolve_plugin_install_staging(&permit, &before)
        .await
        .unwrap();
    assert_eq!(resolution.intent, expected);
    assert_eq!(
        store
            .plugin_install_staging_resolution(&intent.operation_id)
            .await
            .unwrap(),
        Some(resolution.clone())
    );
    assert_eq!(
        store
            .plugin_install_operation(&intent.operation_id)
            .await
            .unwrap(),
        Some(before.clone()),
        "resolution must not rewrite the uncertain historical receipt"
    );
    assert_eq!(unresolved(store).await, (vec![], 0));
    let recent = store.recent_plugin_install_operations("service-test", 5);
    assert_eq!(recent.await.unwrap(), std::slice::from_ref(&before));
    assert!(
        store
            .resolve_plugin_install_staging(&permit, &before)
            .await
            .is_err(),
        "one resolution cannot be replayed"
    );

    let mut retry = intent.clone();
    retry.operation_id = "installation-staging-resolution-retry".into();
    retry.request_id = format!("plugin-install-{}", retry.operation_id);
    store.begin_plugin_install(&retry).await.unwrap();
    let recovered = store.recover_plugin_installs("service-test").await.unwrap();
    assert!(
        recovered
            .iter()
            .all(|operation| operation.intent.operation_id != intent.operation_id),
        "resolved staging evidence must not reconstruct a slot fence"
    );
    assert!(
        recovered
            .iter()
            .any(|operation| operation.intent.operation_id == retry.operation_id)
    );
}

#[tokio::test]
async fn sqlite_failed_staging_resolution_is_audited_and_releases_the_slot() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", root.path().join("artifacts"))
        .await
        .unwrap();
    staging_resolution_contract(&store).await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL fixture: just test-postgres"]
async fn postgres_failed_staging_resolution_is_audited_and_releases_the_slot() {
    let root = tempfile::tempdir().unwrap();
    let url = std::env::var("COWBOY_TEST_POSTGRES_URL").expect("isolated PostgreSQL fixture");
    let store = Store::connect(&url, root.path().join("artifacts"))
        .await
        .unwrap();
    staging_resolution_contract(&store).await;
}

#[tokio::test]
async fn applied_receipt_survives_repeated_cold_open_without_finishing_or_renewing_authority() {
    let root = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", root.path().join("receipt.sqlite").display());
    let intent = machine_fixture("reopen-receipt");
    let receipt = receipt(&intent, applied());
    let mut previous = None;
    for opening in 0..3 {
        let store = Store::connect(&url, root.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        if opening == 0 {
            installing(&store, &intent).await;
            store
                .record_plugin_install_receipt(&intent, &receipt)
                .await
                .unwrap();
        } else {
            let rows = store.recover_plugin_installs("service-test").await.unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].phase, InstallPhase::NeedsAttention);
            assert_eq!(
                rows[0].attention_from,
                Some(InstallPhase::MachineAcknowledged)
            );
            assert_eq!(rows[0].machine_receipt, Some(receipt.clone()));
            if let Some(before) = previous {
                assert_eq!(before, rows);
            }
            previous = Some(rows);
            assert!(
                store
                    .record_plugin_install_receipt(&intent, &receipt)
                    .await
                    .is_err()
            );
        }
        let StorageBackend::Sqlite(db) = &store.backend else {
            unreachable!()
        };
        db.pool.close().await;
    }
}

#[tokio::test]
async fn invalid_receipts_fail_closed_without_rewriting_any_progress() {
    for corruption in [
        "checksum",
        "unknown-field",
        "actor",
        "phase",
        "missing",
        "legacy",
    ] {
        let root = tempfile::tempdir().unwrap();
        let store = Store::connect("sqlite::memory:", root.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let mut intent = machine_fixture("corrupt-receipt");
        installing(&store, &intent).await;
        let saved_receipt = receipt(&intent, applied());
        store
            .record_plugin_install_receipt(&intent, &saved_receipt)
            .await
            .unwrap();
        let StorageBackend::Sqlite(db) = &store.backend else {
            unreachable!()
        };
        match corruption {
            "missing" => {
                sql::query("UPDATE plugin_install_operations SET machine_receipt = NULL, machine_receipt_sha256 = NULL").execute(&db.pool).await.unwrap();
            }
            "phase" => {
                sql::query("UPDATE plugin_install_operations SET phase = 'prepared'")
                    .execute(&db.pool)
                    .await
                    .unwrap();
            }
            "legacy" => {
                intent.schema = 1;
                intent.machine_target = None;
                let doc = serde_json::to_string(&intent).unwrap();
                sql::query("UPDATE plugin_install_operations SET intent = $1, intent_sha256 = $2")
                    .bind(&doc)
                    .bind(format!("{:x}", Sha256::digest(doc.as_bytes())))
                    .execute(&db.pool)
                    .await
                    .unwrap();
            }
            _ => {
                let mut doc = serde_json::to_value(&saved_receipt).unwrap();
                if corruption == "unknown-field" {
                    doc["retry"] = true.into();
                }
                if corruption == "actor" {
                    doc["step"]["plan_digest"] = format!("sha256:{}", "f".repeat(64)).into();
                }
                let doc = serde_json::to_string(&doc).unwrap();
                let checksum = if corruption == "checksum" {
                    "f".repeat(64)
                } else {
                    format!("{:x}", Sha256::digest(doc.as_bytes()))
                };
                sql::query("UPDATE plugin_install_operations SET machine_receipt = $1, machine_receipt_sha256 = $2").bind(doc).bind(checksum).execute(&db.pool).await.unwrap();
            }
        }
        assert!(
            store.recover_plugin_installs("service-test").await.is_err(),
            "{corruption}"
        );
        assert!(
            store
                .plugin_install_operation(&intent.operation_id)
                .await
                .is_err()
        );
        let problem: Option<String> =
            sql::query_scalar("SELECT problem FROM plugin_install_operations")
                .fetch_one(&db.pool)
                .await
                .unwrap();
        assert!(
            problem.is_none(),
            "corruption must not be rewritten as an interruption"
        );
    }
}

/// Two receipt writers race; only the first terminal observation is kept.
async fn concurrent_receipt_writers_cannot_change_the_first_terminal_observation_contract(
    store: &Store,
) {
    store.migrate().await.unwrap();
    let intent = machine_fixture("concurrent-receipt");
    installing(store, &intent).await;
    let left = receipt(&intent, applied());
    let right = receipt(
        &intent,
        InstallOutcome::Rejected {
            reason: InstallRejection::Expired,
        },
    );
    let (left_result, right_result) = tokio::join!(
        store.record_plugin_install_receipt(&intent, &left),
        store.record_plugin_install_receipt(&intent, &right)
    );
    assert_ne!(left_result.is_ok(), right_result.is_ok());
    let saved = store
        .plugin_install_operation(&intent.operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved, left_result.or(right_result).unwrap());
}

#[tokio::test]
async fn concurrent_receipt_writers_cannot_change_the_first_terminal_observation() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::connect(
        &format!("sqlite://{}", root.path().join("race.sqlite").display()),
        root.path().join("artifacts"),
    )
    .await
    .unwrap();
    concurrent_receipt_writers_cannot_change_the_first_terminal_observation_contract(&store).await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL fixture: just test-postgres"]
async fn postgres_concurrent_receipt_writers_cannot_change_the_first_terminal_observation() {
    let root = tempfile::tempdir().unwrap();
    let url = std::env::var("COWBOY_TEST_POSTGRES_URL").expect("isolated PostgreSQL fixture");
    let store = Store::connect(&url, root.path().join("artifacts"))
        .await
        .unwrap();
    concurrent_receipt_writers_cannot_change_the_first_terminal_observation_contract(&store).await;
}

/// Recovering a fenced attempt accepts only its exact terminal receipt, once.
async fn terminal_receipt_reconciliation_is_exact_and_releases_only_a_fenced_attempt_contract(
    store: &Store,
    outcome: InstallOutcome,
) {
    store.migrate().await.unwrap();
    let intent = machine_fixture(match outcome {
        InstallOutcome::Applied { .. } => "recover-applied",
        _ => "recover-rejected",
    });
    installing(store, &intent).await;
    store
        .advance_plugin_install(
            &intent,
            InstallPhase::Installing,
            InstallPhase::NeedsAttention,
            Some(InstallProblem::UnknownMachineOutcome),
        )
        .await
        .unwrap();
    let before = store
        .plugin_install_operation(&intent.operation_id)
        .await
        .unwrap()
        .unwrap();
    let exact = receipt(&intent, outcome.clone());
    let mut changed = exact.clone();
    changed.step.plan_digest = format!("sha256:{}", "f".repeat(64));
    assert!(
        store
            .reconcile_plugin_install_receipt(&before, &changed)
            .await
            .is_err()
    );
    let saved = store
        .reconcile_plugin_install_receipt(&before, &exact)
        .await
        .unwrap();
    assert_eq!(saved.machine_receipt.as_ref(), Some(&exact));
    assert_eq!(saved.attention_from, None);
    assert_eq!(
        saved.phase,
        if matches!(outcome, InstallOutcome::Applied { .. }) {
            InstallPhase::MachineAcknowledged
        } else {
            InstallPhase::Aborted
        }
    );
    assert!(
        store
            .reconcile_plugin_install_receipt(&before, &exact)
            .await
            .is_err(),
        "the complete recovery snapshot is a one-shot compare-and-swap"
    );
}

#[tokio::test]
async fn terminal_receipt_reconciliation_is_exact_and_releases_only_a_fenced_attempt() {
    for outcome in [
        applied(),
        InstallOutcome::Rejected {
            reason: InstallRejection::TargetChanged,
        },
    ] {
        let root = tempfile::tempdir().unwrap();
        let store = Store::connect("sqlite::memory:", root.path().join("artifacts"))
            .await
            .unwrap();
        terminal_receipt_reconciliation_is_exact_and_releases_only_a_fenced_attempt_contract(
            &store, outcome,
        )
        .await;
    }
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL fixture: just test-postgres"]
async fn postgres_terminal_receipt_reconciliation_is_exact_and_releases_only_a_fenced_attempt_applied()
 {
    let root = tempfile::tempdir().unwrap();
    let url = std::env::var("COWBOY_TEST_POSTGRES_URL").expect("isolated PostgreSQL fixture");
    let store = Store::connect(&url, root.path().join("artifacts"))
        .await
        .unwrap();
    terminal_receipt_reconciliation_is_exact_and_releases_only_a_fenced_attempt_contract(
        &store,
        applied(),
    )
    .await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL fixture: just test-postgres"]
async fn postgres_terminal_receipt_reconciliation_is_exact_and_releases_only_a_fenced_attempt_rejected()
 {
    let root = tempfile::tempdir().unwrap();
    let url = std::env::var("COWBOY_TEST_POSTGRES_URL").expect("isolated PostgreSQL fixture");
    let store = Store::connect(&url, root.path().join("artifacts"))
        .await
        .unwrap();
    terminal_receipt_reconciliation_is_exact_and_releases_only_a_fenced_attempt_contract(
        &store,
        InstallOutcome::Rejected {
            reason: InstallRejection::TargetChanged,
        },
    )
    .await;
}

/// Finalization recovery keeps an acknowledged install's applied receipt.
async fn acknowledged_install_can_resume_finalization_without_replacing_its_receipt_contract(
    store: &Store,
) {
    store.migrate().await.unwrap();
    let intent = machine_fixture("resume-finalization");
    installing(store, &intent).await;
    let exact = receipt(&intent, applied());
    store
        .record_plugin_install_receipt(&intent, &exact)
        .await
        .unwrap();
    let interrupted = store.recover_plugin_installs("service-test").await.unwrap();
    let before = &interrupted[0];
    assert_eq!(
        before.attention_from,
        Some(InstallPhase::MachineAcknowledged)
    );
    let saved = store
        .reconcile_plugin_install_receipt(before, &exact)
        .await
        .unwrap();
    assert_eq!(saved.phase, InstallPhase::MachineAcknowledged);

    let mut replacement = exact;
    replacement.outcome = InstallOutcome::Rejected {
        reason: InstallRejection::Expired,
    };
    assert!(
        store
            .reconcile_plugin_install_receipt(before, &replacement)
            .await
            .is_err(),
        "saved applied evidence cannot be replaced during finalization recovery"
    );
}

#[tokio::test]
async fn acknowledged_install_can_resume_finalization_without_replacing_its_receipt() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", root.path().join("artifacts"))
        .await
        .unwrap();
    acknowledged_install_can_resume_finalization_without_replacing_its_receipt_contract(&store)
        .await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL fixture: just test-postgres"]
async fn postgres_acknowledged_install_can_resume_finalization_without_replacing_its_receipt() {
    let root = tempfile::tempdir().unwrap();
    let url = std::env::var("COWBOY_TEST_POSTGRES_URL").expect("isolated PostgreSQL fixture");
    let store = Store::connect(&url, root.path().join("artifacts"))
        .await
        .unwrap();
    acknowledged_install_can_resume_finalization_without_replacing_its_receipt_contract(&store)
        .await;
}

/// A durable Unknown Machine outcome stays fenced.
async fn unknown_machine_outcome_cannot_later_be_promoted_to_applied_contract(store: &Store) {
    store.migrate().await.unwrap();
    let intent = machine_fixture("unknown-is-terminal");
    installing(store, &intent).await;
    let uncertain = receipt(
        &intent,
        InstallOutcome::Unknown {
            phase: MachinePhase::Activating,
            reason: InstallUncertainty::Interrupted,
        },
    );
    let before = store
        .record_plugin_install_receipt(&intent, &uncertain)
        .await
        .unwrap();
    assert_eq!(before.phase, InstallPhase::NeedsAttention);
    assert!(
        store
            .reconcile_plugin_install_receipt(&before, &receipt(&intent, applied()))
            .await
            .is_err(),
        "a durable Unknown receipt remains fenced"
    );
}

#[tokio::test]
async fn unknown_machine_outcome_cannot_later_be_promoted_to_applied() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", root.path().join("artifacts"))
        .await
        .unwrap();
    unknown_machine_outcome_cannot_later_be_promoted_to_applied_contract(&store).await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL fixture: just test-postgres"]
async fn postgres_unknown_machine_outcome_cannot_later_be_promoted_to_applied() {
    let root = tempfile::tempdir().unwrap();
    let url = std::env::var("COWBOY_TEST_POSTGRES_URL").expect("isolated PostgreSQL fixture");
    let store = Store::connect(&url, root.path().join("artifacts"))
        .await
        .unwrap();
    unknown_machine_outcome_cannot_later_be_promoted_to_applied_contract(&store).await;
}

#[test]
fn schema_one_serialization_is_unchanged_and_cannot_be_promoted_without_a_target() {
    let legacy = fixture("retained");
    let doc = serde_json::to_string(&legacy).unwrap();
    assert!(!doc.contains("machine_target"));
    assert_eq!(serde_json::from_str::<InstallIntent>(&doc).unwrap(), legacy);
    assert!(legacy.machine_step().is_err());
    let mut changed = legacy.clone();
    changed.schema = 2;
    assert!(changed.validate().is_err());
    changed = legacy;
    changed.machine_target = Some(InstallTarget::Vacant {});
    assert!(changed.validate().is_err());
}

#[tokio::test]
async fn late_staging_receipt_is_recorded_without_releasing_the_slot_or_retargeting_authority() {
    for previous in [
        None,
        Some(MachinePhase::Staging),
        Some(MachinePhase::Activating),
    ] {
        let root = tempfile::tempdir().unwrap();
        let store = Store::connect("sqlite::memory:", root.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let intent = machine_fixture("late-staging-receipt");
        installing(&store, &intent).await;
        if let Some(phase) = previous {
            store
                .record_plugin_install_receipt(
                    &intent,
                    &receipt(&intent, InstallOutcome::Pending { phase }),
                )
                .await
                .unwrap();
        } else {
            store
                .advance_plugin_install(
                    &intent,
                    InstallPhase::Installing,
                    InstallPhase::NeedsAttention,
                    Some(InstallProblem::UnknownMachineOutcome),
                )
                .await
                .unwrap();
        }
        let before = store
            .plugin_install_operation(&intent.operation_id)
            .await
            .unwrap()
            .unwrap();
        let observed = receipt(
            &intent,
            InstallOutcome::Unknown {
                phase: MachinePhase::Staging,
                reason: InstallUncertainty::Expired,
            },
        );
        let result = store
            .reconcile_plugin_install_receipt(&before, &observed)
            .await;
        if previous == Some(MachinePhase::Activating) {
            assert!(
                result.is_err(),
                "later evidence cannot regress into staging"
            );
            continue;
        }
        let saved = result.unwrap();
        assert_eq!(saved.phase, InstallPhase::NeedsAttention);
        assert_eq!(saved.attention_from, Some(InstallPhase::Installing));
        assert_eq!(saved.machine_receipt.as_ref(), Some(&observed));
        let replacement = machine_fixture("new-install-after-staging");
        assert!(
            store.begin_plugin_install(&replacement).await.is_err(),
            "recording evidence keeps the slot fenced"
        );
        assert!(
            store
                .reconcile_plugin_install_receipt(&before, &observed)
                .await
                .is_err(),
            "stale snapshot cannot write again"
        );
        let old_authority = staging_resolution_permit(&before, InstallTarget::Vacant {});
        assert!(
            store
                .resolve_plugin_install_staging(&old_authority, &saved)
                .await
                .is_err()
        );
        let fresh = staging_resolution_permit(&saved, InstallTarget::Vacant {});
        store
            .resolve_plugin_install_staging(&fresh, &saved)
            .await
            .unwrap();
        store.begin_plugin_install(&replacement).await.unwrap();
        let retained = store
            .plugin_install_operation(&intent.operation_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            retained, saved,
            "resolution retains the original uncertain receipt"
        );
    }
}
