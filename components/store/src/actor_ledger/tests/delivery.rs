use super::*;

fn plain(epoch: i64, op_id: &'static str, revision: i64) -> Transition<'static> {
    Transition {
        op_id,
        expected_revision: revision,
        messages: &[],
        wakes: &[],
        effects: &[],
        ..request(epoch)
    }
}

const HANDLED: &[(&str, &str)] = &[("pack", "start")];
const START: EffectIntent<'static> = EffectIntent {
    effect_id: "start",
    class: EffectClass::Unverifiable,
    payload: br#"{"kind":"start"}"#,
    reservation: 0,
};

fn in_pack(delivery: Option<i64>) -> TurnMeta<'static> {
    TurnMeta {
        component: Some("pack"),
        delivery,
        ..TurnMeta::default()
    }
}

#[test]
fn a_turn_takes_its_delivery_in_the_same_transaction() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    let epoch = home.epoch()?;
    home.commit_turn(
        &Transition {
            effects: &[],
            ..request(epoch)
        },
        in_pack(None),
    )?;
    // The wake was due at 1, before the message was even committed.
    let due = home.due_deliveries(now_ms(), 10)?;
    let seen: Vec<_> = due
        .iter()
        .map(|d| (d.kind, d.actor.as_str(), d.payload.as_slice(), d.at_ms))
        .collect();
    assert_eq!(
        seen,
        [
            (DeliveryKind::Message, "next", &b"go"[..], 0),
            (DeliveryKind::Wake, "user", &b"run"[..], 1)
        ]
    );
    assert_eq!(due[0].component.as_deref(), Some("pack"));
    assert_eq!(due[0].op_id, "matrix.message.1.1");
    assert_eq!(home.due_deliveries(0, 10)?.len(), 1, "the wake is not due");

    // A refused transition leaves the entry queued.
    let id = due[0].id;
    let take = |home: &mut HomeWriter, op_id, revision| {
        home.commit_turn(
            &Transition {
                actor: "next",
                ..plain(epoch, op_id, revision)
            },
            in_pack(Some(id)),
        )
    };
    assert!(take(&mut home, "stale", 7).is_err());
    drop(home);
    let mut home = open(dir.path())?;
    let epoch = home.epoch()?;
    let again = home.due_deliveries(now_ms(), 10)?;
    assert_eq!(again[0].op_id, "matrix.message.1.1", "stable over restart");
    let taken = Transition {
        actor: "next",
        ..plain(epoch, "taken", 0)
    };
    home.commit_turn(&taken, in_pack(Some(id)))?;
    let twice = Transition {
        actor: "next",
        ..plain(epoch, "twice", 1)
    };
    let error = home.commit_turn(&twice, in_pack(Some(id))).unwrap_err();
    assert_eq!(error.to_string(), "delivery already taken");
    assert_eq!(home.delivery_counts()?.pending, 1);
    Ok(())
}

#[test]
fn deliveries_wait_park_and_resolve() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    let epoch = home.epoch()?;
    let two = [
        Message {
            recipient: "next",
            payload: b"1",
        },
        Message {
            recipient: "next",
            payload: b"2",
        },
    ];
    home.commit(&Transition {
        messages: &two,
        ..plain(epoch, "op", 0)
    })?;
    let first = home.due_deliveries(5, 10)?;
    assert_eq!(first.len(), 1, "one entry per actor");
    home.delivery_failed(first[0].id, 1, 100, false, "busy")?;
    assert_eq!(home.due_deliveries(5, 10)?[0].payload, b"2");
    assert_eq!(home.next_delivery_after(Recipients::All, -1)?, Some(0));
    home.delivery_failed(first[0].id, 2, 0, true, &"x".repeat(900))?;
    let parked = home.parked_deliveries(10)?;
    assert_eq!((parked.len(), parked[0].attempts), (1, 2));
    assert_eq!(parked[0].error.as_ref().unwrap().len(), 500);
    assert_eq!(home.due_deliveries(500, 10)?[0].payload, b"2");
    assert!(home.resolve_parked(first[0].id, true)?);
    assert!(
        !home.resolve_parked(first[0].id, false)?,
        "no longer parked"
    );
    assert_eq!(home.due_deliveries(500, 10)?[0].payload, b"1");
    home.replay_journal(RecoveryEvidence {
        deleted: &["next"],
        revoked: &[],
    })?;
    // Nothing waits for the deleted actor. Its sender has an answer to each.
    let due = home.due_deliveries(500, 10)?;
    assert_eq!((due[0].actor.as_str(), due[0].undelivered), ("user", true));
    let answers = "SELECT count(*) FROM deliveries WHERE recipient='user' AND undelivered";
    assert_eq!(scalar(&home, answers), 2);
    let counts = home.delivery_counts()?;
    assert_eq!((counts.pending, counts.parked), (2, 0));
    Ok(())
}

