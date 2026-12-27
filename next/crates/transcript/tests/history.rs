use machine_wire::{Frame, MachineFrame, RuntimeEvent};
use rusqlite::{Connection, Transaction};
use std::path::Path;
use transcript::{Error, Position, Stream, install};

fn frame(session: &str, epoch: &str, seq: u64, text: &str) -> String {
    machine_wire::encode(&MachineFrame::Runtime {
        frame: Frame::WorkerEvent {
            agent_no: None,
            session_id: session.into(),
            worker_epoch: epoch.into(),
            runtime_seq: seq,
            diagnostics: vec![],
            event: RuntimeEvent::TurnEnded {
                turn_id: "turn".into(),
                stop_reason: text.into(),
                usage: None,
            },
        },
    })
    .unwrap()
}

fn event(seq: u64) -> String {
    frame("one", "first", seq, "line\n🦀")
}

fn stream() -> Stream<'static> {
    Stream::new("one", "first").unwrap()
}

fn setup(db: &mut Connection) {
    let tx = db.transaction().unwrap();
    install(&tx).unwrap();
    tx.execute_batch("CREATE TABLE effects(seq INTEGER NOT NULL)")
        .unwrap();
    tx.commit().unwrap();
}

fn apply(tx: &Transaction<'_>) {
    let s = stream();
    let e = s.next(tx).unwrap().unwrap();
    s.advance(tx, &e).unwrap();
    tx.execute("INSERT INTO effects VALUES (?)", [e.sequence()])
        .unwrap();
}

#[test]
fn holes_survive_restart_until_every_missing_event_arrives() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("journal");
    let s = stream();
    {
        let mut db = Connection::open(&path).unwrap();
        setup(&mut db);
        let tx = db.transaction().unwrap();
        for seq in [5, 3, 2, 3] {
            s.receive(&tx, event(seq)).unwrap();
        }
        assert_eq!(
            s.advance(&tx, &s.decode(event(2)).unwrap()),
            Err(Error::OutOfOrder)
        );
        tx.commit().unwrap();
    }
    let mut db = Connection::open(&path).unwrap();
    let tx = db.transaction().unwrap();
    assert_eq!(
        s.position(&tx).unwrap(),
        Position {
            through: 0,
            received: 0,
            observed: 5
        }
    );
    assert!(s.next(&tx).unwrap().is_none());
    assert!(s.page(&tx, 0, 5).unwrap().events.is_empty());
    assert_eq!(
        s.receive(&tx, event(1)).unwrap(),
        Position {
            through: 0,
            received: 3,
            observed: 5
        }
    );
    for _ in 1..=3 {
        apply(&tx);
    }
    assert!(s.next(&tx).unwrap().is_none());
    assert_eq!(
        s.receive(&tx, event(4)).unwrap(),
        Position {
            through: 3,
            received: 5,
            observed: 5
        }
    );
    apply(&tx);
    apply(&tx);
    let page = s.page(&tx, 0, 2).unwrap();
    assert_eq!(page.events.len(), 2);
    assert_eq!(page.events[0].raw(), event(1));
    assert_eq!(page.position.through, 5);
    let tail = s.page(&tx, page.events[1].sequence(), 128).unwrap();
    assert_eq!(
        tail.events.iter().map(|e| e.sequence()).collect::<Vec<_>>(),
        [3, 4, 5]
    );
    assert!(s.page(&tx, 5, 128).unwrap().events.is_empty());
    for (cursor, limit) in [(6, 1), (0, 0), (0, 129)] {
        assert!(matches!(s.page(&tx, cursor, limit), Err(Error::Invalid)));
    }
}

