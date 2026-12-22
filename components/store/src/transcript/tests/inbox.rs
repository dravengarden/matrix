use anyhow::{Result, bail};

use super::{TestRecord, text, tool, turn_end};
use crate::actor_ledger::CoreTx;
use crate::agent_model::{Event, Status};
use crate::persistence::blocks::OpenKind;
use crate::transcript::position::Position;
use crate::transcript::record::{
    Commit, Consumption, DecisionKind, NewDecision, Owner, RowWrite, SessionCommit,
    TranscriptRecord,
};
use crate::transcript::sqlite::{self, TranscriptTables};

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
        at_ms: 1,
        sessions: vec![SessionCommit {
            session_id: "s".to_owned(),
            cleared: Vec::new(),
            next_seq: 10,
            freeze_floor: floor,
            rows,
            positions: vec![Position {
                worker_epoch: "e".to_owned(),
                durable: 3,
            }],
            skipped: Vec::new(),
            decisions,
            ops: Vec::new(),
        }],
    }
}

fn ended(source: &str) -> NewDecision {
    NewDecision {
        source: source.to_owned(),
        row_seq: 3,
        kind: DecisionKind::TurnEnded {
            stop_reason: "end_turn".to_owned(),
        },
    }
}

#[test]
fn only_turn_ends_permissions_and_stops_need_a_decision() {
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
        assert!(DecisionKind::of(&event).is_some(), "{event:?}");
    }
    for event in [
        text("a"),
        tool("tool_call", "t", "completed"),
        lifecycle(Status::Busy),
        lifecycle(Status::Running),
        lifecycle(Status::Starting),
    ] {
        assert!(DecisionKind::of(&event).is_none(), "{event:?}");
    }
}

#[test]
fn a_decision_is_consumed_once_and_a_repeated_commit_does_not_raise_it_again() {
    let mut record = TestRecord::in_ledger();
    let commit = commit(
        vec![row(3, Some(turn_end()), None)],
        0,
        vec![ended("m:e:3:0")],
    );
    record.commit(&commit).unwrap();
    record.commit(&commit).unwrap();
    let pending = sqlite::pending(&record.db, Owner::Hub, 0, 10).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].kind, ended("").kind);
    let id = pending[0].id;

    let mut consume = |owner| record.write(|tx| sqlite::consume(tx, id, owner, 5));
    assert_eq!(consume(Owner::Actor), Consumption::Refused);
    assert_eq!(consume(Owner::Hub), Consumption::First);
    assert_eq!(consume(Owner::Hub), Consumption::Repeated);
    record.commit(&commit).unwrap();
    assert!(
        sqlite::pending(&record.db, Owner::Hub, 0, 10)
            .unwrap()
            .is_empty()
    );
    assert_eq!(record.write(|tx| sqlite::prune_consumed(tx, 5)), 0);
    assert_eq!(record.write(|tx| sqlite::prune_consumed(tx, 6)), 1);
    let gone = record.write(|tx| sqlite::consume(tx, id, Owner::Hub, 7));
    assert_eq!(gone, Consumption::Refused);
}

#[test]
fn a_rolled_back_consumer_leaves_the_decision_pending() {
    let mut record = TestRecord::in_ledger();
    let rows = vec![row(3, Some(turn_end()), None)];
    record.commit(&commit(rows, 0, vec![ended("a")])).unwrap();
    let failed: Result<()> = record.ledger().core(|tx: &CoreTx<'_, TranscriptTables>| {
        assert_eq!(sqlite::consume(tx, 1, Owner::Hub, 5)?, Consumption::First);
        bail!("the effect failed")
    });
    assert!(failed.is_err());
    assert_eq!(
        sqlite::pending(&record.db, Owner::Hub, 0, 10)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn a_transfer_moves_pending_decisions_to_the_new_owner() {
    let mut record = TestRecord::in_ledger();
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
    assert!(
        sqlite::pending(&record.db, Owner::Hub, 0, 10)
            .unwrap()
            .is_empty()
    );
    let pending = sqlite::pending(&record.db, Owner::Actor, 0, 10).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].source, "b");
    let mut consume = |id, owner| record.write(|tx| sqlite::consume(tx, id, owner, 6));
    assert_eq!(consume(2, Owner::Hub), Consumption::Refused);
    assert_eq!(consume(1, Owner::Actor), Consumption::Repeated);
    assert_eq!(consume(2, Owner::Actor), Consumption::First);
}

#[test]
fn a_frozen_row_can_close_but_never_change() {
    let mut record = TestRecord::in_ledger();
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

#[test]
fn deleting_a_session_removes_everything() {
    let mut record = TestRecord::in_ledger();
    let rows = vec![row(3, Some(turn_end()), None)];
    record.commit(&commit(rows, 0, vec![ended("a")])).unwrap();
    let frozen = commit(Vec::new(), 4, Vec::new());
    let mut forked = TestRecord::in_ledger();
    let rows = vec![row(3, Some(turn_end()), None)];
    forked.commit(&commit(rows, 0, Vec::new())).unwrap();
    forked.commit(&frozen).unwrap();
    let refused = forked
        .ledger()
        .core(|tx: &CoreTx<'_, TranscriptTables>| sqlite::delete(tx, "s"));
    assert!(refused.is_err(), "a fork may read row 3");

    record.write(|tx| sqlite::delete(tx, "s"));
    assert!(record.dump().is_empty());
    assert_eq!(record.load("s").unwrap(), None);
}

#[test]
fn a_commit_never_joins_one_that_may_still_roll_back() {
    let mut record = TestRecord::in_ledger();
    let commit = commit(vec![row(3, Some(turn_end()), None)], 0, vec![ended("a")]);
    // The writer would acknowledge worker events that are not durable.
    let joined = record
        .ledger()
        .atomically(|home| TranscriptRecord::commit(home, &commit));
    assert!(joined.is_err());
    assert!(record.dump().is_empty());
    assert!(
        sqlite::apply(&record.db, &commit).is_err(),
        "no transaction"
    );
    assert!(record.dump().is_empty());
    record.commit(&commit).unwrap();
    assert_eq!(record.durable("s", "e"), 3);
}
