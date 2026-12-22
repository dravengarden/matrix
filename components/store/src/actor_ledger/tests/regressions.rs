use super::*;

const DELETED: RecoveryEvidence<'static> = RecoveryEvidence {
    deleted: &["user"],
    revoked: &[],
};

#[test]
fn tombstones_release_unsent_only_and_evidence_settles_deleted_once() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.commit(&Transition {
        effects: &[
            EffectIntent {
                reservation: 4,
                class: EffectClass::Idempotent,
                ..INTENT
            },
            EffectIntent {
                effect_id: "never",
                reservation: 3,
                ..INTENT
            },
            EffectIntent {
                effect_id: "unclaimed",
                reservation: 3,
                ..INTENT
            },
        ],
        ..request(1)
    })?;
    let sent = start(&mut home)?;
    home.mark_may_have_sent(&sent)?;
    let other = home.effect(AUTH, "never")?;
    let running = home.start_attempt(&other.attempt)?;
    assert!(
        home.replay_journal(RecoveryEvidence {
            deleted: &["user", ""],
            ..EMPTY
        })
        .is_err()
    );
    assert_eq!(budget(&home), (10, 0));
    home.replay_journal(DELETED)?;
    home.replay_journal(DELETED)?;
    assert_eq!(budget(&home), (4, 0));
    assert_eq!(
        scalar(
            &home,
            "SELECT count(*) FROM effects WHERE execution='Stopped' AND charged=0"
        ),
        2
    );
    assert!(home.mark_may_have_sent(&running).is_err());
    assert!(home.complete(&sent, EffectOutcome::Applied, 4).is_err());
    drop(home);
    let mut home = open(dir.path())?;
    assert!(
        home.settle_with_evidence(&sent, EffectOutcome::Applied, 4, "receipt")
            .is_err()
    );
    let current = Attempt {
        home_epoch: home.epoch()?,
        ..sent
    };
    home.settle_with_evidence(&current, EffectOutcome::Applied, 4, "receipt")?;
    assert_eq!(budget(&home), (0, 4));
    assert!(
        home.settle_with_evidence(&current, EffectOutcome::Applied, 4, "receipt")
            .is_err()
    );
    assert!(home.start_attempt(&current).is_err());
    assert_eq!(
        scalar(
            &home,
            "SELECT count(*) FROM effects WHERE evidence_ref='receipt'"
        ),
        1
    );
    Ok(())
}

#[test]
fn restore_tombstone_cannot_establish_non_dispatch() -> Result<()> {
    let dir = tempdir()?;
    let snapshot = tempdir()?;
    let mut home = open(dir.path())?;
    home.commit(&request(1))?;
    home.checkpoints()
        .backup()?
        .vacuum_into(&snapshot.path().join("home.sqlite3"))?;
    let sent = start(&mut home)?;
    home.mark_may_have_sent(&sent)?;
    let restored = HomeWriter::open(
        snapshot.path(),
        10,
        2,
        Startup::Restore { epoch_floor: 1 },
        DELETED,
    )?;
    assert_eq!(budget(&restored), (10, 0));
    assert_eq!(
        scalar(
            &restored,
            "SELECT count(*) FROM effects WHERE may_have_sent AND outcome='Unknown' AND charged IS NULL"
        ),
        1
    );
    Ok(())
}

#[test]
fn cancellation_fences_stale_generations_and_claimed_sends() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.commit(&request(1))?;
    let prior = home.effect(AUTH, "send")?.attempt;
    let current = home.start_attempt(&prior)?;
    assert!(home.cancel_never_sent(&prior).is_err());
    assert_eq!(budget(&home), (10, 0));
    home.cancel_never_sent(&current)?;
    assert_eq!(budget(&home), (0, 0));
    assert!(home.mark_may_have_sent(&current).is_err());
    assert!(home.cancel_never_sent(&current).is_err());
    assert_eq!(home.effect(AUTH, "send")?.charged, Some(0));
    Ok(())
}

