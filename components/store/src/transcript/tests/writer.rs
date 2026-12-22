use std::time::Duration;

use anyhow::{Result, bail};
use serde_json::json;

use super::{Fault, TestRecord, text, tool, turn_end};
use crate::agent_model::Event;
use crate::artifacts::ArtifactStore;
use crate::transcript::images;
use crate::transcript::position::{Arrival, Held, SkipReason};
use crate::transcript::record::{DecisionKind, Owner, StoredSession, TranscriptRecord as _};
use crate::transcript::sqlite;
use crate::transcript::writer::{
    HubChange, HubOutcome, Live, MachineOutcome, Reading, TranscriptWriter, WriterPolicy,
};
use crate::transcript_anchors::CALL_ANCHOR_UPDATE;

const EPOCH: &str = "e";

fn writer(sessions: &[&str]) -> TranscriptWriter {
    let mut writer = TranscriptWriter::new(WriterPolicy::default());
    for session in sessions {
        writer.open(session, StoredSession::default()).unwrap();
    }
    writer
}

fn send(
    writer: &mut TranscriptWriter,
    session: &str,
    seq: u64,
    event: Event,
    now: i64,
) -> Vec<Live> {
    let project = || Ok(Reading::Observed(vec![event.into()]));
    match writer
        .machine(session, (EPOCH, seq), Arrival::Later, now, project)
        .unwrap()
    {
        MachineOutcome::Applied { live } => live,
        other => panic!("not applied: {other:?}"),
    }
}

fn hub(writer: &mut TranscriptWriter, op: &str, change: HubChange) -> HubOutcome {
    writer.hub("s", op, change, 0).unwrap()
}

fn freeze(before_seq: u64) -> HubChange {
    HubChange::Freeze {
        before_seq,
        fork_id: "fork".to_owned(),
    }
}

fn delta(live: &[Live]) -> &str {
    let Event::Update { update } = &live[0].envelope.event else {
        panic!("expected an update");
    };
    update["content"]["text"].as_str().unwrap()
}

#[test]
fn an_open_block_waits_for_the_checkpoint_while_deltas_go_out_at_once() {
    let (mut writer, mut record) = (writer(&["s"]), TestRecord::new());
    assert_eq!(delta(&send(&mut writer, "s", 1, text("a"), 0)), "a");
    let live = send(&mut writer, "s", 2, text("b"), 100);
    assert_eq!(delta(&live), "b", "clients get the delta, not the row");
    assert_eq!((live[0].envelope.seq, live[0].row_seq), (1, Some(0)));
    assert!(writer.write_due(&mut record, 1_499).settled.is_empty());
    assert_eq!(writer.next_due_ms(), Some(1_500));
    assert!(writer.acks_due().is_empty());

    assert_eq!(writer.write_due(&mut record, 1_500).settled.len(), 1);
    assert_eq!(record.durable("s", EPOCH), 2);
    assert_eq!(writer.acks_due()[0].position.durable, 2);
    assert_eq!(
        record.payload("s", 0).unwrap()["update"]["content"]["text"],
        "ab"
    );
    assert_eq!(writer.next_due_ms(), None, "idle sessions cause no writes");
}

#[test]
fn a_closed_block_and_a_decision_are_due_at_once() {
    let (mut writer, mut record) = (writer(&["s"]), TestRecord::new());
    send(&mut writer, "s", 1, text("a"), 0);
    send(&mut writer, "s", 2, tool("tool_call", "t", "pending"), 1);
    assert_eq!(writer.next_due_ms(), Some(1));
    writer.write_due(&mut record, 1);
    assert_eq!(record.durable("s", EPOCH), 2);

    send(&mut writer, "s", 3, turn_end(), 2);
    let report = writer.write_due(&mut record, 2);
    assert!(report.settled[0].decided);
    let pending = record.pending(Owner::Hub);
    assert_eq!(
        (pending[0].source.as_str(), pending[0].row_seq),
        ("m:e:3:0", 2)
    );
    let stored = record.load("s").unwrap().unwrap();
    assert!(stored.open_rows.is_empty(), "the turn end closed the call");
}

