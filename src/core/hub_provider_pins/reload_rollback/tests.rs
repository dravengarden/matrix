//! Another reload begins while an earlier one is looked at or ends.
use std::time::Duration;

use super::*;
use crate::remote_runtime::named_reload_fixture;

const S: &str = "s";
const NEW: (&str, &str) = ("3.6.58", "sha256:new");
const NEWER: (&str, &str) = ("3.6.59", "sha256:newer");
/// Until another thread stands at the lock this one holds.
const STANDS: Duration = Duration::from_millis(200);

/// A session with a reload to `NEW`, and the worker that it left.
fn reloading() -> (Hub, WorkerSnapshot) {
    let (hub, _runtime, old, before, behavior) = named_reload_fixture(S, None);
    let carry = NamedReleaseCarry {
        session_id: S.into(),
        auth_generation: 2,
        version: NEW.0.into(),
        digest: NEW.1.into(),
    };
    hub.begin_provider_reload(&before, NEW.0, NEW.1, &behavior, false, Some(&carry))
        .unwrap();
    (hub, old)
}

/// The record of another reload to `target`, which storage has just refused.
fn refused(hub: &Hub, target: (&str, &str)) -> ProviderReloadRollbackSlot {
    let (record, ..) = hub.load_provider_reload_rollback(S).unwrap();
    let record = ProviderReloadRollback {
        operation_id: "newer".into(),
        target_version: target.0.into(),
        target_digest: target.1.into(),
        ..record
    };
    let (answer, receiver) = tokio::sync::oneshot::channel();
    answer.send(Ok(false)).unwrap();
    let cell = Arc::new(tokio::sync::Mutex::new(Some(receiver)));
    ProviderReloadRollbackSlot::new(record, Commit::Waiting, Some(cell))
}

#[tokio::test]
async fn a_newer_reload_keeps_its_own_answer() {
    for target in [NEWER, NEW] {
        let (hub, old) = reloading();
        let newer = refused(&hub, target);
        std::thread::scope(|scope| {
            // It has read the record, and asks now which worker the session had.
            let sessions = hub.inner.sessions.lock();
            let look = scope.spawn(|| hub.give_up_reload_stop(&old, true));
            std::thread::sleep(STANDS);
            let mut slots = hub.inner.provider_reload_rollbacks.lock();
            slots.insert(S.into(), newer);
            drop(slots);
            drop(sessions);
            assert!(!look.join().unwrap());
        });
        {
            let slots = hub.inner.provider_reload_rollbacks.lock();
            assert_eq!(slots[S].state.commit, Commit::Waiting);
            assert!(!slots[S].restored);
        }
        let wait = Duration::from_secs(1);
        let outcome = hub.confirm_provider_reload_committed_with_wake(S, target, wait, None);
        let outcome = outcome.await;
        assert!(
            matches!(outcome, ReloadCommitOutcome::DefinitivelyRejected(_)),
            "{outcome:?}"
        );
    }
}

/// While a record ends, a reload that begins keeps its own. One that was read
/// from storage in between is of the reload that ends.
#[tokio::test]
async fn the_end_of_a_record_spares_a_newer_reload_only() {
    for restored in [false, true] {
        let (hub, _old) = reloading();
        let mut slot = refused(&hub, NEWER);
        slot.restored = restored;
        std::thread::scope(|scope| {
            let settings = hub.inner.settings.lock();
            let end = scope.spawn(|| hub.clear_provider_reload_rollback(S));
            std::thread::sleep(STANDS);
            let mut slots = hub.inner.provider_reload_rollbacks.lock();
            slots.insert(S.into(), slot);
            drop(slots);
            drop(settings);
            end.join().unwrap();
        });
        let slots = hub.inner.provider_reload_rollbacks.lock();
        assert_eq!(slots.contains_key(S), !restored);
    }
}