#[test]
fn abandoned_class_three_needs_conclusive_evidence_and_never_restarts() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.commit(&request(1))?;
    let attempt = start(&mut home)?;
    home.mark_may_have_sent(&attempt)?;
    assert!(home.cancel_never_sent(&attempt).is_err());
    assert!(
        home.settle_with_evidence(&attempt, EffectOutcome::Applied, 9, "proof")
            .is_err()
    );
    home.worker_lost(&attempt)?;
    assert!(
        home.settle_with_evidence(&attempt, EffectOutcome::Unknown, 9, "proof")
            .is_err()
    );
    assert!(
        home.settle_with_evidence(&attempt, EffectOutcome::Applied, 9, " ")
            .is_err()
    );
    assert!(
        home.settle_with_evidence(
            &Attempt {
                attempt_generation: 0,
                ..attempt.clone()
            },
            EffectOutcome::Applied,
            9,
            "proof"
        )
        .is_err()
    );
    assert_eq!(budget(&home), (10, 0));
    home.settle_with_evidence(&attempt, EffectOutcome::Applied, 9, "proof")?;
    assert_eq!(budget(&home), (0, 9));
    assert!(home.start_attempt(&attempt).is_err());
    drop(home);
    let mut home = open(dir.path())?;
    let effect = home.effect(AUTH, "send")?;
    assert_eq!(effect.charged, Some(9));
    assert!(home.start_attempt(&effect.attempt).is_err());
    Ok(())
}

#[test]
fn outstanding_reservations_cross_midnight_but_settled_spend_resets() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.commit(&Transition {
        effects: &[EffectIntent {
            reservation: 6,
            ..INTENT
        }],
        ..request(1)
    })?;
    // Move the reservation to yesterday, preserving the foreign key.
    home.db.execute_batch(
        "INSERT INTO budget SELECT day-1,reserved,4 FROM budget;
        UPDATE effects SET day=day-1;
        DELETE FROM budget WHERE day NOT IN (SELECT day FROM effects);",
    )?;
    let new = Transition {
        op_id: "next",
        expected_revision: 1,
        effects: &[EffectIntent {
            effect_id: "next",
            reservation: 5,
            ..INTENT
        }],
        ..request(1)
    };
    assert!(home.commit(&new).is_err());
    assert_eq!(budget(&home), (6, 4));
    home.commit(&Transition {
        effects: &[EffectIntent {
            effect_id: "next",
            reservation: 4,
            ..INTENT
        }],
        ..new
    })?;
    assert_eq!(budget(&home), (10, 4));
    Ok(())
}

#[test]
fn retry_retains_send_history_across_loss_before_second_dispatch() -> Result<()> {
    for (class, expected) in [
        (EffectClass::Idempotent, EffectOutcome::Unknown),
        (EffectClass::Authoritative, EffectOutcome::NotApplied),
    ] {
        let dir = tempdir()?;
        let mut home = open(dir.path())?;
        home.commit(&Transition {
            effects: &[EffectIntent { class, ..INTENT }],
            ..request(1)
        })?;
        let first = start(&mut home)?;
        home.mark_may_have_sent(&first)?;
        home.worker_lost(&first)?;
        home.reconcile_retry(&first)?;
        let prepared = home.effect(AUTH, "send")?;
        assert!(prepared.may_have_sent);
        assert_eq!(prepared.outcome, expected);
        assert!(home.cancel_never_sent(&first).is_err());
        let second = start(&mut home)?;
        assert!(home.complete(&second, EffectOutcome::Applied, 5).is_err());
        drop(home);
        let mut home = open(dir.path())?;
        let recovered = home.effect(AUTH, "send")?;
        assert_eq!(recovered.outcome, expected);
        assert!(recovered.may_have_sent);
        assert_eq!(recovered.sent_generation, Some(first.attempt_generation));
        let third = start(&mut home)?;
        home.mark_may_have_sent(&third)?;
        assert!(home.mark_may_have_sent(&third).is_err());
        assert_eq!(
            home.effect(AUTH, "send")?.sent_generation,
            Some(third.attempt_generation)
        );
        home.complete(&third, EffectOutcome::Applied, 8)?;
        assert_eq!(budget(&home), (0, 8));
    }
    Ok(())
}

#[test]
fn conclusive_overrun_persists_and_blocks_further_admission() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.commit(&request(1))?;
    let attempt = start(&mut home)?;
    home.mark_may_have_sent(&attempt)?;
    let error = home
        .complete(&attempt, EffectOutcome::Applied, -1)
        .unwrap_err();
    assert_eq!(
        error.downcast_ref::<NegativeCharge>(),
        Some(&NegativeCharge(-1))
    );
    assert_eq!(budget(&home), (10, 0));
    home.complete(&attempt, EffectOutcome::Applied, 15)?;
    drop(home);
    let mut home = open(dir.path())?;
    assert_eq!(home.effect(AUTH, "send")?.charged, Some(15));
    assert_eq!(budget(&home), (0, 15));
    assert!(
        home.commit(&Transition {
            effects: &[EffectIntent {
                effect_id: "new",
                reservation: 1,
                ..INTENT
            }],
            expected_revision: 1,
            op_id: "new",
            ..request(2)
        })
        .is_err()
    );
    assert_eq!(budget(&home), (0, 15));
    Ok(())
}