/// Closing a stored row needs only its flag, not its content again.
#[test]
fn closing_a_saved_row_does_not_rewrite_it() {
    let (mut writer, mut record) = (writer(&["s"]), TestRecord::new());
    send(&mut writer, "s", 1, text("a"), 0);
    writer.write_due(&mut record, 2_000);
    send(&mut writer, "s", 2, turn_end(), 2_001);
    let commit = writer.prepare(2_001).unwrap();
    let closed = commit.sessions[0].rows.iter().find(|row| row.seq == 0);
    assert!(closed.unwrap().payload.is_none());
}

#[test]
fn input_during_a_commit_belongs_to_the_next_one() {
    let (mut writer, mut record) = (writer(&["s"]), TestRecord::new());
    send(&mut writer, "s", 1, text("a"), 0);
    let commit = writer.prepare(1_500).unwrap();
    send(&mut writer, "s", 2, text("b"), 1_501);
    send(&mut writer, "s", 3, turn_end(), 1_502);
    assert!(writer.prepare(9_999).is_none(), "one commit at a time");
    record.commit(&commit).unwrap();
    writer.settled();
    assert_eq!(writer.acks_due()[0].position.durable, 1);
    writer.write_due(&mut record, 1_503);
    assert_eq!(writer.acks_due()[0].position.durable, 3);
    assert_eq!(
        record.payload("s", 0).unwrap()["update"]["content"]["text"],
        "ab"
    );
}

#[test]
fn a_failed_group_is_repeated_one_session_at_a_time() {
    let (mut writer, mut record) = (writer(&["a", "b", "c"]), TestRecord::new());
    send(&mut writer, "a", 1, turn_end(), 0);
    send(&mut writer, "b", 1, turn_end(), 0);
    record.fault = Fault::Before;
    assert_eq!(writer.write_due(&mut record, 0).errors.len(), 1);
    assert_eq!(writer.failing().count(), 2);
    assert!(writer.acks_due().is_empty());
    assert_eq!(writer.next_due_ms(), Some(100));
    // A healthy session goes on.
    record.fault = Fault::None;
    send(&mut writer, "c", 1, turn_end(), 1);
    assert_eq!(writer.write_due(&mut record, 1).settled[0].session_id, "c");
    // Each repeat stands alone, so one bad session cannot fail the other.
    let first = writer.prepare(100).unwrap();
    assert_eq!(first.sessions.len(), 1);
    writer.failed(100);
    let second = writer.prepare(100).unwrap();
    assert_ne!(first.sessions[0].session_id, second.sessions[0].session_id);
    record.commit(&second).unwrap();
    assert!(writer.settled()[0].decided);
    assert_eq!(writer.next_due_ms(), Some(300), "the delay grows");
    writer.flush();
    assert_eq!(writer.write_due(&mut record, 101).settled.len(), 1);
    assert_eq!(writer.failing().count(), 0);
}

#[test]
fn a_failed_projection_changes_nothing() {
    let mut writer = writer(&["s"]);
    let fail = || -> Result<_> { bail!("account store is busy") };
    let error = writer.machine("s", (EPOCH, 1), Arrival::First, 0, fail);
    assert!(error.is_err());
    assert_eq!(writer.next_due_ms(), None);
    assert_eq!(send(&mut writer, "s", 1, text("a"), 0).len(), 1);
    let unexpected = || -> Result<_> { panic!("a repeat is not projected") };
    let repeated = writer.machine("s", (EPOCH, 1), Arrival::Later, 0, unexpected);
    assert!(matches!(repeated.unwrap(), MachineOutcome::Repeated));
    let gap = writer.machine("s", (EPOCH, 3), Arrival::Later, 0, unexpected);
    assert!(matches!(gap.unwrap(), MachineOutcome::Gap { expected: 2 }));
}

#[test]
fn an_event_without_a_row_moves_the_position() {
    let (mut writer, mut record) = (writer(&["s"]), TestRecord::new());
    let nothing = || Ok(Reading::Observed(Vec::new()));
    writer
        .machine("s", (EPOCH, 1), Arrival::First, 0, nothing)
        .unwrap();
    writer.write_due(&mut record, 1_500);
    assert_eq!(record.durable("s", EPOCH), 1);
    assert_eq!(record.rows("SELECT * FROM core_transcript_rows").len(), 0);
    assert!(sqlite::skipped(&record.db, "s").unwrap().is_empty());
}

