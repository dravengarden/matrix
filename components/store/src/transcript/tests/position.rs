use crate::transcript::position::{
    Arrival, Consumed, Cut, MissingReason, Observation, Position, Positions, Skipped,
};

fn at(epoch: &str, durable: u64) -> Position {
    Position {
        worker_epoch: epoch.to_owned(),
        durable,
    }
}

/// Apply the next event and let it touch `rows`.
fn apply(positions: &mut Positions, epoch: &str, seq: u64, rows: &[u64]) {
    let arrival = if seq == 1 {
        Arrival::First
    } else {
        Arrival::Later
    };
    let Observation::Apply(admitted) = positions.observe(epoch, seq, arrival) else {
        panic!("event {seq} was not admitted");
    };
    for row in rows {
        positions.touch(*row, Some(&admitted));
    }
    positions.consume(admitted);
}

fn commit(positions: &mut Positions) -> Cut {
    let cut = positions.begin_cut().expect("no cut is outstanding");
    positions.settle_cut();
    cut
}

fn consumed(epoch: &str, first: u64, last: u64) -> Option<Consumed> {
    Some(Consumed {
        worker_epoch: epoch.to_owned(),
        first,
        last,
    })
}

#[test]
fn durable_moves_only_when_the_cut_is_settled() {
    let mut positions = Positions::default();
    for seq in 1..=3 {
        apply(&mut positions, "e", seq, &[10]);
    }
    assert_eq!(positions.durable("e"), 0);
    assert!(positions.acks_due().is_empty());

    let cut = positions.begin_cut().unwrap();
    assert_eq!(cut.positions, [at("e", 3)]);
    // Input goes on while the commit is written, and stays out of it.
    apply(&mut positions, "e", 4, &[10]);
    assert_eq!(positions.begin_cut(), None, "D cannot pass an open cut");
    assert!(positions.acks_due().is_empty());

    positions.settle_cut();
    assert_eq!(positions.acks_due(), [at("e", 3)]);
    assert_eq!(commit(&mut positions).positions, [at("e", 4)]);
    assert_eq!(positions.acks_due(), [at("e", 4)], "one cumulative ACK");
}

#[test]
fn joined_rows_map_to_the_events_they_consumed() {
    let mut positions = Positions::default();
    apply(&mut positions, "e", 1, &[1]); // a tool call opens
    apply(&mut positions, "e", 2, &[2]);
    apply(&mut positions, "e", 3, &[2]);
    apply(&mut positions, "e", 4, &[]); // no row
    apply(&mut positions, "e", 5, &[1]); // the tool call again
    apply(&mut positions, "e", 6, &[6, 7]); // one event, two rows
    positions.touch(8, None); // a Controller row
    let unsaved: Vec<_> = positions
        .unsaved_rows()
        .map(|(row, consumed)| (row, consumed.cloned()))
        .collect();
    let expected = [
        (1, consumed("e", 1, 5)),
        (2, consumed("e", 2, 3)),
        (6, consumed("e", 6, 6)),
        (7, consumed("e", 6, 6)),
        (8, None),
    ];
    assert_eq!(unsaved, expected);
    let cut = commit(&mut positions);
    assert_eq!(cut.rows.into_iter().collect::<Vec<_>>(), expected);
    assert_eq!(cut.positions, [at("e", 6)]);
    // After a cut only the new events count.
    apply(&mut positions, "e", 7, &[1]);
    assert!(positions.is_unsaved(1) && !positions.is_unsaved(2));
    assert_eq!(commit(&mut positions).rows[&1], consumed("e", 7, 7));
}

#[test]
fn rowless_events_still_move_the_position() {
    let mut positions = Positions::default();
    apply(&mut positions, "e", 1, &[]);
    let cut = commit(&mut positions);
    assert!(cut.rows.is_empty());
    assert_eq!(cut.positions, [at("e", 1)]);
}

#[test]
fn a_gap_on_a_live_connection_asks_for_a_replay() {
    let mut positions = Positions::default();
    apply(&mut positions, "e", 1, &[1]);
    for _ in 0..2 {
        assert_eq!(
            positions.observe("e", 3, Arrival::Later),
            Observation::Gap { expected: 2 }
        );
    }
    assert_eq!(commit(&mut positions).positions, [at("e", 1)]);
    // An epoch never seen has a gap too, unless its connection is new.
    assert_eq!(
        positions.observe("other", 4, Arrival::Later),
        Observation::Gap { expected: 1 }
    );
    // The replay after the reconnect fills the gap.
    assert_eq!(
        positions.observe("e", 1, Arrival::First),
        Observation::Repeat { durable: true }
    );
    apply(&mut positions, "e", 2, &[2]);
    apply(&mut positions, "e", 3, &[2]);
    let cut = commit(&mut positions);
    assert_eq!(cut.positions, [at("e", 3)]);
    assert!(cut.skipped.is_empty());
}

