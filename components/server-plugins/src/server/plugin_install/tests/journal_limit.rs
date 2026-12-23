//! What a full journal does to the Plugin that is installed next.
use super::*;
use crate::plugin_operation::MAX_OPERATIONS;
use crate::plugin_operation::installation::machine_fixture;

async fn admit_into(
    held: i64,
    phase: InstallPhase,
    previous: Option<PluginFenceState>,
) -> (Outcome, Option<PluginFenceState>, usize, bool) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", root.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    store
        .fill_plugin_installs_for_test(held, phase)
        .await
        .unwrap();
    let intent = machine_fixture("next");
    let fences = fences(previous);
    let mut fence = InstallationFence::acquire(&fences, slot()).unwrap();
    let effects = MockEffects::default();
    let outcome = admit(&store, &intent, &effects, &mut fence).await;
    drop(fence);
    let sent = effects.installs.load(Ordering::SeqCst) + effects.syncs.load(Ordering::SeqCst);
    let left = fences.read().get(&slot()).copied();
    let saved = store
        .plugin_install_operation(&intent.operation_id)
        .await
        .unwrap();
    (outcome, left, sent, saved.is_some())
}

/// Finished installs are history. They used to fill the journal, and the refusal
/// left the next Plugin fenced: every prompt for it waited until a restart.
#[tokio::test]
async fn finished_installs_never_fill_the_journal() {
    let (outcome, left, sent, saved) =
        admit_into(MAX_OPERATIONS + 3, InstallPhase::Completed, None).await;
    assert_eq!((outcome, left, saved), (Outcome::Installed, None, true));
    assert_eq!(sent, 3, "one install between two sign-in copies");
}

/// The refusal says so, sends nothing, and leaves the fence as it was.
#[tokio::test]
async fn a_full_journal_refuses_without_a_fence() {
    for previous in [None, Some(PluginFenceState::Uninstalled)] {
        assert_eq!(
            admit_into(MAX_OPERATIONS, InstallPhase::Installing, previous).await,
            (
                Outcome::NotDispatched(Precondition::JournalFull),
                previous,
                0,
                false
            )
        );
    }
    let response = Outcome::NotDispatched(Precondition::JournalFull).response();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    assert!(String::from_utf8_lossy(&body).contains("journal has too many open operations"));
}

/// Another refusal proves less, and keeps the fence.
#[tokio::test]
async fn an_unknown_refusal_keeps_the_fence() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", root.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    store
        .begin_plugin_install(&machine_fixture("other"))
        .await
        .unwrap();
    let fences = fences(None);
    let mut fence = InstallationFence::acquire(&fences, slot()).unwrap();
    let effects = MockEffects::default();
    let outcome = admit(&store, &machine_fixture("next"), &effects, &mut fence).await;
    drop(fence);
    assert_eq!(outcome, Outcome::NeedsReconcile);
    assert_eq!(
        fences.read().get(&slot()),
        Some(&PluginFenceState::NeedsReconcile)
    );
    assert_eq!(effects.checks.load(Ordering::SeqCst), 0);
}