#[test]
fn a_discarded_event_is_recorded_and_never_comes_back() {
    use SkipReason::{Refused, RetriesExhausted};
    let (mut writer, mut record) = (writer(&["s"]), TestRecord::new());
    let returned = DecisionKind::PromptUndelivered {
        command_id: "c".to_owned(),
        cmid: None,
        content: vec![json!({"type": "text", "text": "hi"})],
        error: "refused".to_owned(),
    };
    let discard = |writer: &mut TranscriptWriter, seq, reason, decisions| {
        let read = || Ok(Reading::Discarded { reason, decisions });
        writer
            .machine("s", (EPOCH, seq), Arrival::Later, 0, read)
            .unwrap();
    };
    discard(&mut writer, 1, Refused, Vec::new());
    discard(&mut writer, 2, Refused, vec![returned.clone()]);
    let commit = writer.prepare(0).unwrap();
    record.commit(&commit).unwrap();
    writer.settled();
    // The next one extends the stored range; another reason starts its own.
    discard(&mut writer, 3, Refused, Vec::new());
    discard(&mut writer, 4, RetriesExhausted, Vec::new());
    let commit = writer.prepare(1_500).unwrap();
    record.commit(&commit).unwrap();
    record.commit(&commit).unwrap();
    let skipped = sqlite::skipped(&record.db, "s").unwrap();
    let skipped: Vec<_> = skipped
        .iter()
        .map(|range| (range.first, range.through, range.reason))
        .collect();
    assert_eq!(skipped, [(1, 3, Refused), (4, 4, RetriesExhausted)]);
    assert_eq!(record.pending(Owner::Hub)[0].kind, returned);
    assert_eq!(record.rows("SELECT * FROM core_transcript_rows").len(), 0);

    // After a restart a replay is a repeat, whatever admission says now.
    let mut restarted = TranscriptWriter::new(WriterPolicy::default());
    let stored = record.load("s").unwrap().unwrap();
    restarted.open("s", stored).unwrap();
    let read = || -> Result<_> { panic!("a discarded event is not read again") };
    let replayed = restarted.machine("s", (EPOCH, 4), Arrival::First, 0, read);
    assert!(matches!(replayed.unwrap(), MachineOutcome::Repeated));
}

#[test]
fn missing_events_hold_the_output_until_the_owner_accepts_them() {
    use SkipReason::{Handover, OwnerAccepted, Refused};
    let (mut writer, mut record) = (writer(&["s"]), TestRecord::new());
    send(&mut writer, "s", 1, turn_end(), 0);
    writer.write_due(&mut record, 0);
    let mut offer = |writer: &mut TranscriptWriter| {
        let held = || -> Result<_> { panic!("a held event is not projected") };
        let outcome = writer.machine("s", (EPOCH, 42), Arrival::First, 0, held);
        let missing = MachineOutcome::Missing {
            first: 2,
            through: 41,
        };
        assert_eq!(format!("{:?}", outcome.unwrap()), format!("{missing:?}"));
        writer.write_due(&mut record, 0);
    };
    // The worker reconnects, also to a restarted Controller: one entry.
    offer(&mut writer);
    offer(&mut writer);
    assert_eq!(writer.next_due_ms(), None);
    let stored = record.load("s").unwrap().unwrap();
    let mut writer = TranscriptWriter::new(WriterPolicy::default());
    writer.open("s", stored).unwrap();
    assert_eq!(writer.held("s").count(), 0, "not known before the replay");
    let mut offer = |writer: &mut TranscriptWriter| {
        let held = || -> Result<_> { panic!("a held event is not projected") };
        writer
            .machine("s", (EPOCH, 42), Arrival::First, 0, held)
            .unwrap();
        writer.write_due(&mut record, 0);
    };
    offer(&mut writer);
    let gap = Held {
        worker_epoch: EPOCH.to_owned(),
        first: 2,
        through: 41,
    };
    assert_eq!(writer.held("s").collect::<Vec<_>>(), [gap]);
    let pending = record.pending(Owner::Hub);
    assert_eq!(pending.len(), 2, "the turn end and the gap");
    let expected = DecisionKind::OutputHeld {
        worker_epoch: EPOCH.to_owned(),
        first: 2,
        through: 41,
    };
    assert_eq!(pending[1].kind, expected);
    assert_eq!(record.durable("s", EPOCH), 1, "nothing is acknowledged");

    let accept = |writer: &mut TranscriptWriter, through, reason| {
        writer.accept_missing("s", EPOCH, through, reason, 0)
    };
    for (through, reason) in [(40, OwnerAccepted), (41, Handover), (41, Refused)] {
        assert!(accept(&mut writer, through, reason).is_err());
    }
    accept(&mut writer, 41, OwnerAccepted).unwrap();
    assert_eq!(writer.held("s").count(), 0);
    send(&mut writer, "s", 42, text("late"), 0);
    writer.write_due(&mut record, 0);
    assert_eq!(record.durable("s", EPOCH), 42);
    let skipped = sqlite::skipped(&record.db, "s").unwrap();
    assert_eq!((skipped[0].first, skipped[0].through), (2, 41));
    assert_eq!(skipped[0].reason, OwnerAccepted);
}

