//! Rows that the Hub or the Session actor has decided: the record checks them.

use serde_json::json;

use super::{Fault, TestRecord, text, tool, turn_end};
use crate::agent_model::Event;
use crate::model::Envelope;
use crate::transcript::position::SkipReason;
use crate::transcript::record::{Commit, StoredSession, TranscriptRecord as _};
use crate::transcript::sqlite;
use crate::transcript::writer::{Decided, Output, Refusal, TranscriptWriter, WriterPolicy};
use crate::transcript_anchors::SUBAGENT_UPDATE;

fn envelope(seq: u64, event: Event) -> Envelope {
    Envelope {
        session_id: "s".to_owned(),
        seq,
        event,
        cmid: None,
    }
}

fn step(runtime_seq: u64, events: Vec<Envelope>) -> Decided {
    Decided {
        events,
        output: Some(Output {
            worker_epoch: "e".to_owned(),
            runtime_seq,
            skipped: None,
        }),
        ..Decided::default()
    }
}

fn change(event: Envelope) -> Decided {
    Decided {
        events: vec![event],
        ..Decided::default()
    }
}

fn open(record: &mut TestRecord) -> TranscriptWriter {
    let mut writer = TranscriptWriter::new(WriterPolicy::default());
    let stored = record.load("s").unwrap().unwrap_or_default();
    writer.open("s", stored).unwrap();
    writer
}

fn take(
    writer: &mut TranscriptWriter,
    record: &TestRecord,
    step: Decided,
) -> Result<bool, Refusal> {
    writer.decided("s", step, 0, |seq| record.payload("s", seq))
}

#[test]
fn decided_rows_are_stored_with_their_worker_position() {
    let mut record = TestRecord::new();
    let mut writer = open(&mut record);
    for (at, event) in [text("a"), text("b"), turn_end()].into_iter().enumerate() {
        let seq = at as u64;
        let one = step(seq + 1, vec![envelope(seq, event)]);
        assert_eq!(take(&mut writer, &record, one), Ok(true));
    }
    assert!(writer.acks_due().is_empty(), "nothing is stored yet");
    writer.write_due(&mut record, 0);
    assert_eq!(writer.acks_due()[0].position.durable, 3);
    let joined = record.payload("s", 0).unwrap();
    assert_eq!(joined["update"]["content"]["text"], "ab");
    assert!(record.payload("s", 1).is_none(), "the second delta joined");
    assert_eq!(record.payload("s", 2).unwrap()["kind"], "turn_end");
    assert!(
        record
            .pending(crate::transcript::record::Owner::Hub)
            .is_empty()
    );

    // A restarted writer goes on from there, also inside an open row.
    let mut writer = open(&mut record);
    assert_eq!(writer.next_seq("s"), Some(3));
    let next = step(4, vec![envelope(3, text("c"))]);
    assert_eq!(take(&mut writer, &record, next), Ok(true));
}

#[test]
fn a_repeated_step_changes_nothing_and_another_one_is_refused() {
    let mut record = TestRecord::new();
    let mut writer = open(&mut record);
    let steps = [
        step(1, vec![envelope(0, text("a")), envelope(1, text("b"))]),
        step(2, vec![envelope(2, tool("tool_call", "t", "completed"))]),
    ];
    for one in &steps {
        assert_eq!(take(&mut writer, &record, one.clone()), Ok(true));
    }
    for one in &steps {
        assert_eq!(take(&mut writer, &record, one.clone()), Ok(false));
    }
    writer.write_due(&mut record, 0);
    let before = record.dump();

    let refused = |writer: &mut TranscriptWriter, one, why| {
        assert_eq!(take(writer, &record, one), Err(why));
    };
    let other = step(1, vec![envelope(0, text("x")), envelope(1, text("b"))]);
    refused(&mut writer, other, Refusal::Different { seq: 0 });
    let gap = step(3, vec![envelope(4, text("x"))]);
    let (expected, found) = (3, 4);
    refused(&mut writer, gap, Refusal::Gap { expected, found });
    let inside = step(3, vec![envelope(3, text("x")), envelope(5, text("y"))]);
    let (expected, found) = (4, 5);
    refused(&mut writer, inside, Refusal::Gap { expected, found });
    let missing = step(5, vec![envelope(3, text("x"))]);
    refused(
        &mut writer,
        missing,
        Refusal::MissingOutput { runtime_seq: 5 },
    );
    let new_rows = step(2, vec![envelope(3, text("x"))]);
    refused(&mut writer, new_rows, Refusal::Mixed);
    let known_rows = step(3, vec![envelope(2, tool("tool_call", "t", "completed"))]);
    refused(&mut writer, known_rows, Refusal::Mixed);
    let foreign = Envelope {
        session_id: "other".to_owned(),
        ..envelope(3, text("x"))
    };
    refused(&mut writer, change(foreign), Refusal::OtherSession);
    assert_eq!(writer.next_seq("s"), Some(3), "a refusal changes nothing");
    assert!(writer.next_due_ms().is_none());
    assert_eq!(record.dump(), before);
}