/// More actors than places always have a new message. A wake and a retry of others
/// still get their turn, and nobody's messages change their order.
#[test]
fn constant_messages_keep_no_wake_and_no_retry_out() -> Result<()> {
    const PLACES: usize = 16;
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    let epoch = home.epoch()?;
    let busy: Vec<_> = (0..PLACES + 4).map(|n| format!("busy-{n}")).collect();
    let mut sent = 0;
    let mut send = |home: &mut HomeWriter, to: &[String], wakes: &[Wake<'_>]| -> Result<()> {
        let payload = format!("{sent:04}");
        let messages: Vec<_> = to
            .iter()
            .map(|recipient| Message {
                recipient,
                payload: payload.as_bytes(),
            })
            .collect();
        home.commit(&Transition {
            op_id: &format!("send/{sent}"),
            messages: &messages,
            wakes,
            ..plain(epoch, "", sent)
        })?;
        sent += 1;
        Ok(())
    };
    send(&mut home, &busy, &[])?;
    send(&mut home, &busy, &[])?;
    let wake = Wake {
        at_ms: 1,
        payload: b"run",
    };
    send(&mut home, &["again".into()], &[wake])?;
    let retry = scalar(&home, "SELECT id FROM deliveries WHERE recipient='again'");
    home.delivery_failed(retry, 1, 2, false, "busy")?;

    let now = now_ms();
    let mut heard = std::collections::BTreeMap::<String, Vec<Vec<u8>>>::new();
    for _ in 0..10 {
        let due = home.due_deliveries(now, PLACES)?;
        assert_eq!(due.len(), PLACES, "no place stays free");
        for one in due {
            home.delivery_done(one.id)?;
            heard.entry(one.actor).or_default().push(one.payload);
        }
        send(&mut home, &busy, &[])?;
    }
    assert_eq!(heard.get("user"), Some(&vec![b"run".to_vec()]));
    assert_eq!(heard.get("again"), Some(&vec![b"0002".to_vec()]));
    for actor in &busy {
        assert!(heard[actor].len() > 1, "{actor}");
        assert!(heard[actor].is_sorted(), "{actor}");
    }
    Ok(())
}

#[test]
fn an_actor_keeps_its_component_and_only_handled_effects_are_due() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    let epoch = home.epoch()?;
    let effects = [
        START,
        EffectIntent {
            reservation: 0,
            ..INTENT
        },
    ];
    home.commit_turn(
        &Transition {
            effects: &effects,
            ..plain(epoch, "op", 0)
        },
        in_pack(None),
    )?;
    let error = home
        .commit_turn(
            &plain(epoch, "other", 1),
            TurnMeta {
                component: Some("other"),
                ..TurnMeta::default()
            },
        )
        .unwrap_err();
    assert_eq!(error.to_string(), "component mismatch");
    let now = now_ms();
    assert!(home.due_effects(&[("other", "start")], now, 9)?.is_empty());
    let due = home.due_effects(HANDLED, now, 9)?;
    assert_eq!((due.len(), due[0].kind.as_str()), (1, "start"));
    home.effect_failed("start", now + 5, "later")?;
    assert!(home.due_effects(HANDLED, now, 9)?.is_empty());
    let attempt = home.start_attempt(&due[0].attempt)?;
    home.mark_may_have_sent(&attempt)?;
    home.worker_lost(&attempt)?;
    let due = home.due_effects(HANDLED, now + 5, 9)?;
    assert_eq!(
        (due[0].execution, due[0].attempts),
        (ExecutionState::Abandoned, 1)
    );
    home.report_abandoned(&due[0].attempt, b"{}")?;
    assert!(home.due_effects(HANDLED, now + 5, 9)?.is_empty());
    assert!(home.report_abandoned(&due[0].attempt, b"{}").is_err());
    assert_eq!(home.due_deliveries(now, 9)?[0].kind, DeliveryKind::Effect);
    assert_eq!(home.effect(AUTH, "start")?.outcome, EffectOutcome::Unknown);
    Ok(())
}

