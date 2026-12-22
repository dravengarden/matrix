use matrix_session_rules::epoch::*;
use matrix_session_rules::{Now, Rules, settled, snapshot};
use proptest::prelude::*;

fn apply(state: &mut State, command: Command) -> Option<Verdict> {
    let outcome = settled(WorkerEpochs::decide(state, command, Now::from_unix_ms(0)));
    *state = outcome.state;
    outcome.events.first().copied()
}

fn report(state: &mut State, epoch: &str, discarded: bool) -> Verdict {
    let epoch = epoch.to_owned();
    apply(state, Command::Report { epoch, discarded }).unwrap()
}

#[test]
fn an_epoch_keeps_the_generation_that_first_admitted_it() {
    let mut state = State::default();
    assert_eq!(report(&mut state, "old", false), Verdict::Current);
    apply(&mut state, Command::Discard);
    assert_eq!(report(&mut state, "old", false), Verdict::Fenced);
    assert_eq!(report(&mut state, "new", false), Verdict::Current);
    // A worker first seen without its id, later reporting a discarded one.
    assert_eq!(report(&mut state, "late-id", false), Verdict::Current);
    assert_eq!(report(&mut state, "late-id", true), Verdict::Reclassified);
    assert_eq!(report(&mut state, "late-id", true), Verdict::Fenced);
    assert_eq!(report(&mut state, "late-id", false), Verdict::Fenced);
}

#[test]
fn eviction_forgets_current_epochs_before_fenced_ones() {
    let mut state = State::default();
    report(&mut state, "fenced", false);
    apply(&mut state, Command::Discard);
    for index in 0..EPOCHS_KEPT * 2 {
        let epoch = format!("e{index}");
        assert_eq!(report(&mut state, &epoch, false), Verdict::Current);
    }
    assert_eq!(report(&mut state, "fenced", false), Verdict::Fenced);
    // The newest current epoch survives, so the next Clear fences it.
    let newest = format!("e{}", EPOCHS_KEPT * 2 - 1);
    report(&mut state, "fenced-again", true);
    apply(&mut state, Command::Discard);
    assert_eq!(report(&mut state, &newest, false), Verdict::Fenced);
}

#[test]
fn a_placeholder_is_known_only_by_its_native_id() {
    let mut state = State::default();
    assert_eq!(report(&mut state, "broker-s", false), Verdict::Current);
    apply(&mut state, Command::Discard);
    assert_eq!(report(&mut state, "broker-s", false), Verdict::Current);
    assert_eq!(report(&mut state, "broker-s", true), Verdict::Fenced);
    assert_eq!(report(&mut state, "broker-s", false), Verdict::Current);
}

proptest! {
    /// While fewer epochs than the limit were seen, an epoch is current
    /// exactly when it first reported after the last discard and never named a
    /// discarded id.
    #[test]
    fn only_epochs_of_the_current_context_are_admitted(
        steps in proptest::collection::vec((0..12u8, 0..20usize, any::<bool>()), 0..120),
    ) {
        let mut state = State::default();
        let mut current = std::collections::HashMap::new();
        for (kind, epoch, discarded) in steps {
            if kind == 0 {
                apply(&mut state, Command::Discard);
                current.values_mut().for_each(|current| *current = false);
                continue;
            }
            let name = format!("e{epoch}");
            let known = state.known(&name, discarded);
            let before = state.clone();
            let verdict = report(&mut state, &name, discarded);
            if let Some(known) = known {
                prop_assert_eq!(known, verdict);
                prop_assert_eq!(&before, &state);
            }
            let was = current.get(&epoch).copied();
            let expected = match (discarded, was) {
                (true, Some(true)) => Verdict::Reclassified,
                (true, _) | (false, Some(false)) => Verdict::Fenced,
                (false, _) => Verdict::Current,
            };
            prop_assert_eq!(verdict, expected);
            current.insert(epoch, verdict == Verdict::Current);
        }
        let stored = snapshot::encode::<WorkerEpochs>(&state).unwrap();
        prop_assert_eq!(snapshot::decode::<WorkerEpochs>(&stored).unwrap(), state);
    }

    /// However many workers come and go, the state stays small.
    #[test]
    fn the_state_stays_bounded(count in 0..200usize) {
        let mut state = State::default();
        for index in 0..count {
            let epoch = format!("{index:036}");
            report(&mut state, &epoch, index % 3 == 0);
            if index % 7 == 0 {
                apply(&mut state, Command::Discard);
            }
        }
        let stored = snapshot::encode::<WorkerEpochs>(&state).unwrap();
        prop_assert!(stored.len() < snapshot::TARGET_BYTES / 2);
    }
}