#[test]
fn replay_is_exact_and_bound_to_the_stream() {
    let mut db = Connection::open_in_memory().unwrap();
    setup(&mut db);
    let tx = db.transaction().unwrap();
    let s = stream();
    s.receive(&tx, event(1)).unwrap();
    let other = frame("one", "first", 1, "different");
    assert_eq!(s.receive(&tx, other.clone()), Err(Error::Conflict));
    assert_eq!(
        s.advance(&tx, &s.decode(other).unwrap()),
        Err(Error::OutOfOrder)
    );
    let pending = s.next(&tx).unwrap().unwrap();
    for (session, epoch) in [("one", "second"), ("two", "first")] {
        let foreign = Stream::new(session, epoch).unwrap();
        assert_eq!(foreign.receive(&tx, event(1)), Err(Error::Foreign));
        foreign
            .receive(&tx, frame(session, epoch, 1, "ok"))
            .unwrap();
        assert_eq!(foreign.advance(&tx, &pending), Err(Error::OutOfOrder));
        assert_eq!(foreign.position(&tx).unwrap().through, 0);
    }
    apply(&tx);
    assert_eq!(s.receive(&tx, event(1)).unwrap().through, 1);
    assert_eq!(
        s.receive(&tx, format!("{} ", event(1))),
        Err(Error::Conflict)
    );
    assert_eq!(s.advance(&tx, &pending), Err(Error::OutOfOrder));
    assert!(s.next(&tx).unwrap().is_none());
    assert_eq!(s.page(&tx, 0, 10).unwrap().events[0].raw(), event(1));
}

#[test]
fn invalid_and_damaged_rows_do_not_advance() {
    let mut db = Connection::open_in_memory().unwrap();
    setup(&mut db);
    let tx = db.transaction().unwrap();
    let s = stream();
    assert_eq!(s.receive(&tx, "{}".into()), Err(Error::Invalid));
    assert_eq!(s.receive(&tx, event(8193)), Err(Error::Limit));
    assert_eq!(s.position(&tx).unwrap(), Position::default());
    s.receive(&tx, event(1)).unwrap();
    apply(&tx);
    s.receive(&tx, event(2)).unwrap();
    tx.execute("UPDATE transcript_events SET frame=?", [event(3)])
        .unwrap();
    assert!(matches!(s.next(&tx), Err(Error::Damaged)));
    assert!(matches!(s.page(&tx, 0, 1), Err(Error::Damaged)));
    tx.execute("DELETE FROM transcript_events", []).unwrap();
    assert!(matches!(s.next(&tx), Err(Error::Damaged)));
    assert!(matches!(s.page(&tx, 0, 1), Err(Error::Damaged)));
    assert_eq!(s.receive(&tx, event(1)), Err(Error::Damaged));
}

#[test]
fn page_budget_never_truncates_a_frame() {
    let mut db = Connection::open_in_memory().unwrap();
    setup(&mut db);
    let tx = db.transaction().unwrap();
    let s = stream();
    let large = frame("one", "first", 2, &"x".repeat(1 << 20));
    for raw in [event(1), large.clone(), event(3)] {
        s.receive(&tx, raw).unwrap();
        apply(&tx);
    }
    assert_eq!(s.page(&tx, 0, 3).unwrap().events.len(), 1);
    let second = s.page(&tx, 1, 3).unwrap();
    assert_eq!(second.events.len(), 1);
    assert_eq!(second.events[0].raw(), large);
    assert_eq!(s.page(&tx, 2, 3).unwrap().events[0].raw(), event(3));
}

#[test]
fn commit_child() {
    let Some(path) = std::env::var_os("TRANSCRIPT_TEST_FILE") else {
        return;
    };
    let mut db = Connection::open(Path::new(&path)).unwrap();
    let tx = db.transaction().unwrap();
    let s = stream();
    let e = s.next(&tx).unwrap().unwrap();
    let cut = std::env::var("TRANSCRIPT_TEST_CUT").unwrap();
    s.advance(&tx, &e).unwrap();
    if cut == "position" {
        std::process::exit(71);
    }
    tx.execute("INSERT INTO effects VALUES (?)", [e.sequence()])
        .unwrap();
    if cut == "effect" {
        std::process::exit(71);
    }
    tx.commit().unwrap();
    std::process::exit(71);
}

