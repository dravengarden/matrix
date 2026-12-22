use super::*;

fn step(revision: i64) -> Transition<'static> {
    Transition {
        op_id: Box::leak(format!("op-{revision}").into_boxed_str()),
        expected_revision: revision,
        messages: &[],
        wakes: &[],
        effects: &[],
        ..request(1)
    }
}

fn recorded(home: &mut HomeWriter, transition: &Transition<'_>) -> Result<Receipt> {
    home.commit_turn(
        transition,
        TurnMeta {
            record: Some(b"input"),
            ..TurnMeta::default()
        },
    )
}

/// The refcount of every Object equals the rows that refer to it.
fn check_references(home: &HomeWriter) {
    assert_eq!(
        scalar(
            home,
            "SELECT count(*) FROM objects o WHERE refcount<>
             (SELECT count(*) FROM log_objects l WHERE l.digest=o.digest)
             +(SELECT count(*) FROM core_objects c WHERE c.digest=o.digest)"
        ),
        0
    );
    assert_eq!(
        scalar(home, "SELECT count(*) FROM pragma_foreign_key_check"),
        0
    );
}

#[test]
fn pruning_keeps_two_snapshots_receipts_and_outstanding_work() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    // The first transition leaves a message, a wake and an effect behind.
    recorded(&mut home, &request(1))?;
    for revision in 1..200 {
        recorded(&mut home, &step(revision))?;
    }
    assert_eq!(
        scalar(
            &home,
            "SELECT count(*) FROM history WHERE state IS NOT NULL"
        ),
        4,
        "at 1, 65, 129 and 193"
    );
    assert_eq!(home.prune()?.history, 128);
    assert_eq!(scalar(&home, "SELECT min(revision) FROM history"), 129);
    assert_eq!(home.prune()?, Pruned::default());
    // Every receipt still replays, and the work of the first is untouched.
    assert_eq!(scalar(&home, "SELECT count(*) FROM log"), 200);
    assert!(home.commit(&request(1))?.replay);
    assert!(recorded(&mut home, &step(7))?.replay);
    assert_eq!(home.due_deliveries(now_ms(), 10)?.len(), 2);
    let attempt = start(&mut home)?;
    home.mark_may_have_sent(&attempt)?;
    home.complete(&attempt, EffectOutcome::Applied, 1)?;

    // Once operations expire their receipts go too, but never an effect's
    // identity.
    home.db.execute("UPDATE seen_ops SET created_at_ms=0", [])?;
    recorded(&mut home, &step(200))?;
    home.db.execute("DELETE FROM deliveries", [])?;
    home.prune()?;
    assert_eq!(
        scalar(&home, "SELECT count(*) FROM log"),
        scalar(&home, "SELECT count(*) FROM history") + 1
    );
    let effect = home.effect(AUTH, "send")?;
    assert_eq!((effect.charged, effect.payload.len()), (Some(1), 0));
    check_references(&home);
    Ok(())
}

#[test]
fn replaced_objects_are_collected_after_grace_and_kept_ones_are_not() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    let path = |digest: &str| dir.path().join("objects").join(digest);
    let kept = [home.cas().stage(b"kept")?];
    let state = format!(r#"{{"state":"{}"}}"#, kept[0].digest());
    recorded(
        &mut home,
        &Transition {
            objects: &kept,
            state: state.as_bytes(),
            ..step(0)
        },
    )?;
    let replaced = [home.cas().stage(b"replaced")?];
    recorded(
        &mut home,
        &Transition {
            objects: &replaced,
            state: state.as_bytes(),
            ..step(1)
        },
    )?;
    let [kept, replaced] = [kept, replaced].map(|[object]| object.digest().to_owned());
    for revision in 2..200 {
        recorded(
            &mut home,
            &Transition {
                state: state.as_bytes(),
                ..step(revision)
            },
        )?;
    }
    age(&path(&kept), 30)?;
    age(&path(&replaced), 30)?;
    assert_eq!(home.prune()?.references, 1);
    assert_eq!(scalar(&home, "SELECT count(*) FROM objects"), 1);
    check_references(&home);
    // Published a month ago, but unreferenced only since now.
    assert_eq!(home.collect_orphans()?, 0);
    home.db.execute(
        "UPDATE released_objects SET at_ms=at_ms-?",
        [7 * DAY + 1000],
    )?;
    assert_eq!(home.collect_orphans()?, 1);
    assert!(!path(&replaced).exists());
    assert_eq!(home.cas().read(&kept)?, b"kept");

    // The state drops it, and so do both snapshots after a while.
    for revision in 200..329 {
        recorded(&mut home, &step(revision))?;
    }
    assert_eq!(home.prune()?.references, 1);
    assert_eq!(scalar(&home, "SELECT count(*) FROM objects"), 0);
    Ok(())
}

