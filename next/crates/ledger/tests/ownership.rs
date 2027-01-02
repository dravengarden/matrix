//! Exercise the real authority against the journal, using its fake clock and policy.
#![allow(clippy::disallowed_methods)]
#[path = "../../account-authority/tests/common/mod.rs"]
mod common;
use account_authority::{Authority, Owner, Store};
use common::{ACCOUNT, MINUTE, Time, carried, policy, start, steps};
use ledger::Journal;
use std::{fs, sync::mpsc, time::Duration};

#[test]
fn poll_completes_while_a_write_is_still_open() {
    let root = tempfile::tempdir().unwrap();
    let db = Journal::create(&root.path().join("data"), &root.path().join("stamp")).unwrap();
    let owner = db.take(ACCOUNT).unwrap().owner;
    let (done, completion) = mpsc::channel();
    std::thread::scope(|scope| {
        db.write_with(|tx| {
            tx.execute_batch(
                "CREATE TABLE private_data(n INTEGER); INSERT INTO private_data VALUES(1)",
            )?;
            let other = db.clone();
            scope.spawn(move || {
                let mut called = false;
                let owned = other.while_owned(ACCOUNT, owner, &mut || called = true);
                done.send((owned, called)).unwrap();
            });
            assert_eq!(
                completion.recv_timeout(Duration::from_secs(2)).unwrap(),
                (true, true)
            );
            Ok(())
        })
        .unwrap();
    });
}

#[test]
fn every_release_requires_a_fresh_older_open_even_at_the_same_floor() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("data");
    let stamp = root.path().join("stamp");
    let time = Time::default();
    {
        let db = Journal::create(&path, &stamp).unwrap();
        let authority = Authority::new(db.clone(), time.clone());
        authority
            .open(ACCOUNT, policy(), &[], db.older(ACCOUNT).unwrap())
            .unwrap();
        for step in steps(carried()) {
            authority.handover(ACCOUNT, 1, step).unwrap();
        }
        time.pass(11 * MINUTE);
        let _lease = authority.admit(ACCOUNT, &start("a", 1)).unwrap();
        assert!(authority.state(ACCOUNT).unwrap().leaving.is_some());
    }
    for pass in 0..2 {
        fs::remove_file(&stamp).unwrap();
        let db = Journal::open(&path, &stamp).unwrap();
        assert!(db.older(ACCOUNT).is_err());
        db.release("reviewer", 42).unwrap();
        drop(db);
        let db = Journal::open(&path, &stamp).unwrap();
        let authority = Authority::new(db.clone(), time.clone());
        assert!(authority.open(ACCOUNT, policy(), &[], None).is_err());
        if pass == 0 {
            assert!(authority.open(ACCOUNT, policy(), &[], Some(41)).is_err());
        }
        let taken = db.take(ACCOUNT).unwrap();
        assert!(
            db.save(ACCOUNT, taken.owner, &taken.state.unwrap())
                .is_err()
        );
        let older = db.older(ACCOUNT).unwrap();
        assert_eq!(older, Some(42));
        authority.open(ACCOUNT, policy(), &[], older).unwrap();
        let state = authority.state(ACCOUNT).unwrap();
        assert_eq!(state.owner, Owner::Unknown);
        assert_eq!(state.lost, 42);
        assert!(state.all_anew && state.leaving.is_none());
        assert!(state.used.spent && state.sessions["a"].used.spent);
        assert!(
            state
                .holds
                .iter()
                .any(|h| h.reason == "older_copy" && h.since.run == state.run)
        );
        assert_eq!(db.older(ACCOUNT).unwrap(), None);
        assert_eq!(db.older("other").unwrap(), Some(42));
    }
}