#[test]
fn crash_never_splits_effect_and_position() {
    for cut in ["position", "effect", "commit"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal");
        let mut db = Connection::open(&path).unwrap();
        setup(&mut db);
        let tx = db.transaction().unwrap();
        stream().receive(&tx, event(1)).unwrap();
        tx.commit().unwrap();
        drop(db);
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "commit_child"])
            .env("TRANSCRIPT_TEST_FILE", &path)
            .env("TRANSCRIPT_TEST_CUT", cut)
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(71));
        let mut db = Connection::open(&path).unwrap();
        let tx = db.transaction().unwrap();
        let count = || {
            tx.query_row("SELECT count(*) FROM effects", [], |r| r.get::<_, u64>(0))
                .unwrap()
        };
        let expected = u64::from(cut == "commit");
        assert_eq!(count(), expected);
        assert_eq!(stream().position(&tx).unwrap().through, expected);
        stream().receive(&tx, event(1)).unwrap();
        if stream().next(&tx).unwrap().is_some() {
            apply(&tx);
        }
        assert_eq!(count(), 1);
        assert_eq!(stream().position(&tx).unwrap().through, 1);
        tx.commit().unwrap();
    }
}

#[test]
fn only_actual_events_clear_a_reported_gap() {
    let mut db = Connection::open_in_memory().unwrap();
    setup(&mut db);
    let s = stream();
    let tx = db.transaction().unwrap();
    s.observe(&tx, 3).unwrap();
    tx.commit().unwrap();
    let tx = db.transaction().unwrap();
    s.observe(&tx, 1).unwrap();
    assert_eq!(s.observe(&tx, u64::MAX), Err(Error::Limit));
    assert_eq!(
        s.position(&tx).unwrap(),
        Position {
            through: 0,
            received: 0,
            observed: 3
        }
    );
    s.receive(&tx, event(1)).unwrap();
    apply(&tx);
    assert!(s.next(&tx).unwrap().is_none());
    assert_eq!(
        s.page(&tx, 1, 1).unwrap().position,
        Position {
            through: 1,
            received: 1,
            observed: 3
        }
    );
    for n in [2, 3] {
        s.receive(&tx, event(n)).unwrap();
        apply(&tx);
    }
    assert_eq!(
        s.position(&tx).unwrap(),
        Position {
            through: 3,
            received: 3,
            observed: 3
        }
    );
}

#[test]
fn storage_limit_refuses_new_input_without_losing_a_replay() {
    let mut db = Connection::open_in_memory().unwrap();
    setup(&mut db);
    let tx = db.transaction().unwrap();
    let s = stream();
    let pos = s.receive(&tx, event(1)).unwrap();
    tx.execute("UPDATE transcript_heads SET bytes = ?", [64 << 20])
        .unwrap();
    assert_eq!(s.receive(&tx, event(2)), Err(Error::Limit));
    assert_eq!(s.receive(&tx, event(1)).unwrap(), pos);
    assert_eq!(s.next(&tx).unwrap().unwrap().raw(), event(1));
}

#[test]
fn failed_turn_rolls_back_input_and_position_together() {
    let mut db = Connection::open_in_memory().unwrap();
    setup(&mut db);
    let s = stream();
    let tx = db.transaction().unwrap();
    s.receive(&tx, event(1)).unwrap();
    apply(&tx);
    assert!(tx.execute("INSERT INTO effects VALUES(NULL)", []).is_err());
    tx.rollback().unwrap();
    let tx = db.transaction().unwrap();
    assert_eq!(s.position(&tx).unwrap(), Position::default());
    assert_eq!(
        tx.query_row("SELECT count(*) FROM effects", [], |r| r.get::<_, u64>(0))
            .unwrap(),
        0
    );
    s.receive(&tx, event(1)).unwrap();
    apply(&tx);
    tx.commit().unwrap();
}

