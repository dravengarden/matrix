use machine_wire::{FromPeer, MachineFrame, decode_from};
use rusqlite::Connection;
use transcript::{Stream, install};
fn frame(seq: u64, ev: &str) -> String {
    format!(
        r#"{{"type":"runtime","frame":{{"type":"worker_event","session_id":"n-s","worker_epoch":"e","runtime_seq":{seq},"event":{ev}}}}}"#
    )
}
#[test]
fn unknown_kind_does_not_block() {
    let mut db = Connection::open_in_memory().unwrap();
    let tx = db.transaction().unwrap();
    install(&tx).unwrap();
    let s = Stream::new("n-s", "e").unwrap();
    let raw = [
        frame(1, r#"{"event":"config_options","options":[]}"#),
        frame(2, r#"{"event":"never_seen","x":{"y":[1,2]},"z":null}"#),
        frame(
            3,
            r#"{"event":"turn_started","turn_id":"a","command_id":"a"}"#,
        ),
    ];
    for r in &raw {
        assert!(matches!(
            decode_from(FromPeer::Machine, r),
            Ok(MachineFrame::Runtime { .. })
        ));
        s.receive(&tx, r.clone()).unwrap();
        s.receive(&tx, r.clone()).unwrap();
    }
    for i in 1..=3u64 {
        let e = s.next(&tx).unwrap().unwrap();
        assert_eq!(e.sequence(), i);
        assert_eq!(e.is_opaque(), i == 2);
        if i == 2 {
            assert_eq!(
                s.advance_accepted(&tx, &e, 1),
                Err(transcript::Error::Invalid)
            );
        }
        if i == 3 {
            let c = s.candidate(&tx).unwrap();
            assert_eq!(c, 1);
            s.advance_accepted(&tx, &e, c).unwrap();
        } else {
            s.advance(&tx, &e).unwrap();
        }
    }
    tx.commit().unwrap();
    let tx = db.transaction().unwrap();
    let p = s.page(&tx, 0, 10).unwrap();
    assert_eq!(p.position.through, 3);
    assert_eq!(p.events.len(), 3);
    assert_eq!(p.events[0].session_sequence(), None);
    assert!(p.events[1].is_opaque());
    assert_eq!(p.events[1].raw(), raw[1]);
    assert_eq!(p.events[1].session_sequence(), None);
    assert_eq!(p.events[2].session_sequence(), Some(1));
}
