use machine_wire::{Frame, MachineFrame, RuntimeEvent as R, WorkerState, encode};
use rusqlite::Connection;
use transcript::{Stream, install};

fn frame(epoch: &str, seq: u64, event: R) -> String {
    encode(&MachineFrame::Runtime {
        frame: Frame::WorkerEvent {
            agent_no: None,
            session_id: "s".into(),
            worker_epoch: epoch.into(),
            runtime_seq: seq,
            event,
            diagnostics: vec![],
        },
    })
    .unwrap()
}

fn start(id: &str) -> R {
    R::TurnStarted {
        turn_id: id.into(),
        command_id: id.into(),
    }
}
fn end(id: &str) -> R {
    R::TurnEnded {
        turn_id: id.into(),
        stop_reason: "EndTurn".into(),
        usage: None,
    }
}

#[test]
fn two_turns_do_not_count_link_only_frames() {
    let mut db = Connection::open_in_memory().unwrap();
    let tx = db.transaction().unwrap();
    install(&tx).unwrap();
    let stream = Stream::new("s", "first").unwrap();
    let events = [
        (
            R::Ready {
                agent_session_id: None,
            },
            None,
        ),
        (
            R::Status {
                state: WorkerState::Running,
                detail: None,
            },
            None,
        ),
        (
            R::AgentSessionId {
                agent_session_id: "conversation".into(),
                materialized: true,
            },
            None,
        ),
        (start("a"), Some(1)),
        (
            R::Update {
                update: Default::default(),
                cmid: None,
            },
            None,
        ),
        (end("a"), Some(2)),
        (
            R::Status {
                state: WorkerState::Running,
                detail: None,
            },
            None,
        ),
        (start("b"), Some(3)),
        (
            R::Update {
                update: Default::default(),
                cmid: None,
            },
            None,
        ),
        (end("b"), Some(4)),
    ];
    for (i, (raw, expected)) in events.into_iter().enumerate() {
        let seq = u64::try_from(i).unwrap() + 1;
        stream.receive(&tx, frame("first", seq, raw)).unwrap();
        let e = stream.next(&tx).unwrap().unwrap();
        if let Some(number) = expected {
            let candidate = stream.candidate(&tx).unwrap();
            assert_eq!(candidate, number);
            stream.advance_accepted(&tx, &e, candidate).unwrap();
        } else {
            stream.advance(&tx, &e).unwrap();
        }
    }
    let page = stream.page(&tx, 0, 10).unwrap();
    let pairs: Vec<_> = page
        .events
        .iter()
        .filter_map(|e| e.session_sequence().map(|n| (e.sequence(), n)))
        .collect();
    assert_eq!(pairs, [(4, 1), (6, 2), (8, 3), (10, 4)]);
}

#[test]
fn stale_numbers_replays_and_aborts_cannot_leave_a_hole() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("journal");
    let mut db = Connection::open(&path).unwrap();
    let first = Stream::new("s", "first").unwrap();
    let second = Stream::new("s", "second").unwrap();
    let tx = db.transaction().unwrap();
    install(&tx).unwrap();
    first.receive(&tx, frame("first", 2, end("a"))).unwrap();
    assert!(first.next(&tx).unwrap().is_none());
    first.receive(&tx, frame("first", 1, start("a"))).unwrap();
    let e = first.next(&tx).unwrap().unwrap();
    let proposal = first.candidate(&tx).unwrap();
    tx.commit().unwrap();
    let tx = db.transaction().unwrap();
    first.advance_accepted(&tx, &e, proposal).unwrap();
    tx.rollback().unwrap();
    let tx = db.transaction().unwrap();
    assert_eq!(first.candidate(&tx).unwrap(), 1);
    first.advance_accepted(&tx, &e, proposal).unwrap();
    first.receive(&tx, frame("first", 1, start("a"))).unwrap();
    assert!(first.advance_accepted(&tx, &e, proposal).is_err());
    first
        .advance_accepted(&tx, &first.next(&tx).unwrap().unwrap(), 2)
        .unwrap();
    tx.commit().unwrap();
    drop(db);
    let mut db = Connection::open(&path).unwrap();
    let tx = db.transaction().unwrap();
    second.receive(&tx, frame("second", 1, start("b"))).unwrap();
    let e = second.next(&tx).unwrap().unwrap();
    assert_eq!(second.candidate(&tx).unwrap(), 3);
    for stale in [1, 2, 4] {
        assert!(second.advance_accepted(&tx, &e, stale).is_err());
        assert_eq!(second.position(&tx).unwrap().through, 0);
    }
    second.advance_accepted(&tx, &e, 3).unwrap();
    assert_eq!(
        second.page(&tx, 0, 1).unwrap().events[0].session_sequence(),
        Some(3)
    );
    assert_eq!(
        Stream::new("other", "second")
            .unwrap()
            .candidate(&tx)
            .unwrap(),
        1
    );
    tx.commit().unwrap();
}