#[test]
fn a_first_sequence_above_one_is_held_until_somebody_names_the_reason() {
    use MissingReason::{Handover, OwnerAccepted};
    let mut positions = Positions::default();
    let missing = |first, through| Observation::Missing { first, through };
    // Every reconnect reports it again; nothing is applied or acknowledged.
    for _ in 0..3 {
        assert_eq!(positions.observe("e", 42, Arrival::First), missing(1, 41));
        assert_eq!(
            positions.observe("e", 43, Arrival::Later),
            Observation::Gap { expected: 1 }
        );
        let cut = commit(&mut positions);
        assert!(cut.positions.is_empty() && cut.skipped.is_empty());
        assert!(positions.acks_due().is_empty());
    }
    // Only the reported gap can be accepted, and once.
    assert!(!positions.accept_missing("e", 40, Handover));
    assert!(!positions.accept_missing("other", 41, Handover));
    assert!(positions.accept_missing("e", 41, Handover));
    assert!(!positions.accept_missing("e", 41, Handover));
    let Observation::Apply(admitted) = positions.observe("e", 42, Arrival::Later) else {
        panic!("the held event is next");
    };
    positions.consume(admitted);
    let cut = commit(&mut positions);
    let skipped = Skipped {
        worker_epoch: "e".to_owned(),
        first: 1,
        through: 41,
        reason: Handover,
    };
    assert_eq!(cut.skipped, [skipped]);
    assert_eq!(cut.positions, [at("e", 42)]);
    assert!(commit(&mut positions).skipped.is_empty(), "recorded once");

    // With a stored position, no Hub can have acknowledged the rest.
    let mut positions = Positions::hydrate([at("e", 10)]);
    assert_eq!(positions.observe("e", 13, Arrival::First), missing(11, 12));
    assert!(!positions.accept_missing("e", 12, Handover));
    assert!(positions.accept_missing("e", 12, OwnerAccepted));
    // A replay that does bring the events withdraws the report.
    let mut positions = Positions::hydrate([at("e", 10)]);
    positions.observe("e", 13, Arrival::First);
    let Observation::Apply(admitted) = positions.observe("e", 11, Arrival::First) else {
        panic!("the ordinary continuation");
    };
    positions.consume(admitted);
    assert!(!positions.accept_missing("e", 12, OwnerAccepted));
}

#[test]
fn repeats_are_never_applied_again() {
    let mut positions = Positions::hydrate([at("e", 5)]);
    apply(&mut positions, "e", 6, &[1]);
    assert_eq!(
        positions.observe("e", 5, Arrival::Later),
        Observation::Repeat { durable: true }
    );
    assert_eq!(
        positions.observe("e", 6, Arrival::Later),
        Observation::Repeat { durable: false },
        "applied, but only its commit may acknowledge it"
    );
    assert_eq!(positions.acks_due(), [at("e", 5)]);
    assert_eq!(
        positions.observe("e", 0, Arrival::Later),
        Observation::Repeat { durable: true }
    );
    assert_eq!(
        positions.observe("unknown", 0, Arrival::Later),
        Observation::Repeat { durable: false }
    );
}

#[test]
fn epochs_have_independent_positions() {
    let mut positions = Positions::default();
    for seq in 1..=3 {
        apply(&mut positions, "old", seq, &[1]);
    }
    commit(&mut positions);
    // The replacement starts again at one, and updates the same row.
    apply(&mut positions, "new", 1, &[1]);
    assert_eq!(positions.durable("new"), 0);
    // The old worker still drains its last events.
    apply(&mut positions, "old", 4, &[2]);
    let cut = commit(&mut positions);
    assert_eq!(cut.positions, [at("new", 1), at("old", 4)]);
    assert_eq!(cut.rows[&1], consumed("new", 1, 1));
    assert_eq!(positions.acks_due(), [at("new", 1), at("old", 4)]);
    // A restart keeps them apart.
    let mut positions = Positions::hydrate(cut.positions);
    assert_eq!(
        positions.observe("old", 2, Arrival::First),
        Observation::Repeat { durable: true }
    );
    apply(&mut positions, "new", 2, &[]);
}

#[test]
fn a_lost_acknowledgement_is_sent_again_once_for_each_replay() {
    let mut positions = Positions::default();
    for seq in 1..=5 {
        apply(&mut positions, "e", seq, &[1]);
    }
    commit(&mut positions);
    positions.ack_sent("e", 5);
    assert!(positions.acks_due().is_empty());

    for _ in 0..2 {
        // The worker replays from 3, so it never received the ACK.
        let mut sent = 0;
        for seq in 3..=5 {
            positions.observe("e", seq, Arrival::Later);
            for ack in positions.acks_due() {
                assert_eq!(ack, at("e", 5));
                positions.ack_sent("e", ack.durable);
                sent += 1;
            }
        }
        assert_eq!(sent, 1);
    }
    // A reconnect whose replay continues past the last repeat asks again too.
    positions.observe("e", 5, Arrival::First);
    assert_eq!(positions.acks_due(), [at("e", 5)]);
    // Nobody can acknowledge beyond D.
    apply(&mut positions, "e", 6, &[1]);
    positions.ack_sent("e", 6);
    commit(&mut positions);
    assert_eq!(positions.acks_due(), [at("e", 6)]);
}

#[test]
fn a_restarted_controller_answers_a_replay_it_had_stored() {
    // D is stored, the ACK was never sent, and the process ended.
    let mut positions = Positions::hydrate([at("e", 7)]);
    assert!(positions.acks_due().is_empty(), "nobody asked yet");
    assert_eq!(
        positions.observe("e", 1, Arrival::First),
        Observation::Repeat { durable: true }
    );
    assert_eq!(positions.acks_due(), [at("e", 7)]);
}