/// Its memory is gone, so only the stored rows can answer.
#[test]
fn a_restarted_writer_recognizes_a_closed_row_but_not_a_joined_one() {
    let mut record = TestRecord::new();
    let mut writer = open(&mut record);
    let joined = step(1, vec![envelope(0, text("a")), envelope(1, text("b"))]);
    let closed = change(envelope(2, turn_end()));
    take(&mut writer, &record, joined.clone()).unwrap();
    take(&mut writer, &record, closed.clone()).unwrap();
    writer.write_due(&mut record, 0);

    let mut writer = open(&mut record);
    assert_eq!(take(&mut writer, &record, closed), Ok(false));
    let refused = take(&mut writer, &record, joined);
    assert_eq!(refused, Err(Refusal::Different { seq: 0 }));
}

#[test]
fn a_session_that_the_ledger_does_not_keep_is_refused() {
    let record = TestRecord::new();
    let mut writer = TranscriptWriter::new(WriterPolicy::default());
    let one = change(envelope(0, text("a")));
    assert_eq!(take(&mut writer, &record, one), Err(Refusal::NotKept));
}

/// Two writers, or a ledger restored under a running one.
#[test]
fn a_commit_that_does_not_go_on_from_the_stored_end_fails() {
    let mut record = TestRecord::new();
    let (mut first, mut second) = (open(&mut record), open(&mut record));
    take(&mut first, &record, change(envelope(0, turn_end()))).unwrap();
    for seq in 0..2 {
        take(&mut second, &record, change(envelope(seq, turn_end()))).unwrap();
        if seq == 0 {
            assert!(second.write_due(&mut record, 0).errors.is_empty());
        }
    }
    take(&mut second, &record, change(envelope(2, turn_end()))).unwrap();
    second.write_due(&mut record, 0);
    take(&mut first, &record, change(envelope(1, turn_end()))).unwrap();
    let report = first.write_due(&mut record, 0);
    assert!(format!("{:#}", report.errors[0]).contains("ends at 3, not at 0"));
}

#[test]
fn a_commit_whose_reply_was_lost_is_repeated() {
    let mut record = TestRecord::new();
    let mut writer = open(&mut record);
    take(&mut writer, &record, change(envelope(0, turn_end()))).unwrap();
    record.fault = Fault::LostReply;
    assert_eq!(writer.write_due(&mut record, 0).errors.len(), 1);
    record.fault = Fault::None;
    let commit: Commit = writer.prepare(10_000).unwrap();
    record.commit(&commit).unwrap();
    writer.settled();
    assert_eq!(record.load("s").unwrap().unwrap().next_seq, 1);
}

#[test]
fn a_refused_worker_event_is_passed_with_its_reason() {
    let mut record = TestRecord::new();
    let mut writer = open(&mut record);
    let mut one = step(1, Vec::new());
    one.output.as_mut().unwrap().skipped = Some(SkipReason::Refused);
    assert_eq!(take(&mut writer, &record, one), Ok(true));
    writer.write_due(&mut record, 10_000);
    assert_eq!(record.durable("s", "e"), 1);
    let skipped = sqlite::skipped(&record.db, "s").unwrap();
    assert_eq!(skipped[0].reason, SkipReason::Refused);
}

/// The end of a subagent changes an older row. The row names the sequence of
/// the event that ended it, which is how a later reader finds it.
#[test]
fn the_end_of_a_subagent_replaces_its_row_in_place() {
    let snapshot = |state: &str, revision: u64, terminal: Option<u64>| Event::Update {
        update: json!({"sessionUpdate": SUBAGENT_UPDATE, "sessionId": "child",
            "state": state, "revision": revision, "terminalSeq": terminal}),
    };
    let mut record = TestRecord::new();
    let mut writer = open(&mut record);
    for (seq, event) in [
        snapshot("running", 1, None),
        turn_end(),
        snapshot("idle", 2, Some(2)),
    ]
    .into_iter()
    .enumerate()
    {
        take(&mut writer, &record, change(envelope(seq as u64, event))).unwrap();
        writer.write_due(&mut record, 0);
    }
    assert!(record.payload("s", 2).is_none());
    let row = record.payload("s", 0).unwrap();
    assert_eq!(row["update"]["terminalSeq"], 2);
    let stored: StoredSession = record.load("s").unwrap().unwrap();
    assert_eq!((stored.next_seq, stored.anchors[0].seq), (3, 0));
}
