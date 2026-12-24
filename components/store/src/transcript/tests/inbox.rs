use anyhow::{Result, bail};

use serde_json::json;

use super::{TestRecord, text, tool, turn_end, turn_started};
use crate::actor_ledger::CoreTx;
use crate::agent_model::{Event, Status};
use crate::persistence::blocks::OpenKind;
use crate::transcript::position::{Arrival, Position};
use crate::transcript::projection::ProjectionState;
use crate::transcript::record::{
    Commit, Consumption, DecisionKind, NewDecision, Owner, Reader, RowWrite, SessionCommit,
    StoredSession, TranscriptRecord,
};
use crate::transcript::sqlite::{self, TranscriptTables};
use crate::transcript::writer::{Observed, Reading, TranscriptWriter, WriterPolicy};

fn row(seq: u64, payload: Option<Event>, open: Option<OpenKind>) -> RowWrite {
    RowWrite {
        seq,
        payload: payload.map(|event| serde_json::to_value(event).unwrap()),
        open,
        anchor_key: None,
        consumed: None,
    }
}

fn commit(rows: Vec<RowWrite>, floor: u64, decisions: Vec<NewDecision>) -> Commit {
    Commit {
        bytes: 0,
        at_ms: 1,
        sessions: vec![SessionCommit {
            session_id: "s".to_owned(),
            cleared_before: None,
            continues: None,
            next_seq: 10,
            freeze_floor: floor,
            projection: ProjectionState::default(),
            forks: Vec::new(),
            rows,
            positions: vec![Position {
                worker_epoch: "e".to_owned(),
                durable: 3,
            }],
            skipped: Vec::new(),
            decisions,
            ops: Vec::new(),
        }],
        incidents: Vec::new(),
    }
}

fn ended(source: &str) -> NewDecision {
    NewDecision {
        source: source.to_owned(),
        row_seq: 3,
        kind: DecisionKind::TurnEnded {
            turn_id: Some("t".to_owned()),
            stop_reason: "end_turn".to_owned(),
        },
    }
}

#[test]
fn among_events_only_turn_ends_permissions_and_stops_need_a_decision() {
    let lifecycle = |status| Event::Lifecycle {
        status,
        detail: None,
    };
    let request = Event::PermissionRequest {
        request_id: "1".to_owned(),
        tool_call: serde_json::json!({}),
        options: serde_json::json!([]),
    };
    let resolved = Event::PermissionResolved {
        request_id: "1".to_owned(),
        option_id: None,
    };
    for event in [
        turn_end(),
        request,
        resolved,
        lifecycle(Status::Crashed),
        lifecycle(Status::Exited),
        lifecycle(Status::Interrupted),
    ] {
        assert!(DecisionKind::of(&event, None).is_some(), "{event:?}");
    }
    for event in [
        text("a"),
        tool("tool_call", "t", "completed"),
        lifecycle(Status::Busy),
        lifecycle(Status::Running),
        lifecycle(Status::Starting),
    ] {
        assert!(DecisionKind::of(&event, None).is_none(), "{event:?}");
    }
}

#[test]
fn a_decision_is_consumed_once_and_a_repeated_commit_does_not_raise_it_again() {
    let mut record = TestRecord::new();
    let commit = commit(
        vec![row(3, Some(turn_end()), None)],
        0,
        vec![ended("m:e:3:0")],
    );
    record.commit(&commit).unwrap();
    record.commit(&commit).unwrap();
    let pending = record.pending(Owner::Hub);
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].kind, ended("").kind);
    let id = pending[0].id;

    let mut consume = |owner| record.write(|tx| sqlite::consume(tx, id, owner, 5));
    assert_eq!(consume(Owner::Actor), Consumption::Refused);
    assert_eq!(consume(Owner::Hub), Consumption::First);
    assert_eq!(consume(Owner::Hub), Consumption::Repeated);
    record.commit(&commit).unwrap();
    assert!(record.pending(Owner::Hub).is_empty());
    let due = 5 + sqlite::CONSUMED_RETENTION_MS;
    assert_eq!(record.write(|tx| sqlite::prune_consumed(tx, due, 9)), 0);
    let mut prune = |limit| record.write(|tx| sqlite::prune_consumed(tx, due + 1, limit));
    assert_eq!((prune(0), prune(9)), (0, 1));
    let gone = record.write(|tx| sqlite::consume(tx, id, Owner::Hub, 7));
    assert_eq!(gone, Consumption::Refused);
}

#[test]
fn a_rolled_back_consumer_leaves_the_decision_pending() {
    let mut record = TestRecord::new();
    let rows = vec![row(3, Some(turn_end()), None)];
    record.commit(&commit(rows, 0, vec![ended("a")])).unwrap();
    let failed: Result<()> = record.ledger().core(|tx: &CoreTx<'_, TranscriptTables>| {
        assert_eq!(sqlite::consume(tx, 1, Owner::Hub, 5)?, Consumption::First);
        bail!("the effect failed")
    });
    assert!(failed.is_err());
    assert_eq!(record.pending(Owner::Hub).len(), 1);
}