/// The prefix may be stored already, or freeze and clear may share a commit.
#[test]
fn a_clear_keeps_the_rows_a_fork_reads() {
    for saved in [true, false] {
        let (mut writer, mut record) = (writer(&["s"]), TestRecord::new());
        let call = || json!({"sessionUpdate": CALL_ANCHOR_UPDATE, "callId": "c"});
        send(&mut writer, "s", 1, tool("tool_call", "t", "pending"), 0);
        send(&mut writer, "s", 2, Event::Update { update: call() }, 0);
        if saved {
            writer.write_due(&mut record, 0);
        }
        hub(&mut writer, "fork", freeze(2));
        send(&mut writer, "s", 3, text("gone"), 0);
        hub(&mut writer, "clear", HubChange::Clear);
        assert!(writer.write_due(&mut record, 0).errors.is_empty());
        let rows = || record.rows("SELECT seq,open_kind FROM core_transcript_rows ORDER BY 1");
        let prefix = ["[Integer(0), Null]", "[Integer(1), Null]"];
        assert_eq!(rows(), prefix, "saved {saved}");

        // The new conversation inherits nothing, here or after a restart.
        let stored = record.load("s").unwrap().unwrap();
        assert!(stored.open_rows.is_empty() && stored.anchors.is_empty());
        send(&mut writer, "s", 4, Event::Update { update: call() }, 0);
        send(
            &mut writer,
            "s",
            5,
            tool("tool_call_update", "t", "completed"),
            0,
        );
        assert!(writer.write_due(&mut record, 0).errors.is_empty());
        let new = record.rows("SELECT seq FROM core_transcript_rows WHERE seq>1 ORDER BY 1");
        assert_eq!(new, ["[Integer(3)]", "[Integer(4)]"]);
    }
}

#[test]
fn controller_operations_apply_once_even_after_a_restart() {
    let (mut writer, mut record) = (writer(&["s"]), TestRecord::new());
    let row = || HubChange::Row {
        event: Event::Update {
            update: json!({"sessionUpdate": "user_message_chunk",
                "content": {"type": "text", "text": "hi\0"}}),
        },
        cmid: Some("c1".to_owned()),
        origin: None,
    };
    let first = hub(&mut writer, "op", row());
    assert!(!first.repeated && first.live.len() == 1);
    let again = hub(&mut writer, "op", row());
    assert!(again.repeated && again.live.is_empty() && again.seq == first.seq);
    let report = writer.write_due(&mut record, 0);
    assert_eq!(report.settled[0].ops, ["op"]);
    let payload = record.payload("s", first.seq).unwrap();
    assert_eq!(payload["cmid"], "c1");
    assert_eq!(payload["update"]["content"]["text"], "hi", "NUL is dropped");

    let mut restarted = TranscriptWriter::new(WriterPolicy::default());
    let stored = record.load("s").unwrap().unwrap();
    restarted.open("s", stored).unwrap();
    assert!(hub(&mut restarted, "op", row()).repeated);
    assert!(restarted.hub("s", "", row(), 0).is_err());
    assert!(restarted.hub("closed", "op", row(), 0).is_err());
}

