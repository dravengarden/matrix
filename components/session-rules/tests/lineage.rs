use matrix_session_rules::lineage::*;
use matrix_session_rules::{Now, Outcome, Rules, snapshot};
use proptest::prelude::*;

fn capture(state: &State, before: Option<u64>) -> Result<Outcome<State, Event, Effect>, Refusal> {
    Lineage::decide(state, Command::Capture { before }, Now::from_unix_ms(0))
}

#[test]
fn an_empty_history_is_captured_without_a_freeze() {
    let outcome = capture(&State::default(), Some(9)).unwrap();
    assert_eq!(outcome.events, [Event::Captured { before: 0 }]);
    assert!(outcome.effects.is_empty());
    assert_eq!(outcome.state.captures, 1);
}

#[test]
fn a_clear_refuses_every_capture() {
    let state = State {
        clearing: true,
        next_seq: 4,
        ..State::default()
    };
    assert_eq!(capture(&state, Some(0)), Err(Refusal::Clearing));
}

proptest! {
    /// A capture never reaches past the history or over a row that storage
    /// refused, and it freezes exactly what it captured.
    #[test]
    fn a_capture_covers_only_stored_history(
        next_seq in 0..12u64,
        refused in proptest::collection::vec(0..12u64, 0..4),
        before in proptest::option::of(0..16u64),
    ) {
        let mut state = State { next_seq, ..State::default() };
        for seq in &refused {
            let command = Command::StorageRefused { seq: *seq };
            state = Lineage::decide(&state, command, Now::from_unix_ms(0)).unwrap().state;
        }
        prop_assert_eq!(state.unstored_from, refused.iter().min().copied());
        let wanted = before.unwrap_or(next_seq).min(next_seq);
        match capture(&state, before) {
            Ok(outcome) => {
                prop_assert!(refused.iter().all(|seq| *seq >= wanted));
                prop_assert_eq!(outcome.events, vec![Event::Captured { before: wanted }]);
                let freeze = (wanted > 0).then_some(Effect::Freeze { before: wanted });
                prop_assert_eq!(outcome.effects, Vec::from_iter(freeze));
                let released =
                    Lineage::decide(&outcome.state, Command::Release, Now::from_unix_ms(0));
                prop_assert_eq!(released.unwrap().state, state);
            }
            Err(refusal) => {
                prop_assert_eq!(refusal, Refusal::HistoryNotStored);
                prop_assert!(refused.iter().any(|seq| *seq < wanted));
            }
        }
        let stored = snapshot::encode::<Lineage>(&state).unwrap();
        prop_assert_eq!(snapshot::decode::<Lineage>(&stored).unwrap(), state);
    }
}