#[test]
fn cleanup_survives_renewal_deletion_and_reopen_once_per_generation() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.commit(&request(1))?;
    let expiry = now_ms() + DAY;
    let token = home.bind(1, "gpu", "scope", "user", expiry)?;
    let renewed = home.renew(&token, expiry + 10)?;
    assert!(home.renew(&token, expiry + 5).is_err());
    assert!(home.revoke(&token)?);
    assert!(!home.revoke(&renewed)?);
    assert!(home.validate_binding(&renewed).is_err());
    let second = home.bind(1, "gpu", "scope", "user", expiry)?;
    let other = home.bind(1, "tab", "scope", "user", expiry)?;
    home.replay_journal(DELETED)?;
    assert!(home.validate_binding(&second).is_err());
    assert!(home.revoke(&second)?);
    drop(home);
    let mut home = open(dir.path())?;
    assert!(!home.revoke(&second)?);
    assert!(home.revoke(&other)?);
    assert!(!home.revoke(&other)?);
    Ok(())
}

#[test]
fn restaging_an_old_orphan_restarts_grace_after_the_pin_drops() -> Result<()> {
    let dir = tempdir()?;
    let home = open(dir.path())?;
    let digest = home.cas().stage(b"orphan")?.digest().to_owned();
    let path = dir.path().join("objects").join(&digest);
    age(&path, 8)?;
    drop(home.cas().stage(b"orphan")?);
    assert_eq!(home.collect_orphans()?, 0);
    assert_eq!(home.cas().read(&digest)?, b"orphan");
    age(&path, 7)?;
    assert_eq!(home.collect_orphans()?, 1);
    Ok(())
}

#[test]
fn original_home_upgrades_without_losing_a_retry_reservation() -> Result<()> {
    let dir = tempdir()?;
    let db = Connection::open(dir.path().join("home.sqlite3"))?;
    db.execute_batch(include_str!("../schema.sql"))?;
    db.execute_batch(
        "INSERT INTO home VALUES(1,1,10);
        INSERT INTO actors VALUES('user','owner/session',1,x'');
        INSERT INTO log VALUES(1,'user',1,x'');
        INSERT INTO budget VALUES(0,10,0);
        INSERT INTO effects(effect_id,receipt,class,payload,day,cost,attempt_generation,outcome)
          VALUES('send',1,1,x'',0,10,1,'NotApplied');",
    )?;
    drop(db);
    let mut home = open(dir.path())?;
    let effect = home.effect(AUTH, "send")?;
    assert!(effect.may_have_sent);
    assert_eq!(effect.outcome, EffectOutcome::Unknown);
    assert!(home.cancel_never_sent(&effect.attempt).is_err());
    let retry = start(&mut home)?;
    home.mark_may_have_sent(&retry)?;
    home.complete(&retry, EffectOutcome::Applied, 7)?;
    assert_eq!(budget(&home), (0, 7));
    Ok(())
}

#[test]
fn origin_recovers_a_rollback_journal_left_by_a_crash() -> Result<()> {
    let dir = tempdir()?;
    let crashed = tempdir()?;
    open(dir.path())?
        .checkpoints()
        .backup()?
        .vacuum_into(&dir.path().join("copy"))?;
    let db = Connection::open(dir.path().join("copy"))?;
    // Spill an open transaction to disk, then keep the files as a crash would.
    db.execute_batch(
        "PRAGMA journal_mode=DELETE; PRAGMA cache_size=1; BEGIN;
        UPDATE home SET epoch=99;
        WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<500)
        INSERT INTO deleted SELECT hex(randomblob(500)) FROM n;",
    )?;
    let ledger = crashed.path().join("home.sqlite3");
    fs::copy(dir.path().join("copy"), &ledger)?;
    fs::copy(
        dir.path().join("copy-journal"),
        crashed.path().join("home.sqlite3-journal"),
    )?;
    assert!(
        Connection::open_with_flags(&ledger, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?
            .query_row("SELECT epoch FROM home", [], |row| row.get::<_, i64>(0))
            .is_err()
    );
    assert_eq!(
        LedgerOrigin::read(crashed.path())?,
        Some(LedgerOrigin {
            epoch: 1,
            snapshot: true
        })
    );
    Ok(())
}