#[test]
fn an_object_in_undelivered_work_survives_pruning() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    let objects = [home.cas().stage(b"attachment")?];
    recorded(
        &mut home,
        &Transition {
            objects: &objects,
            ..request(1)
        },
    )?;
    for revision in 1..200 {
        recorded(&mut home, &step(revision))?;
    }
    assert_eq!(home.prune()?.references, 0);
    home.db.execute("DELETE FROM deliveries", [])?;
    assert_eq!(home.prune()?.references, 0, "the effect is not settled");
    home.cancel_never_sent(&home.effect(AUTH, "send")?.attempt)?;
    assert_eq!(home.prune()?.references, 1);
    Ok(())
}

#[test]
fn a_deleted_actor_leaves_no_history() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    let objects = [home.cas().stage(b"private")?];
    recorded(
        &mut home,
        &Transition {
            objects: &objects,
            state: objects[0].digest().as_bytes(),
            ..step(0)
        },
    )?;
    home.replay_journal(RecoveryEvidence {
        deleted: &["user"],
        revoked: &[],
    })?;
    assert_eq!(
        home.prune()?,
        Pruned {
            history: 1,
            references: 1,
            receipts: 0
        }
    );
    check_references(&home);
    Ok(())
}

#[test]
fn a_message_to_a_deleted_actor_answers_the_sender() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    let send = |payload, op_id, revision| -> Transition<'static> {
        Transition {
            messages: payload,
            op_id,
            ..step(revision)
        }
    };
    const WAITING: &[Message<'static>] = &[Message {
        recipient: "gone",
        payload: b"\"early\"",
    }];
    const LATE: &[Message<'static>] = &[
        Message {
            recipient: "gone",
            payload: b"\"late\"",
        },
        Message {
            recipient: "next",
            payload: b"\"fine\"",
        },
    ];
    home.commit(&send(WAITING, "early", 0))?;
    home.replay_journal(RecoveryEvidence {
        deleted: &["gone"],
        revoked: &[],
    })?;
    assert_eq!(home.commit(&send(LATE, "late", 1))?.revision, 2);
    drop(home);
    let home = open(dir.path())?;
    let mut query = home.db.prepare(
        "SELECT recipient,undelivered,CAST(payload AS TEXT) FROM deliveries ORDER BY id",
    )?;
    let queued: Vec<(String, bool, String)> = query
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<Result<_, _>>()?;
    let reply = |payload: &str| {
        let value = serde_json::json!({"type":"matrix.undelivered","recipient":"gone",
            "reason":"recipient deleted","payload":payload});
        ("user".to_owned(), true, value.to_string())
    };
    assert_eq!(
        queued,
        [
            reply("early"),
            reply("late"),
            ("next".to_owned(), false, "\"fine\"".to_owned())
        ]
    );
    let due = home.due_deliveries(now_ms(), 10)?;
    assert!(due.iter().any(|d| d.actor == "user" && d.undelivered));
    Ok(())
}
