use super::*;

fn install(db: &Journal) {
    db.write_with(|tx| Ok(tx.execute_batch("CREATE TABLE evidence(n INTEGER)")?))
        .unwrap();
}

fn rows(db: &Journal) -> i64 {
    db.read_with(|tx| Ok(tx.query_row("SELECT count(*) FROM evidence", [], |r| r.get(0))?))
        .unwrap()
}

#[test]
fn callback_cannot_poll_an_owner_even_via_a_clone() {
    let (_dir, _, mut db) = fixture();
    prepared(&mut db);
    let other = db.clone();
    let owner = other.take("s").unwrap().owner;
    let mut called = false;
    let result = db.claim_with("s", "a", None, &reference("e"), |_, _| {
        let _ = other.while_owned("s", owner, &mut || called = true);
        Ok(())
    });
    assert!(!called);
    assert!(result.is_err());
    assert!(db.attempt("e").unwrap().is_none());
    assert!(other.while_owned("s", owner, &mut || {}));
}

#[test]
fn target_and_claim_have_one_commit() {
    let (_dir, path, mut db) = fixture();
    prepared(&mut db);
    install(&db);
    let r = reference("e");
    let result = db.claim_with("s", "a", None, &r, |tx, a| {
        assert_eq!(a.number, 1);
        tx.execute(
            "INSERT INTO evidence SELECT number FROM attempts WHERE attempt_id=?",
            [&a.attempt_id],
        )?;
        anyhow::bail!("stale target")
    });
    assert!(result.is_err());
    assert_eq!(rows(&db), 0);
    assert!(db.attempt("e").unwrap().is_none());
    assert_eq!(db.unclaimed(0, 1).unwrap().len(), 1);
    let (a, _) = db
        .claim_with("s", "a", None, &r, |tx, a| {
            assert_eq!(
                tx.execute(
                    "INSERT INTO evidence SELECT number FROM attempts WHERE attempt_id=?",
                    [&a.attempt_id]
                )?,
                1
            );
            Ok(())
        })
        .unwrap();
    assert_eq!(a.number, 1);
    let again = || {
        db.claim_with("s", "a", None, &r, |_, _| panic!("duplicate"))
            .unwrap_err()
    };
    assert!(again().is::<crate::Claimed>());
    // Also when the first one is over and its effect has left the queue.
    db.settle("s", &a, &written()).unwrap();
    assert!(again().is::<crate::Claimed>());
    drop(db);
    let db = Journal::open(&path, &witness(&path)).unwrap();
    assert_eq!(rows(&db), 1);
    assert_eq!(db.attempt("e").unwrap().unwrap().1, a);
}

#[test]
fn evidence_inbox_and_outcome_rollback_and_replay() {
    let (_dir, path, mut db) = fixture();
    prepared(&mut db);
    install(&db);
    let a = claim(&db);
    let outcome = written();
    let settle = |fail: bool| {
        db.settle_with("s",&a,&outcome, |tx,stored| {
        assert_eq!(stored,&a);
        assert_eq!(tx.execute("INSERT INTO evidence SELECT number FROM attempts WHERE outcome IS NOT NULL AND attempt_id=? AND EXISTS(SELECT 1 FROM deliveries WHERE input_id='result:written:e')",[&a.attempt_id])?,1);
        if fail { anyhow::bail!("cursor moved") }
        Ok(())
    })
    };
    assert!(settle(true).is_err());
    assert_eq!(rows(&db), 0);
    assert_eq!(db.attempt("e").unwrap().unwrap().2, None);
    assert!(db.item("a", "result:written:e").unwrap().is_none());
    assert!(
        db.settle_with("other", &a, &outcome, |_, _| panic!("wrong scope"))
            .is_err()
    );
    settle(false).unwrap();
    assert!(settle(true).is_err());
    assert_eq!(rows(&db), 1);
    settle(false).unwrap();
    assert!(
        db.settle_with("s", &a, &unknown(), |_, _| panic!("conflict"))
            .is_err()
    );
    drop(db);
    let db = Journal::open(&path, &witness(&path)).unwrap();
    assert_eq!(rows(&db), 2);
    assert_eq!(db.attempt("e").unwrap().unwrap().2, Some(outcome));
    assert_eq!(
        db.items("a", 0, 10)
            .unwrap()
            .iter()
            .filter(|e| matches!(e.item.input, Input::EffectResult(_)))
            .count(),
        1
    );
}

#[test]
fn ignored_callback_refusals_abort_both_operations() {
    let (_dir, _, mut db) = fixture();
    prepared(&mut db);
    install(&db);
    let result = db.claim_with("s", "a", None, &reference("e"), |tx, _| {
        tx.execute("INSERT INTO evidence VALUES(1)", [])?;
        let _ = tx.execute_batch("DELETE FROM snapshots");
        Ok(())
    });
    assert!(result.is_err());
    assert_eq!(rows(&db), 0);
    let a = claim(&db);
    assert!(
        db.settle_with("s", &a, &written(), |tx, _| {
            let _ = tx.execute_batch("COMMIT");
            Ok(())
        })
        .is_err()
    );
    assert!(
        db.settle_with("s", &a, &written(), |_, _| {
            assert!(db.take("s").is_err());
            Ok(())
        })
        .is_err()
    );
    assert_eq!(db.attempt("e").unwrap().unwrap().2, None);
    assert!(db.item("a", "result:written:e").unwrap().is_none());
}

#[test]
fn secure_writes_restore_the_connection_mode_even_after_refusal() {
    let (_dir, _, db) = fixture();
    install(&db);
    let mode = || {
        db.lock()
            .unwrap()
            .db
            .pragma_query_value(None, "secure_delete", |r| r.get::<_, i64>(0))
            .unwrap()
    };
    for (setting, expected) in [("OFF", 0), ("FAST", 2), ("ON", 1)] {
        db.lock()
            .unwrap()
            .db
            .pragma_update(None, "secure_delete", setting)
            .unwrap();
        db.secure_write_with(|tx| Ok(tx.execute("INSERT INTO evidence VALUES(1)", [])?))
            .unwrap();
        assert_eq!(mode(), expected);
        let result = db.secure_write_with(|tx| {
            tx.execute("DELETE FROM evidence", [])?;
            let _ = tx.pragma_update(None, "secure_delete", false);
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(mode(), expected);
    }
    assert_eq!(rows(&db), 3);
}
