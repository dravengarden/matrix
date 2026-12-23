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

/// Finished installs alone fill the journal. The next one is refused, and its
/// Plugin stays fenced: every prompt for it waits until a restart.
#[tokio::test]
async fn finished_installs_fill_the_journal_and_fence_the_next_plugin() {
    assert_eq!(
        admit_into(MAX_OPERATIONS, InstallPhase::Completed, None).await,
        (
            Outcome::NeedsReconcile,
            Some(PluginFenceState::NeedsReconcile),
            0,
            false
        )
    );
}
