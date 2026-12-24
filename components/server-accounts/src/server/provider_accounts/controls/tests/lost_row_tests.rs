//! A record that is gone from the store never opens an account.
use super::*;

const LOSE: &str = "DELETE FROM provider_account_controls";

fn claude(fake: &Fake) -> SessionMeta {
    for (meta, _) in fake.sessions.lock().values_mut() {
        meta.provider = "claude-code".into();
    }
    meta(fake, "s1")
}

/// One account in `state`, and its record is gone. The record is returned.
async fn lost(state: AccountState) -> (Arc<Fake>, Controls, tempfile::TempDir, Control) {
    let (fake, controls, root) = fixture().await;
    claude(&fake);
    let none = control(&controls).await;
    let entered = controls.enter(&none, state, "test", None, None, false);
    let held = entered.await.unwrap();
    controls.store.execute_for_test(LOSE).await.unwrap();
    (fake, controls, root, held)
}

async fn stored(controls: &Controls) -> Option<Control> {
    controls.store.account_control(ACCOUNT).await.unwrap()
}

fn closed(controls: &Controls, meta: &SessionMeta) {
    assert!(controls.refusal(meta).is_some());
    assert!(controls.parked_reason(meta).is_some());
    assert!(controls.handoff_reason(meta).is_some());
    assert!(controls.revival_gate(meta).is_err());
}

const HELD: [AccountState; 3] = [
    AccountState::VerificationRequired,
    AccountState::Suspended,
    AccountState::Blocked,
];

#[tokio::test]
async fn a_dispatch_that_finds_no_row_stays_parked() {
    for state in HELD {
        let (fake, controls, _root, held) = lost(state).await;
        for _ in 0..2 {
            assert!(controls.before_dispatch("s1").await.is_err());
            closed(&controls, &meta(&fake, "s1"));
            assert_eq!(controls.cache.control(ACCOUNT), Some(held.clone()));
        }
        // Another account goes on.
        let mut other = meta(&fake, "s2");
        other.provider_account_id = "22222222-2222-4222-8222-222222222222".parse().unwrap();
        assert!(controls.revival_gate(&other).is_ok());
    }
}

#[tokio::test]
async fn the_reconciler_stores_the_lost_record_again() {
    for state in HELD {
        let (fake, controls, _root, held) = lost(state).await;
        controls.tick().await;
        assert_eq!(stored(&controls).await, Some(held.clone()));
        closed(&controls, &meta(&fake, "s1"));
        // So the next Controller process knows it as well.
        let next = Controls::new(fake.clone(), controls.store.clone(), Arc::default());
        next.refresh().await.unwrap();
        closed(&next, &meta(&fake, "s1"));
    }
}

#[tokio::test]
async fn the_account_stays_closed_while_the_record_cannot_be_stored_again() {
    let (fake, controls, _root, held) = lost(AccountState::Suspended).await;
    let refuse = "CREATE TRIGGER refuse BEFORE INSERT ON provider_account_controls \
                  BEGIN SELECT RAISE(ABORT, 'refused'); END";
    controls.store.execute_for_test(refuse).await.unwrap();
    // The stop of the account waited for its Machine and still goes out.
    assert!(fake.fences.lock().is_empty());
    fake.connected.lock().insert(meta(&fake, "s1").machine_id);
    controls.tick().await;
    settle(&controls).await;
    assert!(!fake.fences.lock().is_empty(), "the stop did not go out");
    assert_eq!(stored(&controls).await, None);
    closed(&controls, &meta(&fake, "s1"));
    let release = controls.enter(&held, AccountState::Ok, "owner_clear", None, Some(1), false);
    assert_eq!(release.await, Err("unavailable"));
    closed(&controls, &meta(&fake, "s1"));
}

#[tokio::test]
async fn the_check_after_a_restore_keeps_a_lost_record() {
    use crate::file_origin::DataFile;
    let (fake, controls, _root, held) = lost(AccountState::Blocked).await;
    fake.hold_after_restore.store(true, Ordering::Relaxed);
    controls.store.origins().suppose(DataFile::Main, Some(5));
    controls.store.origins().suppose(DataFile::Ledger, None);
    controls.cache.restore.home_opened();
    controls.hold_restored().await;
    assert_eq!(stored(&controls).await, Some(held));
    closed(&controls, &meta(&fake, "s1"));
}

#[tokio::test]
async fn a_release_by_a_person_works_with_and_without_the_row() {
    for state in HELD {
        for noticed in [false, true] {
            let (fake, controls, _root, held) = lost(state).await;
            if noticed {
                controls.refresh().await.unwrap();
            }
            // A release that names another revision is still refused.
            let ok = AccountState::Ok;
            let old = Some(held.revision - 1);
            let refused = controls.enter(&held, ok, "owner_clear", None, old, false);
            assert_eq!(refused.await, Err("revision_conflict"));
            closed(&controls, &meta(&fake, "s1"));
            let revision = Some(held.revision);
            let released = controls.enter(&held, ok, "owner_clear", None, revision, false);
            let released = released.await.unwrap();
            assert_eq!(released.revision, held.revision + 1);
            assert_eq!(stored(&controls).await, Some(released));
            assert!(controls.revival_gate(&meta(&fake, "s1")).is_ok());
            assert!(controls.before_dispatch("s1").await.is_ok());
        }
    }
}

/// Without the lost revision the new hold would count as older than the known
/// open record and be ignored.
#[tokio::test]
async fn a_new_hold_or_block_over_a_lost_open_record_closes_the_account() {
    for block in [false, true] {
        let (fake, controls, _root, open) = lost(AccountState::Ok).await;
        assert!(controls.before_dispatch("s1").await.is_ok());
        let state = if block {
            let state = AccountState::Blocked;
            let entered = controls.enter(&open, state, "owner_block", None, None, false);
            entered.await.unwrap();
            state
        } else {
            let hold = policy::Transition {
                state: AccountState::VerificationRequired,
                reason: "test".into(),
                stop_units: false,
                until_ms: None,
            };
            let raised = controls.raise(ACCOUNT, "owner", "claude-code", &hold);
            assert!(raised.await.unwrap());
            hold.state
        };
        let now = stored(&controls).await.unwrap();
        assert_eq!((now.state, now.revision), (state, open.revision + 1));
        closed(&controls, &meta(&fake, "s1"));
    }
}

#[tokio::test]
async fn a_late_load_without_the_row_changes_nothing() {
    let (fake, controls, _root, held) = lost(AccountState::Blocked).await;
    let started = controls.cache.loads_started.fetch_add(1, Ordering::AcqRel) + 1;
    controls
        .apply(started, Ok((Vec::new(), Vec::new())))
        .unwrap();
    assert_eq!(controls.cache.control(ACCOUNT), Some(held));
    closed(&controls, &meta(&fake, "s1"));
}

/// Asked before a sign-in, a new session and a usage reading.
#[tokio::test]
async fn a_lost_block_still_refuses_and_an_unblock_ends_it() {
    let (_fake, controls, _root, held) = lost(AccountState::Blocked).await;
    let (cache, store) = (&controls.cache, &controls.store);
    assert_eq!(cache.blocked(store, ACCOUNT).await, Ok(true));
    let revision = Some(held.revision);
    let ok = AccountState::Ok;
    let unblocked = controls.enter(&held, ok, "owner_unblock", None, revision, false);
    unblocked.await.unwrap();
    assert_eq!(cache.blocked(store, ACCOUNT).await, Ok(false));
}
