use super::*;

fn block(db: &Journal) {
    let input = Input::WorkerEvent(WorkerEvent {
        tag: WorkerEventTag::WorkerEvent,
        payload: "{}".into(),
    });
    db.accept("a", "bad", &input).unwrap();
    db.set_aside(
        "a",
        "bad",
        1,
        crate::Cause::Failed,
        "review required",
        Some(b"details"),
    )
    .unwrap();
}

fn command() -> Input {
    Input::Message(Message {
        tag: MessageTag::Message,
        payload: r#"{"tag":"stop","target":"one"}"#.into(),
    })
}

fn stop() -> Turn {
    let mut t = turn();
    t.input_id = "command:cancel".into();
    t.expected_rev = 1;
    t.source_pos = 2;
    let p = &mut t.proposal;
    p.messages.clear();
    p.answer = Some(decode(br#"{"tag":"accepted"}"#).unwrap());
    p.effects[0].effect_id = "cancel".into();
    p.effects[0].kind = "stop".into();
    p.effects[0].class = EffectClass::NeverRepeat;
    p.effects[0].payload = r#"{"attempt_id":"cancel"}"#.into();
    p.timers[0].timer.timer_id = "cancel".into();
    p.timers[0].timer.payload = "stop".into();
    t
}

#[test]
fn one_stop_can_pass_a_critical_hold() {
    let (_dir, path, mut db) = fixture();
    prepared(&mut db);
    block(&db);
    let t = stop();
    assert_eq!(
        db.command_with(t.clone(), &command(), |_| Ok(())).unwrap(),
        Commit::Committed
    );
    assert_eq!(
        db.command_with(t.clone(), &command(), |_| panic!("duplicate"))
            .unwrap(),
        Commit::AlreadyApplied
    );
    drop(db);
    let mut db = Journal::open(&path, &witness(&path)).unwrap();
    let page = db.unclaimed(0, 1).unwrap();
    assert_eq!(page[0].effect.effect_id, "cancel");
    assert!(db.claim("s", "a", None, &reference("e")).is_err());
    let a = db
        .claim("s", "a", Some("command:cancel"), &reference("cancel"))
        .unwrap()
        .0;
    assert!(db.claim("s", "a", None, &reference("cancel")).is_err());
    assert!(db.unclaimed(0, 1).unwrap().is_empty());
    db.settle("s", &a, &written()).unwrap();
    let mut other = t;
    other.input_id = "again".into();
    other.expected_rev = 2;
    other.source_pos = 3;
    other.proposal.effects[0].effect_id = "other".into();
    other.proposal.effects[0].payload = r#"{"attempt_id":"other"}"#.into();
    other.proposal.timers[0].timer.timer_id = "other".into();
    assert!(db.command_with(other, &command(), |_| Ok(())).is_err());
    assert!(db.item("a", "again").unwrap().is_none());
    assert!(db.next("a", 100).unwrap().is_none());
    assert!(matches!(
        db.item("a", "bad").unwrap().unwrap().status,
        Status::Held(_)
    ));
}

#[test]
fn no_other_outputs_pass_the_hold() {
    let (_dir, _, mut db) = fixture();
    prepared(&mut db);
    block(&db);
    let t = stop();
    let wrong = Input::Message(Message {
        tag: MessageTag::Message,
        payload: r#"{"tag":"other"}"#.into(),
    });
    assert!(db.command_with(t.clone(), &wrong, |_| Ok(())).is_err());
    for case in 0..6 {
        let mut bad = t.clone();
        let p = &mut bad.proposal;
        match case {
            0 => {
                p.effects[0].kind = "put".into();
                p.timers[0].timer.payload = "put".into();
            }
            1 => p.effects[0].class = EffectClass::Repeatable,
            2 => p.effects[0].payload = r#"{"attempt_id":"other"}"#.into(),
            3 => {
                p.messages = turn().proposal.messages;
                p.messages[0].input_id = "new".into();
            }
            4 => p.timers[0].timer.payload = "other".into(),
            _ => p.effects.clear(),
        }
        assert!(
            db.command_with(bad, &command(), |_| Ok(())).is_err(),
            "{case}"
        );
    }
    assert!(
        db.command_with(t.clone(), &command(), |_| anyhow::bail!("rollback"))
            .is_err()
    );
    assert!(db.unclaimed(0, 1).unwrap().is_empty());
    assert_eq!(
        db.command_with(t, &command(), |_| Ok(())).unwrap(),
        Commit::Committed
    );
}

#[test]
fn dismissal_is_atomic_and_keeps_diagnostics() {
    let (_dir, path, mut db) = fixture();
    prepared(&mut db);
    block(&db);
    let before = db.item("a", "bad").unwrap().unwrap();
    db.write_with(|tx| Ok(tx.execute_batch("CREATE TABLE progress(n INTEGER)")?))
        .unwrap();
    assert!(
        db.dismiss_with("a", "bad", |tx| {
            tx.execute("INSERT INTO progress VALUES(1)", [])?;
            anyhow::bail!("rollback")
        })
        .is_err()
    );
    assert_eq!(db.item("a", "bad").unwrap().unwrap(), before);
    assert_eq!(db.read("a", None).unwrap().unwrap(), turn());
    assert!(db.dismiss_with("a", "t", |_| panic!("not held")).is_err());
    db.dismiss_with("a", "bad", |tx| {
        tx.execute("INSERT INTO progress VALUES(1)", [])?;
        Ok(())
    })
    .unwrap();
    drop(db);
    let db = Journal::open(&path, &witness(&path)).unwrap();
    assert!(
        db.dismiss_with("a", "bad", |_| panic!("duplicate"))
            .is_err()
    );
    assert!(db.resume("a", "bad").is_err());
    assert_eq!(
        db.read_with(|tx| Ok(
            tx.query_row("SELECT count(*) FROM progress", [], |r| r.get::<_, i64>(0))?
        ))
        .unwrap(),
        1
    );
    let row = db
        .items("a", 0, 20)
        .unwrap()
        .into_iter()
        .find(|e| e.input_id == "bad")
        .unwrap();
    assert_eq!(row.item.input, before.input);
    assert_eq!(row.reason.as_deref(), Some("review required"));
    assert_eq!(row.raw.as_deref(), Some(b"details".as_slice()));
    assert_eq!(row.tries, 1);
    assert!(!row.blocks);
    assert!(matches!(
        row.item.status,
        Status::Evaluated(Some(CommandAnswer::NotAccepted(_)))
    ));
    let receipt = db.read("a", None).unwrap().unwrap();
    assert_eq!(receipt.input_id, "bad");
    assert_eq!(receipt.proposal.state, turn().proposal.state);
    assert_eq!(db.next("a", 12).unwrap().unwrap().0, "t");
}

#[test]
fn a_full_inbox_still_has_room_for_the_single_stop() {
    let (_dir, _, mut db) = fixture();
    prepared(&mut db);
    block(&db);
    db.lock()
        .unwrap()
        .db
        .execute_batch(
            "WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<1022)
         INSERT INTO deliveries(recipient,input_id,payload,due_at_ms)
         SELECT 'a','queued:'||n,(SELECT payload FROM deliveries WHERE input_id='i'),0 FROM ids",
        )
        .unwrap();
    assert!(db.accept("a", "ordinary", &input()).is_err());
    assert_eq!(
        db.command_with(stop(), &command(), |_| Ok(())).unwrap(),
        Commit::Committed
    );
    assert!(db.accept("a", "ordinary", &input()).is_err());
    db.claim("s", "a", None, &reference("cancel")).unwrap();
}

// The line is down, so an accepted Stop waits unclaimed. On reconnect an
// old worker event fails evaluation. The Stop must still go out.
#[test]
fn a_stop_accepted_before_the_hold_still_goes_out() {
    let (_dir, _, mut db) = fixture();
    prepared(&mut db);
    assert_eq!(
        db.command_with(stop(), &command(), |_| Ok(())).unwrap(),
        Commit::Committed
    );
    hold_at(&db, "bad", 2);
    db.claim("s", "a", None, &reference("cancel")).unwrap();
}

// Accepted during one hold, still unclaimed when the next event also fails.
#[test]
fn a_waiting_stop_survives_the_next_hold() {
    let (_dir, _, mut db) = fixture();
    prepared(&mut db);
    block(&db);
    db.command_with(stop(), &command(), |_| Ok(())).unwrap();
    db.dismiss_with("a", "bad", |_| Ok(())).unwrap();
    hold_at(&db, "worse", 3);
    db.claim("s", "a", None, &reference("cancel")).unwrap();
}

// Control: a new hold after a delivered Stop grants a new one; resuming works.
#[test]
fn a_new_hold_permits_a_new_stop() {
    let (_dir, _, mut db) = fixture();
    prepared(&mut db);
    block(&db);
    db.command_with(stop(), &command(), |_| Ok(())).unwrap();
    let a = db.claim("s", "a", None, &reference("cancel")).unwrap().0;
    db.settle("s", &a, &written()).unwrap();
    db.dismiss_with("a", "bad", |_| Ok(())).unwrap();
    hold_at(&db, "worse", 3);
    let mut t = stop();
    t.input_id = "again".into();
    t.expected_rev = 3;
    t.source_pos = 4;
    t.proposal.effects[0].effect_id = "other".into();
    t.proposal.effects[0].payload = r#"{"attempt_id":"other"}"#.into();
    t.proposal.timers[0].timer.timer_id = "other".into();
    db.command_with(t, &command(), |_| Ok(())).unwrap();
    db.claim("s", "a", None, &reference("other")).unwrap();
    assert!(db.claim("s", "a", None, &reference("cancel")).is_err());
}

fn hold_at(db: &Journal, id: &str, rev: u64) {
    let input = Input::WorkerEvent(WorkerEvent {
        tag: WorkerEventTag::WorkerEvent,
        payload: "{}".into(),
    });
    db.accept("a", id, &input).unwrap();
    db.set_aside("a", id, rev, crate::Cause::Failed, "failed", None)
        .unwrap();
}
