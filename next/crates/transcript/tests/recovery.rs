use rusqlite::Connection;
use transcript::{Error, Stream, Streams, install, streams};

fn frame(epoch: &str, seq: u64, event: &str) -> String {
    format!(
        r#"{{"type":"runtime","frame":{{"type":"worker_event","session_id":"one","worker_epoch":"{epoch}","runtime_seq":{seq},"event":{event}}}}}"#
    )
}

const END: &str = r#"{"event":"turn_ended","turn_id":"t","stop_reason":"done"}"#;

#[test]
fn store_last_answer_child() {
    let Some(path) = std::env::var_os("TRANSCRIPT_LAST_ANSWER_DB") else {
        return;
    };
    let mut db = Connection::open(path).unwrap();
    let tx = db.transaction().unwrap();
    install(&tx).unwrap();
    let s = Stream::new("one", "gone").unwrap();
    s.receive(
        &tx,
        frame(
            "gone",
            1,
            r#"{"event":"update","update":{"text":"last answer"}}"#,
        ),
    )
    .unwrap();
    s.receive(&tx, frame("gone", 2, END)).unwrap();
    tx.commit().unwrap();
    std::process::exit(71);
}

#[test]
fn restart_finds_and_processes_last_answer_once_without_worker() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("journal");
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "store_last_answer_child"])
        .env("TRANSCRIPT_LAST_ANSWER_DB", &file)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(71));
    let mut db = Connection::open(&file).unwrap();
    let tx = db.transaction().unwrap();
    install(&tx).unwrap();
    tx.execute_batch("CREATE TABLE effects(body TEXT)").unwrap();
    let found = streams(&tx, Streams::Pending, 0, 1).unwrap();
    assert_eq!(found.len(), 1);
    let s = found[0].stream().unwrap();
    tx.commit().unwrap();
    loop {
        let tx = db.transaction().unwrap();
        let Some(event) = s.next(&tx).unwrap() else {
            break;
        };
        let number = s.candidate(&tx).unwrap();
        s.advance_accepted(&tx, &event, number).unwrap();
        tx.execute("INSERT INTO effects VALUES (?)", [event.raw()])
            .unwrap();
        tx.commit().unwrap();
    }
    drop(db);
    let mut db = Connection::open(file).unwrap();
    let tx = db.transaction().unwrap();
    assert!(streams(&tx, Streams::Pending, 0, 1).unwrap().is_empty());
    assert!(s.next(&tx).unwrap().is_none());
    assert_eq!(s.position(&tx).unwrap().through, 2);
    let rows = tx
        .prepare("SELECT body FROM effects ORDER BY rowid")
        .unwrap()
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows[0].contains("last answer"));
    assert!(rows[1].contains("turn_ended"));
}

#[test]
fn stream_pages_follow_creation_across_sessions_and_skip_gaps() {
    let mut db = Connection::open_in_memory().unwrap();
    let tx = db.transaction().unwrap();
    install(&tx).unwrap();
    let z = Stream::new("one", "z").unwrap();
    z.observe(&tx, 2).unwrap();
    Stream::new("another", "x")
        .unwrap()
        .observe(&tx, 0)
        .unwrap();
    let a = Stream::new("one", "a").unwrap();
    a.receive(&tx, frame("a", 1, END)).unwrap();
    z.receive(&tx, frame("z", 2, END)).unwrap();
    let first = streams(&tx, Streams::All, 0, 1).unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].epoch, "z");
    assert!(!first[0].has_pending());
    assert_eq!(first[0].position.observed, 2);
    let rest = streams(&tx, Streams::All, first[0].ordinal, 2).unwrap();
    assert_eq!(rest.len(), 2);
    assert_eq!(rest[0].epoch, "x");
    assert!(rest[1].has_pending());
    let history = streams(&tx, Streams::Session("one"), 0, 128).unwrap();
    assert_eq!(
        history.iter().map(|e| e.epoch.as_str()).collect::<Vec<_>>(),
        ["z", "a"]
    );
    let pending = streams(&tx, Streams::Pending, 0, 1).unwrap();
    assert_eq!(pending[0].epoch, "a");
    z.receive(&tx, frame("z", 1, END)).unwrap();
    let pending = streams(&tx, Streams::Pending, 0, 1).unwrap();
    assert_eq!(pending[0].ordinal, first[0].ordinal);
    assert_eq!(
        streams(&tx, Streams::Pending, pending[0].ordinal, 1).unwrap()[0].epoch,
        "a"
    );
    for limit in [0, 129] {
        assert_eq!(
            streams(&tx, Streams::All, 0, limit).unwrap_err(),
            Error::Invalid
        );
    }
}

#[test]
fn unknown_then_turn_start_only_numbers_the_start() {
    let mut db = Connection::open_in_memory().unwrap();
    let tx = db.transaction().unwrap();
    install(&tx).unwrap();
    let s = Stream::new("one", "epoch").unwrap();
    s.receive(
        &tx,
        frame("epoch", 1, r#"{"event":"config_options","options":[]}"#),
    )
    .unwrap();
    s.receive(
        &tx,
        frame(
            "epoch",
            2,
            r#"{"event":"turn_started","command_id":"c","turn_id":"t"}"#,
        ),
    )
    .unwrap();
    let first = s.next(&tx).unwrap().unwrap();
    assert!(first.is_opaque());
    s.advance(&tx, &first).unwrap();
    let start = s.next(&tx).unwrap().unwrap();
    assert!(!start.is_opaque());
    s.advance_accepted(&tx, &start, 1).unwrap();
    tx.commit().unwrap();
    let tx = db.transaction().unwrap();
    let page = s.page(&tx, 0, 2).unwrap();
    assert_eq!(page.position.through, 2);
    assert_eq!(
        page.events
            .iter()
            .map(transcript::Event::session_sequence)
            .collect::<Vec<_>>(),
        [None, Some(1)]
    );
}

#[test]
fn installing_over_older_heads_discovers_every_epoch_once() {
    let mut db = Connection::open_in_memory().unwrap();
    let tx = db.transaction().unwrap();
    install(&tx).unwrap();
    tx.execute_batch("DROP TRIGGER transcript_stream_created; DROP TABLE transcript_streams;")
        .unwrap();
    for epoch in ["a", "b"] {
        Stream::new("one", epoch)
            .unwrap()
            .receive(&tx, frame(epoch, 1, END))
            .unwrap();
    }
    install(&tx).unwrap();
    install(&tx).unwrap();
    assert_eq!(streams(&tx, Streams::Pending, 0, 128).unwrap().len(), 2);
}
