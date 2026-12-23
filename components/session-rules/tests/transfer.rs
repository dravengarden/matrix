//! One draft and one transfer, with commands in any order and repeated.
#![allow(clippy::unwrap_used)]

use matrix_session_rules::transfer::{
    Answer, Command, Direction, Effect, Move, Reason, Row, State, Transfer,
};
use matrix_session_rules::{Now, Rules, settled};
use proptest::prelude::*;

fn decide(state: &State, command: Command) -> (State, Vec<Effect>) {
    let out = settled(Transfer::decide(state, command, Now::from_unix_ms(0)));
    (out.state, out.effects)
}

fn moves(direction: Direction, row: Row) -> Command {
    let draft = "d".to_owned();
    Command::Move {
        it: Move { direction, draft },
        trashed: false,
        reserved: false,
        row,
    }
}

fn answer(state: &State) -> Answer {
    state.as_ref().unwrap().answer
}

#[test]
fn a_restored_draft_is_held_until_the_library_ends_the_transfer() {
    let draft = || "d".to_owned();
    let (state, effects) = decide(&None, moves(Direction::Take, Row::Absent));
    assert_eq!(effects, [Effect::Add { draft: draft() }]);
    assert_eq!(state.as_ref().unwrap().holds(), Some("d"));
    assert!(state.as_ref().unwrap().blocks_purge());
    let (state, effects) = decide(&state, Command::End);
    assert_eq!(effects, [Effect::Release { draft: draft() }]);
    assert_eq!(state.as_ref().unwrap().holds(), None);
    assert!(!state.as_ref().unwrap().blocks_purge());
    assert_eq!(answer(&state), Answer::Moved);
}

#[test]
fn asking_first_refuses_a_move_that_comes_late() {
    let reason = Reason::NeverTold;
    let (asked, _) = decide(&None, Command::Ask);
    for direction in [Direction::Take, Direction::Give] {
        let row = match direction {
            Direction::Take => Row::Absent,
            Direction::Give => Row::Present,
        };
        let (late, effects) = decide(&asked, moves(direction, row));
        assert_eq!(
            (answer(&late), effects),
            (Answer::Refused { reason }, vec![])
        );
    }
}

#[test]
fn a_session_in_the_trash_or_reserved_refuses_both_directions_for_good() {
    for (direction, row) in [
        (Direction::Take, Row::Absent),
        (Direction::Give, Row::Present),
    ] {
        for (trashed, reserved, reason) in [
            (true, false, Reason::Trashed),
            (false, true, Reason::Reserved),
        ] {
            let Command::Move { it, row, .. } = moves(direction, row) else {
                unreachable!()
            };
            let refused = Command::Move {
                it,
                trashed,
                reserved,
                row,
            };
            let (state, effects) = decide(&None, refused);
            assert_eq!(
                (answer(&state), effects),
                (Answer::Refused { reason }, vec![])
            );
            // The same transfer again, after the session came back.
            let (again, effects) = decide(&state, moves(direction, row));
            assert_eq!((again, effects), (state, vec![]));
        }
    }
}

#[test]
fn a_draft_edited_after_the_library_recorded_it_stays_in_the_session() {
    let (state, effects) = decide(&None, moves(Direction::Give, Row::Changed));
    let reason = Reason::Changed;
    assert_eq!(
        (answer(&state), effects),
        (Answer::Refused { reason }, vec![])
    );
    // Repeated after the edit was undone: the library has given up already.
    let (again, effects) = decide(&state, moves(Direction::Give, Row::Present));
    assert_eq!((again, effects), (state, vec![]));
}

proptest! {
    /// The draft moves at most once, the answer never changes, and it always
    /// says what really happened.
    #[test]
    fn repeats_and_any_order_move_a_draft_at_most_once(
        take: bool,
        steps in prop::collection::vec((0..3u8, any::<bool>(), any::<bool>()), 1..12),
    ) {
        let direction = if take { Direction::Take } else { Direction::Give };
        let mut present = !take;
        let mut state = State::None;
        let mut moved = 0;
        for (what, trashed, reserved) in steps {
            let row = if present { Row::Present } else { Row::Absent };
            let draft = "d".to_owned();
            let command = match what {
                0 => Command::Move { it: Move { direction, draft }, trashed, reserved, row },
                1 => Command::Ask,
                _ => Command::End,
            };
            let before = state.clone();
            let (after, effects) = decide(&state, command);
            for effect in effects {
                match effect {
                    Effect::Add { .. } => { moved += 1; present = true; }
                    Effect::Remove { .. } => { moved += 1; present = false; }
                    Effect::Release { .. } => prop_assert!(take && present),
                }
            }
            if let Some(before) = &before {
                prop_assert_eq!(before.answer, answer(&after));
            }
            state = after;
            let said = state.as_ref().is_some_and(|it| it.answer == Answer::Moved);
            prop_assert_eq!(said, moved == 1);
            prop_assert!(moved <= 1);
        }
    }
}