/// About a day of failures ends the tries, and proves nothing about the outcome.
/// Waiting for something known is no try.
#[test]
fn an_effect_that_fails_for_a_day_is_held_with_an_unknown_outcome() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    let epoch = home.epoch()?;
    let start = Transition {
        effects: &[START],
        ..plain(epoch, "op", 0)
    };
    home.commit_turn(&start, in_pack(None))?;
    let now = now_ms();
    for _ in 0..2 * MOST_TRIES {
        home.effect_waits("start", now, "not ready")?;
    }
    assert_eq!(home.due_effects(HANDLED, now, 9)?[0].attempts, 0);
    assert!(!home.release_effect("start")?, "nothing holds it");

    let attempt = home.due_effects(HANDLED, now, 9)?[0].attempt.clone();
    let attempt = home.start_attempt(&attempt)?;
    home.mark_may_have_sent(&attempt)?;
    home.worker_lost(&attempt)?;
    let before = home.effect(AUTH, "start")?;
    for tried in 0..MOST_TRIES {
        assert_eq!(home.due_effects(HANDLED, now, 9)?[0].attempts, tried);
        assert_eq!(alarms(&home)?, []);
        home.effect_failed("start", now, "no answer")?;
    }
    let told = [told("attempts", "effects>user", MOST_TRIES)];
    assert_eq!(alarms(&home)?, told);
    drop(home);
    let mut home = open(dir.path())?;
    assert!(home.due_effects(HANDLED, i64::MAX, 9)?.is_empty());
    let held = home.effect(AUTH, "start")?;
    assert_eq!(held.outcome, EffectOutcome::Unknown);
    assert_eq!(held.execution, before.execution);
    let listed = HeldEffect {
        effect: "start".into(),
        actor: "user".into(),
        attempts: MOST_TRIES,
        error: Some("no answer".into()),
    };
    assert_eq!(home.held_effects(9)?, [listed]);

    assert!(home.release_effect("start")?);
    assert!(!home.release_effect("start")?, "once");
    let again = home.due_effects(HANDLED, now, 9)?;
    assert_eq!((again[0].attempts, again[0].sent), (0, true));
    assert_eq!(home.held_effects(9)?, []);
    assert_eq!(alarms(&home)?, told, "a release adds none and takes none");
    Ok(())
}

type Told = (String, String, i64, bool);

fn told(reason: &str, operation: &str, count: i64) -> Told {
    (reason.into(), operation.into(), count, true)
}