#[test]
fn committed_history_does_not_consume_pending_capacity() {
    let mut db = Connection::open_in_memory().unwrap();
    setup(&mut db);
    let tx = db.transaction().unwrap();
    let s = stream();
    for seq in 1..=8193 {
        let e = s.decode(event(seq)).unwrap();
        s.receive(&tx, e.raw().to_owned()).unwrap();
        s.advance(&tx, &e).unwrap();
    }
    assert_eq!(s.page(&tx, 8192, 1).unwrap().events[0].sequence(), 8193);
    assert_eq!(s.page(&tx, 0, 1).unwrap().events[0].sequence(), 1);
    assert_eq!(
        tx.query_row("SELECT bytes FROM transcript_heads", [], |r| r
            .get::<_, u64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn pending_limit_leaves_room_for_the_next_missing_frame() {
    let mut db = Connection::open_in_memory().unwrap();
    setup(&mut db);
    let tx = db.transaction().unwrap();
    let s = stream();
    s.observe(&tx, 8193).unwrap();
    tx.execute("UPDATE transcript_heads SET bytes = ?", [32 << 20])
        .unwrap();
    assert_eq!(s.receive(&tx, event(2)), Err(Error::Limit));
    s.receive(&tx, event(1)).unwrap();
    apply(&tx);
    assert_eq!(
        s.position(&tx).unwrap(),
        Position {
            through: 1,
            received: 1,
            observed: 8193
        }
    );
    s.receive(&tx, event(2)).unwrap();
    apply(&tx);
}

#[test]
fn unknown_worker_event_survives_reopen_without_a_session_number() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let raw = r#"{"type":"runtime","frame":{"type":"worker_event","session_id":"one","worker_epoch":"first","runtime_seq":2,"event":{"event":"future_kind", "value":[1,2]}}}"#;
    let s = stream();
    {
        let mut db = Connection::open(file.path()).unwrap();
        setup(&mut db);
        let tx = db.transaction().unwrap();
        assert_eq!(s.receive(&tx, raw.into()).unwrap().received, 0);
        assert!(s.next(&tx).unwrap().is_none());
        tx.commit().unwrap();
    }
    let mut db = Connection::open(file.path()).unwrap();
    let tx = db.transaction().unwrap();
    s.receive(&tx, event(1)).unwrap();
    s.advance_accepted(&tx, &s.next(&tx).unwrap().unwrap(), 1)
        .unwrap();
    let opaque = s.next(&tx).unwrap().unwrap();
    assert_eq!(
        tx.query_row("SELECT count(*) FROM transcript_opaque", [], |row| row
            .get::<_, u64>(0))
            .unwrap(),
        1
    );
    assert_eq!(s.advance_accepted(&tx, &opaque, 2), Err(Error::Invalid));
    s.advance(&tx, &opaque).unwrap();
    tx.commit().unwrap();
    let tx = db.transaction().unwrap();
    assert_eq!(s.receive(&tx, raw.into()).unwrap().through, 2);
    assert_eq!(s.candidate(&tx).unwrap(), 2);
    let page = s.page(&tx, 1, 1).unwrap();
    assert_eq!(page.events[0].raw(), raw);
    assert_eq!(page.events[0].session_sequence(), None);
    assert_eq!(
        s.receive(&tx, raw.replace("first", "other")),
        Err(Error::Foreign)
    );
    for broken in [
        raw.replace("future_kind", "turn_ended"),
        raw.replace("[1,2]", r#"{"x":1,"x":2}"#),
    ] {
        assert_eq!(s.receive(&tx, broken), Err(Error::Invalid));
    }
}

#[test]
fn decoder_upgrade_cannot_authorize_an_observation() {
    let mut db = Connection::open_in_memory().unwrap();
    setup(&mut db);
    let tx = db.transaction().unwrap();
    let s = stream();
    s.receive(&tx, event(1)).unwrap();
    // Simulate an older decoder that stored this kind as unknown.
    tx.execute("INSERT INTO transcript_opaque VALUES('one','first',1)", [])
        .unwrap();
    let e = s.next(&tx).unwrap().unwrap();
    assert!(e.is_opaque());
    assert_eq!(
        s.advance_accepted(&tx, &s.decode(event(1)).unwrap(), 1),
        Err(Error::Invalid)
    );
    s.advance(&tx, &e).unwrap();
    assert!(s.page(&tx, 0, 1).unwrap().events[0].is_opaque());
}
