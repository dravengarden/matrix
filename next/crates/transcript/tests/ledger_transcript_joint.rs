use ledger::Journal;
use transcript::{Stream, Streams, install, streams};
fn frame(s: &str, seq: u64) -> String {
    format!(
        r#"{{"type":"runtime","frame":{{"type":"worker_event","session_id":"{s}","worker_epoch":"e","runtime_seq":{seq},"event":{{"event":"update","update":{{"text":"x"}}}}}}}}"#
    )
}
#[test]
fn install_and_receive_through_the_ledger() {
    let d = tempfile::tempdir().unwrap();
    let (p, w) = (d.path().join("data"), d.path().join("stamp"));
    let db = Journal::create(&p, &w).unwrap();
    db.write_with(|tx| Ok(install(tx)?)).unwrap();
    for s in ["one", "two"] {
        db.write_with(|tx| {
            Stream::new(s, "e")?.receive(tx, frame(s, 1))?;
            Ok(())
        })
        .unwrap();
    }
    db.write_with(|tx| Ok(Stream::new("three", "e")?.observe(tx, 1)?))
        .unwrap();
    drop(db);

    let db = Journal::open(&p, &w).unwrap();
    let all = db
        .read_with(|tx| Ok(streams(tx, Streams::All, 0, 10)?))
        .unwrap();
    assert_eq!(
        all.iter()
            .map(|row| row.session.as_str())
            .collect::<Vec<_>>(),
        ["one", "two", "three"]
    );
    db.write_with(|tx| Ok(install(tx)?)).unwrap();
    let pending = db
        .read_with(|tx| Ok(streams(tx, Streams::Pending, 0, 10)?))
        .unwrap();
    assert_eq!(pending.len(), 2);
}