/// What the owner is to hear: reason, operation, count and whether it waits.
fn alarms(home: &HomeWriter) -> Result<Vec<Told>> {
    let mut query = home
        .db
        .prepare("SELECT reason,operation,count,enforced FROM guard_alarms ORDER BY id")?;
    let rows = query.query_map([], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// What cannot be tried waits longer each time, and is parked with one alarm. Its own
/// failures are counted apart.
#[test]
fn an_entry_that_is_never_possible_is_parked_with_one_alarm() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    let epoch = home.epoch()?;
    let messages = [Message {
        recipient: "next",
        payload: b"1",
    }];
    home.commit(&Transition {
        messages: &messages,
        ..plain(epoch, "op", 0)
    })?;
    let id = home.due_deliveries(i64::MAX, 1)?[0].id;
    for tried in 1..=MOST_TRIES {
        let before = now_ms();
        let parked = home.delivery_unavailable(id, (30_000, 300_000), "no Pack")?;
        assert_eq!(parked, tried == MOST_TRIES, "{tried}");
        let due: i64 = scalar(&home, "SELECT due_at_ms FROM deliveries");
        let delay = [30_000, 60_000, 120_000, 240_000];
        let delay = delay[..]
            .get(usize::try_from(tried - 1)?)
            .unwrap_or(&300_000);
        assert!(
            (before + delay..=now_ms() + delay).contains(&due),
            "{tried}"
        );
        if !parked {
            assert_eq!(home.due_deliveries(i64::MAX, 1)?[0].attempts, 0);
            assert_eq!(alarms(&home)?, []);
        }
    }
    assert!(!home.delivery_unavailable(id, (1, 1), "late")?);
    let once = told("attempts", "user>next", MOST_TRIES);
    assert_eq!(alarms(&home)?, std::slice::from_ref(&once));
    assert_eq!(
        home.parked_deliveries(9)?[0].error.as_deref(),
        Some("not tried after 300 attempts: no Pack")
    );

    // The operator tries it again: it starts from nothing.
    assert!(home.resolve_parked(id, true)?);
    assert!(!home.delivery_unavailable(id, (1, 1), "no Pack")?);
    // Its own failures have their own limit, and their own alarm.
    home.delivery_failed(id, 9, 0, false, "refused")?;
    home.delivery_failed(id, 10, 0, true, "refused")?;
    home.delivery_failed(id, 11, 0, true, "refused")?;
    assert_eq!(
        alarms(&home)?,
        [once, told("failed_turns", "user>next", 10)]
    );
    assert!(home.resolve_parked(id, false)?);
    assert_eq!(scalar(&home, "SELECT count(*) FROM guard_tries"), 0);
    Ok(())
}

/// What the Controller at debd10a42 runs against a ledger: its schema
/// version gate, its startup writes and its positional inserts. Frozen, so
/// that a change to this ledger which would break a rollback fails here.
fn previous_release(path: &Path, op_id: &str) -> Result<()> {
    let mut db = Connection::open(path.join("home.sqlite3"))?;
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")?;
    let tx = db.transaction()?;
    tx.execute_batch(include_str!("previous_release_schema.sql"))?;
    tx.execute("INSERT OR IGNORE INTO home VALUES(1,0,10)", [])?;
    let version: i64 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
    anyhow::ensure!(version == 1, "unsupported Home schema");
    tx.execute_batch(
        "UPDATE home SET epoch=max(epoch,0)+1 WHERE daily_limit=10;
         UPDATE effects SET execution=CASE WHEN class=3 AND may_have_sent THEN 'Abandoned'
            ELSE 'WorkerLost' END WHERE charged IS NULL AND execution='Running';
         UPDATE bindings SET expires_at_ms=1 WHERE expires_at_ms>1;",
    )?;
    let revision: i64 = tx.query_row(
        "SELECT coalesce(max(revision),0)+1 FROM actors WHERE actor='user'",
        [],
        |row| row.get(0),
    )?;
    tx.execute(
        "INSERT INTO actors VALUES('user','owner/session',?1,x'31')
         ON CONFLICT(actor) DO UPDATE SET revision=excluded.revision,state=excluded.state",
        [revision],
    )?;
    let receipt: i64 = tx.query_row(
        "INSERT INTO log(actor,revision,state) VALUES('user',?,x'31') RETURNING receipt",
        [revision],
        |row| row.get(0),
    )?;
    tx.execute(
        "INSERT INTO seen_ops VALUES('owner/session',?,x'01',?,?)",
        (op_id, now_ms(), receipt),
    )?;
    tx.execute(
        "INSERT INTO messages SELECT ?1,'next',x'6f6c64' WHERE NOT EXISTS
         (SELECT 1 FROM deleted WHERE actor='next')",
        [receipt],
    )?;
    tx.execute("INSERT INTO wakes VALUES(?,7,x'77')", [receipt])?;
    tx.execute("INSERT OR IGNORE INTO budget VALUES(1,0,0)", [])?;
    tx.execute(
        "INSERT INTO effects(effect_id,receipt,class,payload,day,cost) VALUES(?,?,3,x'31',1,0)",
        (op_id, receipt),
    )?;
    tx.commit()?;
    Ok(())
}

#[test]
fn the_previous_release_opens_and_extends_the_ledger() -> Result<()> {
    let dir = tempdir()?;
    // An upgrade queues what the previous release committed.
    drop(open(dir.path())?);
    Connection::open(dir.path().join("home.sqlite3"))?.execute_batch(
        "DROP TRIGGER deliver_message; DROP TRIGGER deliver_wake; DROP INDEX effects_unsettled;
         DROP TABLE deliveries; DROP TABLE actor_components; DROP TABLE effect_schedule;",
    )?;
    previous_release(dir.path(), "before")?;
    let home = open(dir.path())?;
    assert_eq!(home.delivery_counts()?.pending, 2);
    drop(home);
    // After a rollback its commits still reach the queue, once each.
    previous_release(dir.path(), "rolled-back")?;
    let home = open(dir.path())?;
    assert_eq!(home.delivery_counts()?.pending, 4);
    let due = home.due_deliveries(now_ms(), 10)?;
    assert_eq!(due[0].payload, b"old");
    assert_eq!(due[1].at_ms, 7);
    // The states it wrote are snapshots now, and no receipt is lost.
    let moved = "SELECT count(*) FROM log JOIN history USING(receipt)
        WHERE length(log.state)=0 AND history.state=x'31'";
    assert_eq!(scalar(&home, moved), 2);
    assert_eq!(scalar(&home, "SELECT count(*) FROM log"), 2);
    assert_eq!(scalar(&home, "PRAGMA user_version"), 1);
    Ok(())
}
