//! How long rows, Objects, positions and operations stay.

use std::collections::BTreeSet;

use super::{TestRecord, text, tool, turn_end};
use crate::agent_model::Event;
use crate::transcript::position::Arrival;
use crate::transcript::record::{Reader, StoredSession, TranscriptRecord as _};
use crate::transcript::sqlite::{self, LARGE_ROW, RECENT_OPS};
use crate::transcript::writer::{HubChange, Reading, TranscriptWriter, WriterPolicy};

struct Setup {
    writer: TranscriptWriter,
    record: TestRecord,
}

impl Setup {
    fn new() -> Self {
        let mut writer = TranscriptWriter::new(WriterPolicy::default());
        writer.open("s", StoredSession::default()).unwrap();
        Self {
            writer,
            record: TestRecord::new(),
        }
    }

    fn send(&mut self, epoch: &str, seq: u64, event: Event, now: i64) {
        let project = || Ok(Reading::Observed(vec![event.into()]));
        self.writer
            .machine("s", (epoch, seq), Arrival::First, now, project)
            .unwrap();
        self.write(now);
    }

    fn hub(&mut self, op: &str, change: HubChange) {
        self.writer.hub("s", op, change, 0).unwrap();
        self.write(0);
    }

    fn write(&mut self, now: i64) {
        self.writer.flush();
        let report = self.writer.write_due(&mut self.record, now);
        assert!(report.errors.is_empty(), "{:?}", report.errors);
    }

    /// Row, whether it is inline, and whether it is open.
    fn shapes(&self) -> Vec<String> {
        self.record.rows(
            "SELECT seq,payload IS NOT NULL,open_kind IS NOT NULL FROM core_transcript_rows
             ORDER BY 1",
        )
    }

    fn count(&self, table: &str) -> usize {
        self.record.rows(&format!("SELECT 1 FROM {table}")).len()
    }
}

fn freeze(before_seq: u64, fork: &str) -> HubChange {
    HubChange::Freeze {
        before_seq,
        fork_id: fork.to_owned(),
    }
}

#[test]
fn a_large_row_becomes_an_object_when_it_closes() {
    let mut setup = Setup::new();
    let large = "x".repeat(LARGE_ROW);
    setup.send("e", 1, text(&large), 0);
    setup.send("e", 2, text("y"), 0);
    // Two checkpoints, and no Object that the second one would strand.
    assert_eq!(setup.shapes(), ["[Integer(0), Integer(1), Integer(1)]"]);
    assert_eq!(setup.count("objects"), 0);

    let stored = setup.record.load("s").unwrap().unwrap();
    setup.writer = TranscriptWriter::new(WriterPolicy::default());
    setup.writer.open("s", stored).unwrap();
    setup.send("e", 3, turn_end(), 0);
    assert_eq!(setup.shapes()[0], "[Integer(0), Integer(0), Integer(0)]");
    let page = setup.record.page("s", Reader::Session);
    assert!(page[&0].contains(&format!("{large}y")));
    assert_eq!(setup.count("core_objects"), 1);
    assert_eq!(setup.count("released_objects"), 0);

    setup.hub("clear", HubChange::Clear);
    assert_eq!(setup.count("core_objects"), 0);
    assert_eq!(setup.count("released_objects"), 1, "its grace period runs");
}

#[test]
fn a_row_moves_to_an_object_under_a_fork_without_changing() {
    let mut setup = Setup::new();
    let large = "x".repeat(LARGE_ROW);
    setup.send("e", 1, text(&large), 0);
    setup.hub("fork", freeze(1, "f"));
    assert_eq!(setup.shapes(), ["[Integer(0), Integer(0), Integer(0)]"]);
    let seen = setup.record.page("s", Reader::Fork("f"));
    assert!(seen[&0].contains(&large));
}

