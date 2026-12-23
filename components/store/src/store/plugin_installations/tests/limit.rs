//! The length of the journal does not matter, only what is open.
use super::machine_receipts::{installing, receipt, staging_resolution_permit};
use super::*;
use crate::machine_protocol::plugin_install::{InstallPhase as MachinePhase, InstallUncertainty};
use crate::plugin_operation::installation::machine_fixture;

async fn phases(store: &Store) -> Vec<(String, i64)> {
    const SQL: &str =
        "SELECT phase, COUNT(*) FROM plugin_install_operations GROUP BY phase ORDER BY phase";
    match &store.backend {
        StorageBackend::Postgres(db) => sql::query_as(SQL).fetch_all(&db.pool).await.unwrap(),
        StorageBackend::Sqlite(db) => sql::query_as(SQL).fetch_all(&db.pool).await.unwrap(),
    }
}

/// An operation for a Plugin of its own.
fn named(id: &str) -> InstallIntent {
    let mut intent = machine_fixture(id);
    intent.plugin_id = id.into();
    intent
}

async fn long_journal(store: &Store) {
    store.migrate().await.unwrap();
    // Two resolved operations at the ends, one open one, and history between.
    for id in ["a-resolved", "z-resolved"] {
        let mut intent = named(id);
        intent.operation_id = format!("{id}-0000000000000000");
        intent.request_id = format!("plugin-install-{}", intent.operation_id);
        installing(store, &intent).await;
        let uncertain = InstallOutcome::Unknown {
            phase: MachinePhase::Staging,
            reason: InstallUncertainty::EffectFailure,
        };
        let before = store
            .record_plugin_install_receipt(&intent, &receipt(&intent, uncertain))
            .await
            .unwrap();
        let shared = staging_resolution_permit(&before, intent.machine_target.clone().unwrap());
        let mut resolution = shared.intent().clone();
        resolution.resolution_id = format!("install-staging-resolution-{id}");
        let permit = InstallStagingResolutionPermit::new(
            resolution,
            crate::operation_budget::OperationBudget::new(
                chrono::Utc::now().timestamp_millis() + 60_000,
                std::time::Duration::from_mins(1),
                crate::operation_budget::TimeSample::now(),
            ),
        );
        store
            .resolve_plugin_install_staging(&permit, &before)
            .await
            .unwrap();
    }
    store
        .fill_plugin_installs_for_test(MAX_OPERATIONS + 3, InstallPhase::Completed)
        .await
        .unwrap();
    let open = named("open");
    installing(store, &open).await;

    let before = phases(store).await;
    let recovered = store.recover_plugin_installs("service-test").await.unwrap();
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].intent, open);
    assert_eq!(recovered[0].attention_from, Some(InstallPhase::Installing));
    assert_eq!(before, count(&[("installing", 1), ("needs_attention", 2)]));
    assert_eq!(phases(store).await, count(&[("needs_attention", 3)]));
    assert_eq!(
        store.recover_plugin_installs("service-test").await.unwrap(),
        recovered
    );

    // A known operation is evidence, however old it is.
    let mut known = fixture("fill-0");
    known.plugin_id = "fill-0".into();
    let refused = store.begin_plugin_install(&known).await.unwrap_err();
    assert!(!refused.is::<InstallJournalFull>());
    store
        .begin_plugin_install(&machine_fixture("next"))
        .await
        .unwrap();
}

fn count(others: &[(&str, i64)]) -> Vec<(String, i64)> {
    std::iter::once(("completed", MAX_OPERATIONS + 3))
        .chain(others.iter().copied())
        .map(|(phase, count)| (phase.to_owned(), count))
        .collect()
}

async fn full_journal(store: &Store) {
    store.migrate().await.unwrap();
    store
        .fill_plugin_installs_for_test(MAX_OPERATIONS - 1, InstallPhase::Installing)
        .await
        .unwrap();
    let last = named("last");
    store.begin_plugin_install(&last).await.unwrap();
    let before = phases(store).await;
    let refused = store
        .begin_plugin_install(&machine_fixture("next"))
        .await
        .unwrap_err();
    assert!(refused.is::<InstallJournalFull>(), "{refused:#}");
    // The slot or the ID of another operation is not a matter of room.
    let mut same_slot = named("same-slot");
    same_slot.plugin_id.clone_from(&last.plugin_id);
    for conflict in [&last, &same_slot] {
        let refused = store.begin_plugin_install(conflict).await.unwrap_err();
        assert!(!refused.is::<InstallJournalFull>(), "{refused:#}");
    }
    assert_eq!(phases(store).await, before, "a refusal writes nothing");

    store
        .advance_plugin_install(
            &last,
            InstallPhase::Prepared,
            InstallPhase::Aborted,
            Some(InstallProblem::PreconditionsChanged),
        )
        .await
        .unwrap();
    store
        .begin_plugin_install(&machine_fixture("next"))
        .await
        .unwrap();
}

/// The Catalog keeps these releases, so the set must not change: whatever is not
/// finished, and the newest operation of each slot.
async fn kept_generations(store: &Store) {
    store.migrate().await.unwrap();
    for (row, (machine, plugin, phase, at)) in [
        ("m1", "p1", "completed", 10),
        ("m1", "p1", "completed", 20),
        ("m1", "p1", "aborted", 20),
        ("m1", "p2", "authentication_pending", 1),
        ("m1", "p2", "aborted", 30),
        ("m1", "p3", "completed", 40),
        ("m1", "p3", "needs_attention", 5),
        ("m2", "p1", "completed", 10),
        ("m2", "p1", "aborted", 9),
        ("m2", "p2", "installing", 2),
        ("m2", "p2", "completed", 3),
    ]
    .into_iter()
    .enumerate()
    {
        store
            .execute_for_test(&format!(
                "INSERT INTO plugin_install_operations \
                 (operation_id, service_id, machine_id, plugin_id, intent, intent_sha256, phase, \
                  created_at_ms, updated_at_ms) \
                 VALUES ('{row}', 's', '{machine}', '{plugin}', \
                  '{{\"generation_digest\":\"{row:02}\"}}', '', '{phase}', {at}, {at})"
            ))
            .await
            .unwrap();
    }
    let mut kept = store.plugin_install_generation_digests().await.unwrap();
    kept.sort();
    assert_eq!(kept, ["01", "02", "03", "04", "05", "06", "07", "09", "10"]);
}

async fn sqlite() -> (tempfile::TempDir, Store) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", root.path().join("artifacts"))
        .await
        .unwrap();
    (root, store)
}

async fn postgres() -> (tempfile::TempDir, Store) {
    let (_, url) = std::env::vars()
        .find(|(key, _)| key.ends_with("_TEST_POSTGRES_URL"))
        .expect("the PostgreSQL gate names an isolated empty database");
    let root = tempfile::tempdir().unwrap();
    let store = Store::connect(&url, root.path().join("artifacts"))
        .await
        .unwrap();
    (root, store)
}

#[tokio::test]
async fn sqlite_a_long_journal_is_recovered_and_accepts_installs() {
    long_journal(&sqlite().await.1).await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_a_long_journal_is_recovered_and_accepts_installs() {
    long_journal(&postgres().await.1).await;
}

#[tokio::test]
async fn sqlite_only_open_operations_fill_the_journal() {
    full_journal(&sqlite().await.1).await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_only_open_operations_fill_the_journal() {
    full_journal(&postgres().await.1).await;
}

#[tokio::test]
async fn sqlite_kept_generations() {
    kept_generations(&sqlite().await.1).await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_kept_generations() {
    kept_generations(&postgres().await.1).await;
}