#[test]
fn a_clear_deletes_rows_but_keeps_positions_and_decisions() {
    let (mut writer, mut record) = (writer(&["s"]), TestRecord::new());
    send(&mut writer, "s", 1, turn_end(), 0);
    writer.write_due(&mut record, 0);
    send(&mut writer, "s", 2, text("gone"), 1);
    hub(&mut writer, "clear", HubChange::Clear);
    send(&mut writer, "s", 3, text("kept"), 1);
    writer.flush();
    writer.write_due(&mut record, 1);
    let rows = record.rows("SELECT seq FROM core_transcript_rows");
    assert_eq!(rows, ["[Integer(2)]"]);
    assert_eq!(record.durable("s", EPOCH), 3);
    let pending = record.pending(Owner::Hub);
    assert_eq!(pending.len(), 1);
}

#[test]
fn a_freeze_splits_later_updates_into_new_rows() {
    let (mut writer, mut record) = (writer(&["s"]), TestRecord::new());
    send(&mut writer, "s", 1, tool("tool_call", "t", "pending"), 0);
    send(&mut writer, "s", 2, text("a"), 0);
    hub(&mut writer, "fork", freeze(2));
    let report = writer.write_due(&mut record, 0);
    assert_eq!(report.settled[0].ops, ["fork"], "the fork may read now");
    let prefix = record.rows("SELECT seq,payload FROM core_transcript_rows WHERE seq<2");

    // Restart in between: the stored floor still holds.
    let stored = record.load("s").unwrap().unwrap();
    assert_eq!((stored.freeze_floor, stored.open_rows.len()), (2, 1));
    let mut writer = TranscriptWriter::new(WriterPolicy::default());
    writer.open("s", stored).unwrap();
    send(&mut writer, "s", 3, text("b"), 0);
    send(
        &mut writer,
        "s",
        4,
        tool("tool_call_update", "t", "completed"),
        0,
    );
    assert!(writer.write_due(&mut record, 0).errors.is_empty());
    let after = record.rows("SELECT seq,payload FROM core_transcript_rows WHERE seq<2");
    assert_eq!(prefix, after);
    assert_eq!(
        record.payload("s", 2).unwrap()["update"]["content"]["text"],
        "b"
    );
    assert_eq!(
        record.payload("s", 3).unwrap()["update"]["status"],
        "completed"
    );
    let ahead = freeze(99);
    assert!(writer.hub("s", "ahead", ahead, 0).is_err());
}

#[test]
fn a_session_closes_only_when_nothing_is_owed() {
    let (mut writer, mut record) = (writer(&["s"]), TestRecord::new());
    send(&mut writer, "s", 1, turn_end(), 0);
    assert!(!writer.close("s"), "unsaved");
    writer.write_due(&mut record, 0);
    assert!(!writer.close("s"), "unacknowledged");
    for ack in writer.acks_due() {
        writer.ack_sent(&ack);
    }
    assert!(writer.close("s"));
    assert!(!writer.is_open("s"));
}

/// An image is only a file until a stored row names it.
#[test]
fn the_images_of_a_row_are_kept_from_the_event_to_the_end_of_the_row() {
    let dir = tempfile::tempdir().unwrap();
    let artifacts = ArtifactStore::new(dir.path().to_owned()).unwrap();
    let image = json!({"type": "image", "data": "A".repeat(40_000), "mimeType": "image/png"});
    let event = Event::Update {
        update: json!({"sessionUpdate": "tool_call", "toolCallId": "t", "status": "completed",
            "content": [{"type": "content", "content": image}]}),
    };
    let sweep = |record: &TestRecord| {
        let named = sqlite::images(&record.db).unwrap();
        artifacts
            .prune_unreferenced(&named, Duration::ZERO)
            .unwrap()
    };
    let (mut writer, mut record) = (writer(&["s"]), TestRecord::new());
    let (event, pins) = images::prepare(&artifacts, event).unwrap();
    writer.keep_images("s", pins).unwrap();
    send(&mut writer, "s", 1, event, 0);
    assert_eq!(sweep(&record), 0, "unsaved");
    record.fault = Fault::Before;
    assert_eq!(writer.write_due(&mut record, 0).errors.len(), 1);
    record.fault = Fault::None;
    assert_eq!(sweep(&record), 0, "the commit is repeated later");
    writer.write_due(&mut record, 9_999);
    assert_eq!(writer.next_due_ms(), None);
    assert_eq!(sweep(&record), 0, "the row names it");
    hub(&mut writer, "clear", HubChange::Clear);
    writer.write_due(&mut record, 9_999);
    assert_eq!(sweep(&record), 1);
}