#[test]
fn a_transfer_moves_pending_decisions_to_the_new_owner() {
    let mut record = TestRecord::new();
    let rows = vec![row(3, Some(turn_end()), None)];
    record
        .commit(&commit(rows, 0, vec![ended("a"), ended("b")]))
        .unwrap();
    let first = record.write(|tx| sqlite::consume(tx, 1, Owner::Hub, 5));
    assert_eq!(first, Consumption::First);
    for _ in 0..2 {
        assert!(record.write(|tx| sqlite::transfer(tx, "s", Owner::Hub, Owner::Actor)));
    }
    assert!(!record.write(|tx| sqlite::transfer(tx, "missing", Owner::Hub, Owner::Actor)));
    assert!(record.pending(Owner::Hub).is_empty());
    let pending = record.pending(Owner::Actor);
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].source, "b");
    let mut consume = |id, owner| record.write(|tx| sqlite::consume(tx, id, owner, 6));
    assert_eq!(consume(2, Owner::Hub), Consumption::Refused);
    assert_eq!(consume(1, Owner::Actor), Consumption::Repeated);
    assert_eq!(consume(2, Owner::Actor), Consumption::First);
}

#[test]
fn a_frozen_row_can_close_but_never_change() {
    let mut record = TestRecord::new();
    let open = Some(OpenKind::Tool);
    let call = || Some(tool("tool_call", "t", "pending"));
    let freeze = commit(vec![row(2, call(), open)], 5, Vec::new());
    record.commit(&freeze).unwrap();
    record.commit(&freeze).unwrap();
    record
        .commit(&commit(vec![row(2, None, None)], 5, Vec::new()))
        .unwrap();
    let changed = Some(tool("tool_call", "t", "completed"));
    let error = record
        .commit(&commit(vec![row(2, changed, None)], 5, Vec::new()))
        .unwrap_err();
    assert!(format!("{error:#}").contains("frozen"), "{error:#}");
    assert_eq!(
        record.payload("s", 2).unwrap()["update"]["status"],
        "pending"
    );
    let missing = commit(vec![row(7, None, None)], 5, Vec::new());
    assert!(record.commit(&missing).is_err());
}

fn observe(writer: &mut TranscriptWriter, seq: u64, item: Observed) {
    let read = || Ok(Reading::Observed(vec![item]));
    writer
        .machine("s", ("e", seq), Arrival::Later, 0, read)
        .unwrap();
}

/// The owner needs these facts, but they are no rows of the transcript.
#[test]
fn turns_native_ids_and_returned_prompts_reach_the_inbox_in_order() {
    let mut record = TestRecord::new();
    let mut writer = TranscriptWriter::new(WriterPolicy::default());
    writer.open("s", StoredSession::default()).unwrap();
    let native = DecisionKind::NativeId {
        agent_session_id: "n".to_owned(),
        materialized: true,
    };
    let undelivered = DecisionKind::PromptUndelivered {
        command_id: "c".to_owned(),
        cmid: Some("m".to_owned()),
        content: vec![json!({"type": "image", "data": "x".repeat(sqlite::LARGE_ROW)})],
        error: "refused".to_owned(),
    };
    let end = |turn: &str| Observed::Event {
        event: turn_end(),
        cmid: None,
        turn: Some(turn.to_owned()),
    };
    observe(&mut writer, 1, Observed::Decision(native.clone()));
    observe(&mut writer, 2, turn_started("a"));
    observe(&mut writer, 3, turn_started("b"));
    // Turn a is no longer the current one: a notice for the reader, and still
    // the end of its prompt for the owner.
    observe(&mut writer, 4, end("a"));
    observe(&mut writer, 5, end("b"));
    observe(&mut writer, 6, Observed::Decision(undelivered.clone()));
    let commit = writer.prepare(0).unwrap();
    assert!(commit.bytes < sqlite::LARGE_ROW, "the prompt is an Object");
    record.commit(&commit).unwrap();
    record.commit(&commit).unwrap();

    let ended = |turn: &str| DecisionKind::TurnEnded {
        turn_id: Some(turn.to_owned()),
        stop_reason: "end_turn".to_owned(),
    };
    let started = |turn: &str| DecisionKind::TurnStarted {
        turn_id: turn.to_owned(),
        command_id: format!("command-{turn}"),
    };
    let seen: Vec<_> = record
        .pending(Owner::Hub)
        .into_iter()
        .map(|entry| (entry.row_seq, entry.kind))
        .collect();
    let expected = [
        (0, native),
        (0, started("a")),
        (0, started("b")),
        (0, ended("a")),
        (1, ended("b")),
        (2, undelivered),
    ];
    assert_eq!(seen, expected);
    assert_eq!(record.page("s", Reader::Session).len(), 2);

    // The Object goes with its entry.
    let objects = |record: &TestRecord| record.rows("SELECT 1 FROM core_objects").len();
    assert_eq!(objects(&record), 1);
    for id in 1..=6 {
        record.write(|tx| sqlite::consume(tx, id, Owner::Hub, 5));
    }
    assert_eq!(objects(&record), 1);
    let due = 6 + sqlite::CONSUMED_RETENTION_MS;
    assert_eq!(record.write(|tx| sqlite::prune_consumed(tx, due, 9)), 6);
    assert_eq!(objects(&record), 0);
}
