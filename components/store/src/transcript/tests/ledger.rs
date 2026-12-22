//! The writer on the ledger's own thread, as a host uses it.

use std::sync::Arc;

use super::{directory, open_home, text, turn_end};
use crate::actor_ledger::Ledger;
use crate::agent_model::Event;
use crate::transcript::position::Arrival;
use crate::transcript::record::{Commit, Reader, StoredSession, TranscriptRecord as _};
use crate::transcript::sqlite::{self, LARGE_OPEN_ROW, LARGE_ROW};
use crate::transcript::writer::{Reading, TranscriptWriter, WriterPolicy};

const LIMIT: usize = 1024 * 1024;

fn writer(sessions: &[&str]) -> TranscriptWriter {
    let mut writer = TranscriptWriter::new(WriterPolicy::default());
    for session in sessions {
        writer.open(session, StoredSession::default()).unwrap();
    }
    writer
}

fn send(writer: &mut TranscriptWriter, session: &str, seq: u64, event: Event) {
    let read = || Ok(Reading::Observed(vec![event.into()]));
    writer
        .machine(session, ("e", seq), Arrival::Later, 0, read)
        .unwrap();
}

/// The JSON that a commit writes into the ledger file.
fn inline(commit: &Commit) -> usize {
    let rows = commit.sessions.iter().flat_map(|session| &session.rows);
    rows.filter_map(|row| {
        let bytes = row.payload.as_ref()?.to_string().len();
        (!sqlite::is_large(bytes, row.open.is_some())).then_some(bytes)
    })
    .sum()
}

/// A long outage of the ledger, then everything at once.
#[tokio::test]
async fn a_backlog_is_stored_in_bounded_commits_in_order() {
    let dir = directory();
    let ledger = Ledger::start(open_home(dir.path()));
    let mut writer = writer(&["a", "b"]);
    let mut seq = 0;
    for index in 0..60 {
        for session in ["a", "b"] {
            let body = format!("{index}{}", "x".repeat(LARGE_ROW - 1_000));
            send(&mut writer, session, 2 * index + 1, text(&body));
            send(&mut writer, session, 2 * index + 2, turn_end());
        }
        seq = 2 * index + 2;
    }
    let (mut commits, mut before) = (0, 0);
    while let Some(commit) = writer.prepare(0) {
        assert!(writer.prepare(0).is_none(), "one commit at a time");
        assert!(inline(&commit) <= commit.bytes);
        assert!(commit.bytes < LIMIT + 2 * LARGE_ROW, "{}", commit.bytes);
        sqlite::store(&ledger, Arc::new(commit)).await.unwrap();
        writer.settled();
        commits += 1;
        let stored = ledger.clone().load("a").unwrap();
        let durable = stored.map_or(0, |stored| stored.positions[0].durable);
        assert!(durable >= before);
        before = durable;
    }
    assert!((8..=10).contains(&commits), "{commits} commits");
    for ack in writer.acks_due() {
        assert_eq!(ack.position.durable, seq);
    }
    assert_eq!(writer.next_due_ms(), None);
    let rows = |session: &str| {
        let page = |db: &_| sqlite::page(db, session, Reader::Session, 0..u64::MAX, 1_000);
        ledger.read(page).unwrap().len()
    };
    assert_eq!((rows("a"), rows("b")), (120, 120));
}

/// A long open text neither fills a commit nor is lost in a restart.
#[tokio::test]
async fn a_large_open_row_is_an_object_and_goes_on_after_a_restart() {
    let dir = directory();
    let mut ledger = Ledger::start(open_home(dir.path()));
    let mut first = writer(&["s"]);
    let half = "y".repeat(LARGE_OPEN_ROW);
    send(&mut first, "s", 1, text(&half));
    let commit = first.prepare(2_000).unwrap();
    assert!(commit.bytes < 2_000 && inline(&commit) == 0);
    ledger.commit(&commit).unwrap();
    first.settled();
    drop(first);

    let mut second = TranscriptWriter::new(WriterPolicy::default());
    let stored = ledger.load("s").unwrap().unwrap();
    second.open("s", stored).unwrap();
    send(&mut second, "s", 2, text(&half));
    send(&mut second, "s", 3, turn_end());
    assert!(second.write_due(&mut ledger, 0).errors.is_empty());
    let stored = ledger.load("s").unwrap().unwrap();
    assert!(stored.open_rows.is_empty());
    let objects = |db: &rusqlite::Connection| {
        let sql = "SELECT object FROM core_transcript_rows WHERE object IS NOT NULL";
        let digest: String = db.query_row(sql, [], |row| row.get(0))?;
        let held = "SELECT count(*) FROM core_objects WHERE digest=?";
        let held: i64 = db.query_row(held, [&digest], |row| row.get(0))?;
        let all: i64 = db.query_row("SELECT count(*) FROM core_objects", [], |row| row.get(0))?;
        Ok((digest, held, all))
    };
    let (digest, held, all) = ledger.read(objects).unwrap();
    assert_eq!((held, all), (1, 1), "the row let go of its earlier Object");
    let row = ledger.cas().read(&digest).unwrap();
    let row: serde_json::Value = serde_json::from_slice(&row).unwrap();
    assert_eq!(row["update"]["content"]["text"], half.repeat(2));
}
