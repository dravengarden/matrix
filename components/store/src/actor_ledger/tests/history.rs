use super::*;
use crate::actor_ledger::history as ledger_history;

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
             +(SELECT count(*) FROM core_objects c WHERE c.digest=o.digest)
             +(SELECT count(*) FROM released_objects r WHERE r.digest=o.digest)"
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
    check_references(&home);
    // Published a month ago, but unreferenced only since now.
    assert_eq!(home.collect_orphans()?, 0);
    home.db.execute(
        "UPDATE released_objects SET at_ms=at_ms-?",
        [7 * DAY + 1000],
    )?;
    home.prune()?;
    assert_eq!(scalar(&home, "SELECT count(*) FROM objects"), 1);
    assert_eq!(home.collect_orphans()?, 1);
    assert!(!path(&replaced).exists());
    assert_eq!(home.cas().read(&kept)?, b"kept");

    // The state drops it, and so do both snapshots after a while.
    for revision in 200..329 {
        recorded(&mut home, &step(revision))?;
    }
    assert_eq!(home.prune()?.references, 1);
    assert_eq!(scalar(&home, "SELECT count(*) FROM log_objects"), 0);
    check_references(&home);
    Ok(())
}

#[test]
fn an_earlier_release_keeps_a_released_object_for_its_grace() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    let object = home.cas().stage(b"released")?;
    let digest = object.digest().to_owned();
    drop(object);
    age(&dir.path().join("objects").join(&digest), 30)?;
    // The only thing the earlier collector asks about a file this old.
    let kept = |home: &HomeWriter| {
        scalar(
            home,
            &format!("SELECT count(*) FROM objects WHERE digest='{digest}' AND refcount>0"),
        )
    };
    let age_release = |home: &HomeWriter| {
        home.db
            .execute("UPDATE released_objects SET at_ms=at_ms-?", [6 * DAY])
    };
    ledger_history::refer(&home.db, &digest)?;
    ledger_history::unrefer(&home.db, &digest)?;
    assert_eq!(kept(&home), 1);
    // Taken up by two and dropped again: the grace starts over.
    age_release(&home)?;
    for step in [ledger_history::refer, ledger_history::refer] {
        step(&home.db, &digest)?;
    }
    ledger_history::unrefer(&home.db, &digest)?;
    assert_eq!(scalar(&home, "SELECT refcount FROM objects"), 2);
    ledger_history::unrefer(&home.db, &digest)?;
    assert_eq!(scalar(&home, "SELECT refcount FROM objects"), 1);
    age_release(&home)?;
    home.prune()?;
    assert_eq!((kept(&home), home.collect_orphans()?), (1, 0));
    age_release(&home)?;
    home.prune()?;
    assert_eq!((kept(&home), home.collect_orphans()?), (0, 1));
    Ok(())
}

#[test]
fn expired_releases_go_in_bounded_steps() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.db.execute_batch(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<600)
            INSERT INTO released_objects SELECT printf('%064d',i),0 FROM n;
         INSERT INTO objects SELECT digest,1 FROM released_objects;",
    )?;
    let left = |home: &HomeWriter| scalar(home, "SELECT count(*) FROM objects");
    // Expired releases alone are reason enough to prune.
    let plan = ledger_history::plan(&home.db)?.expect("something to prune");
    home.apply_prune(&plan)?;
    assert_eq!(left(&home), 600 - 256);
    home.prune()?;
    assert_eq!(left(&home), 0);
    let search: String = home.db.query_row(
        "EXPLAIN QUERY PLAN SELECT rowid FROM released_objects WHERE at_ms<5 LIMIT 256",
        [],
        |row| row.get(3),
    )?;
    assert!(search.contains("released_objects_at"), "{search}");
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

#[test]
fn a_deleted_actor_is_fenced_at_once_and_cleared_in_steps() -> Result<()> {
    const MANY: usize = 600;
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    let backlog: Vec<_> = (0..MANY)
        .map(|_| Message {
            recipient: "gone",
            payload: b"1",
        })
        .collect();
    home.commit(&Transition {
        messages: &backlog,
        ..step(0)
    })?;
    // It also leaves input for a living actor, and effects.
    let ids: Vec<_> = (0..MANY).map(|n| format!("effect-{n}")).collect();
    let effects: Vec<_> = ids
        .iter()
        .map(|effect_id| EffectIntent {
            effect_id,
            reservation: 0,
            ..INTENT
        })
        .collect();
    let input: Vec<_> = (0..MANY)
        .map(|_| Message {
            recipient: "next",
            payload: b"2",
        })
        .collect();
    home.commit(&Transition {
        actor: "gone",
        op_id: "theirs",
        messages: &input,
        effects: &effects,
        ..step(0)
    })?;
    let left = |home: &HomeWriter| {
        [
            "SELECT count(*) FROM deliveries WHERE recipient IN ('gone','next')",
            "SELECT count(*) FROM effects WHERE charged IS NULL",
            "SELECT count(*) FROM messages WHERE payload IN (x'31',x'32')",
        ]
        .map(|sql| scalar(home, sql))
    };
    assert_eq!(left(&home), [1200, 600, 1200]);
    home.replay_journal(RecoveryEvidence {
        deleted: &["gone"],
        revoked: &[],
    })?;
    assert_eq!(left(&home), [1200 - 256, 600 - 256, 1200 - 256]);
    // Nothing that is left can run, or keeps the driver awake.
    let due = home.due_deliveries(now_ms(), 10)?;
    assert_eq!(due.len(), 1);
    assert_eq!((due[0].actor.as_str(), due[0].undelivered), ("user", true));
    home.db
        .execute("DELETE FROM deliveries WHERE recipient='user'", [])?;
    assert_eq!(home.next_delivery_after(Recipients::All, -1)?, None);
    assert!(home.due_deliveries(now_ms(), 10)?.is_empty());

    home.prune()?;
    assert_eq!(left(&home), [0; 3]);
    let answers = "SELECT count(*) FROM deliveries WHERE recipient='user' AND undelivered";
    assert_eq!(scalar(&home, answers), 600 - 256, "one for each message");
    check_references(&home);
    Ok(())
}
