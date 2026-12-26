//! Another reload begins while an earlier one is looked at or ends.
use std::time::Duration;

use super::*;
use crate::core::{StoreReceiver, StoreSink};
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
            matches!(outcome, ReloadCommitOutcome::DefinitivelyRejected { .. }),
            "{outcome:?}"
        );
    }
}

/// The reload that `hub` and its cache, and the store after these writes, know.
fn known(hub: &Hub, writes: &mut StoreReceiver) -> [Option<String>; 3] {
    let key = rollback_setting_key(S);
    let operation = |record: serde_json::Value| {
        let record = serde_json::from_value::<ProviderReloadRollback>(record);
        record.ok().map(|record| record.operation_id)
    };
    let mut stored = None;
    while let Ok(write) = writes.try_recv() {
        match write {
            StoreWrite::ReloadProviderWithRollback { rollback_value, .. } => {
                stored = operation(rollback_value);
            }
            StoreWrite::PutSetting { key: put, value } if put == key => stored = operation(value),
            _ => {}
        }
    }
    let slots = hub.inner.provider_reload_rollbacks.lock();
    let slot = (slots.get(S)).map(|slot| slot.rollback.operation_id.clone());
    [slot, hub.setting(&key).and_then(operation), stored]
}

/// A person reloads again while the end of the last reload is still cleaned up: at
/// the step where that changes the setting, or before it begins.
#[tokio::test]
async fn the_end_of_a_reload_spares_the_record_of_the_next() {
    for within in [true, false] {
        let health = Arc::new(crate::core::PersistenceHealth::default());
        let (sink, mut writes) = StoreSink::channel(64, health);
        let (hub, _runtime, _old, before, behavior) = named_reload_fixture(S, Some(sink));
        let begin = |target: (&str, &str)| {
            let expected = hub.session_info(S).unwrap().meta;
            let carry = NamedReleaseCarry {
                session_id: S.into(),
                auth_generation: 2,
                version: target.0.into(),
                digest: target.1.into(),
            };
            hub.begin_provider_reload(
                &expected,
                target.0,
                target.1,
                &behavior,
                false,
                Some(&carry),
            )
            .unwrap();
        };
        begin(NEW);
        let ended = hub.provider_reload_operation(S).unwrap();
        assert_eq!(
            known(&hub, &mut writes),
            [(); 3].map(|()| Some(ended.clone()))
        );
        {
            // Its end has the new status already.
            let mut sessions = hub.inner.sessions.lock();
            let meta = &mut sessions.get_mut(S).unwrap().meta;
            meta.status = before.status;
            meta.provider_update = None;
        }
        let end = || hub.clear_provider_reload_rollback(S, &ended);
        if within {
            std::thread::scope(|scope| {
                let settings = hub.inner.settings.lock();
                let end = scope.spawn(end);
                std::thread::sleep(STANDS);
                let next = scope.spawn(|| begin(NEWER));
                std::thread::sleep(STANDS);
                drop(settings);
                end.join().unwrap();
                next.join().unwrap();
            });
        } else {
            begin(NEWER);
            end();
        }
        let next = hub.provider_reload_operation(S);
        assert!(next.is_some() && next.as_ref() != Some(&ended), "{next:?}");
        assert_eq!(known(&hub, &mut writes), [(); 3].map(|()| next.clone()));
        // Its own end leaves nothing.
        hub.clear_provider_reload_rollback(S, &next.unwrap());
        assert_eq!(known(&hub, &mut writes), [None, None, None]);
    }
}

/// The store answers late to the undoing of a reload. Meanwhile the session has got
/// another status, so a person could begin another reload, to the same release.
#[tokio::test]
async fn a_late_answer_to_an_undo_spares_the_reload_that_came_after() {
    let late: [fn(&Hub, PreparedProviderReloadRollback, &WorkerSnapshot); 3] = [
        |hub, undo, old| assert!(!hub.commit_provider_reload_rollback(undo, old)),
        |hub, undo, _| hub.abort_provider_reload_rollback(undo, true, true),
        |hub, undo, _| hub.mark_provider_reload_rollback_uncertain(&undo),
    ];
    for status in [Status::Running, Status::Crashed] {
        for (case, answer) in late.iter().enumerate() {
            let health = Arc::new(crate::core::PersistenceHealth::default());
            let (sink, _writes) = StoreSink::channel(64, health);
            let (hub, _runtime, old, _, behavior) = named_reload_fixture(S, Some(sink));
            let begin = || {
                let expected = hub.session_info(S).unwrap().meta;
                let carry = NamedReleaseCarry {
                    session_id: S.into(),
                    auth_generation: 2,
                    version: NEW.0.into(),
                    digest: NEW.1.into(),
                };
                hub.begin_provider_reload(&expected, NEW.0, NEW.1, &behavior, false, Some(&carry))
            };
            begin().unwrap();
            let first = hub.provider_reload_operation(S);
            let undo = hub.prepare_provider_reload_rollback(
                S,
                Some(&old),
                NEW,
                first.as_deref(),
                false,
                None,
            );
            let PrepareProviderReloadRollback::Pending(undo, _answer) = undo else {
                panic!("no undo");
            };
            begin().expect_err("the session still starts");
            hub.set_status(S, status, None);
            begin().expect("another reload begins before the store has answered");
            let second = hub.provider_reload_operation(S);
            assert!(second.is_some() && first != second);

            answer(&hub, *undo, &old);
            let meta = hub.session_info(S).unwrap().meta;
            assert_eq!(
                (&*meta.provider_version, &*meta.provider_generation_digest),
                NEW,
                "{status:?} {case}"
            );
            assert!(meta.provider_update.is_some(), "{status:?} {case}");
            assert_eq!(hub.provider_reload_operation(S), second);
            assert!(!hub.has_active_or_uncertain_provider_reload_rollback(S));
        }
    }
}