#[test]
fn rows_stay_until_their_last_reader_is_gone() {
    let mut setup = Setup::new();
    for (seq, id) in [(1, "a"), (2, "b"), (3, "c"), (4, "d")] {
        setup.send("e", seq, tool("tool_call", id, "completed"), 0);
    }
    setup.hub("one", freeze(1, "one"));
    setup.hub("two", freeze(3, "two"));
    setup.hub("clear", HubChange::Clear);
    let seqs = |setup: &Setup| setup.record.rows("SELECT seq FROM core_transcript_rows");
    assert_eq!(seqs(&setup).len(), 3);
    assert!(setup.record.page("s", Reader::Session).is_empty());

    setup
        .record
        .write(|tx| sqlite::release_fork(tx, "s", "two"));
    assert_eq!(seqs(&setup), ["[Integer(0)]"]);
    let none = sqlite::page(&setup.record.db, "s", Reader::Fork("two"), 0..9, 9);
    assert!(none.is_err(), "a released fork reads nothing");

    // The live session goes on: its new rows are nobody's prefix.
    setup.send("e", 5, tool("tool_call", "e", "completed"), 0);
    setup
        .record
        .write(|tx| sqlite::release_fork(tx, "s", "one"));
    assert_eq!(seqs(&setup), ["[Integer(4)]"]);
}

#[test]
fn a_deleted_fork_keeps_its_own_parent_only_while_it_has_forks() {
    let mut setup = Setup::new();
    setup.send("e", 1, turn_end(), 0);
    setup.hub("fork", freeze(1, "child"));
    // The fork starts after the shared rows, and its start is stored first.
    setup.record.write(|tx| {
        tx.execute(
            "INSERT INTO core_transcript_sessions(session_id,next_seq,projection)
             VALUES('child',1,'{}')",
            [],
        )?;
        Ok(())
    });
    let child = setup.record.load("child").unwrap().unwrap();
    setup.writer.open("child", child).unwrap();
    let grandchild = freeze(1, "grandchild");
    setup.writer.hub("child", "fork", grandchild, 0).unwrap();
    setup.write(0);

    assert!(setup.writer.discard("s"));
    setup.record.write(|tx| sqlite::delete(tx, "s", 1));
    setup.record.write(|tx| sqlite::delete(tx, "child", 1));
    assert!(setup.record.load("s").is_err(), "it only serves its forks");
    assert_eq!(setup.record.page("s", Reader::Fork("child")).len(), 1);
    assert_eq!(setup.count("core_transcript_inbox"), 0);

    // A session without a record of its own can still hold a prefix.
    setup.record.write(|tx| sqlite::delete(tx, "grandchild", 1));
    assert!(setup.record.dump().is_empty());
    assert_eq!(setup.record.load("s").unwrap(), None);
}

#[test]
fn a_late_commit_cannot_write_to_a_deleted_session() {
    let mut setup = Setup::new();
    setup.send("e", 1, turn_end(), 0);
    setup.hub("fork", freeze(1, "f"));
    setup.record.write(|tx| sqlite::delete(tx, "s", 1));
    setup.writer.hub("s", "late", HubChange::Clear, 0).unwrap();
    let report = setup.writer.write_due(&mut setup.record, 0);
    assert!(format!("{:#}", report.errors[0]).contains("deleted"));
    assert_eq!(setup.record.page("s", Reader::Fork("f")).len(), 1);

    setup.writer.flush();
    let in_flight = setup.writer.prepare(1);
    assert!(in_flight.is_some() && !setup.writer.discard("s"));
    setup.writer.failed(1);
    assert!(setup.writer.discard("s"));
    assert_eq!(setup.writer.next_due_ms(), None);
}

#[test]
fn only_epochs_that_are_over_lose_their_position() {
    let mut setup = Setup::new();
    for (epoch, at) in [("old", 0), ("held", 0), ("fresh", 50)] {
        setup.send(epoch, 1, turn_end(), at);
    }
    let reported = BTreeSet::from(["held".to_owned()]);
    let mut retire = |before| {
        setup
            .record
            .write(|tx| sqlite::retire_epochs(tx, "s", &reported, before))
    };
    assert_eq!((retire(0), retire(50), retire(50)), (0, 1, 0));
    assert_eq!(setup.record.durable("s", "held"), 1);
    assert_eq!(setup.record.durable("s", "fresh"), 1);
}

#[test]
fn old_operations_are_forgotten_beyond_the_window_of_the_writer() {
    let mut setup = Setup::new();
    for index in 0..RECENT_OPS + 20 {
        setup.hub(&format!("op-{index}"), HubChange::Clear);
    }
    let kept = setup.count("core_transcript_ops");
    assert!((RECENT_OPS..RECENT_OPS + 2).contains(&kept), "{kept}");
    let stored = setup.record.load("s").unwrap().unwrap();
    assert_eq!(stored.ops.len(), RECENT_OPS);
    assert_eq!(stored.ops[0].op_id, "op-20");
}
