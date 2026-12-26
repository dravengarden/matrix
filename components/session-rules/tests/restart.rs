use matrix_session_rules::restart::*;
use matrix_session_rules::{Now, Outcome, Rules, Status, settled, snapshot};
use proptest::prelude::*;

const STATUSES: [Status; 6] = [
    Status::Starting,
    Status::Running,
    Status::Busy,
    Status::Exited,
    Status::Crashed,
    Status::Interrupted,
];

fn waiting() -> State {
    State {
        awaiting: true,
        status: Status::Busy,
        revision: 3,
        cut_off: None,
    }
}

fn decide(state: &State, command: Command) -> Outcome<State, Event, Effect> {
    settled(Restart::decide(state, command, Now::from_unix_ms(0)))
}

const fn seen(has_turn: bool, wait: bool) -> Command {
    Command::WorkerSeen { has_turn, wait }
}

#[test]
fn a_missing_worker_never_restores_a_live_status() {
    for stored in STATUSES {
        let restored = restored_status(stored, None, false);
        assert!(restored.stopped(), "{stored:?} became {restored:?}");
        let waits = restored_status(stored, None, true) != restored;
        assert_eq!(waits, stored == Status::Busy);
    }
    assert_eq!(
        restored_status(Status::Busy, None, false),
        Status::Interrupted
    );
}

#[test]
fn a_reported_worker_outranks_the_stored_status() {
    for stored in STATUSES {
        for (worker, status) in [
            (Worker::Starting, Status::Starting),
            (Worker::Running, Status::Running),
            (Worker::Busy, Status::Busy),
            (Worker::Draining { turn: true }, Status::Busy),
            (Worker::Draining { turn: false }, Status::Running),
            (Worker::Exited, Status::Exited),
            (Worker::Crashed, Status::Crashed),
        ] {
            assert_eq!(restored_status(stored, Some(worker), true), status);
        }
    }
}

#[test]
fn a_restored_turn_waits_for_its_machine() {
    let state = waiting();
    let early = decide(&state, Command::GraceOver { settled: false });
    assert_eq!(early, Outcome::new(state));
    let over = decide(&state, Command::GraceOver { settled: true });
    let then = Status::Exited;
    assert_eq!(
        over.effects,
        [Effect::Judge { then, revision: 3 }, Effect::EndWait]
    );
    // The wait ends with the effect, not before the judgement.
    assert!(over.state.awaiting);
}

#[test]
fn a_worker_that_returns_voids_the_judgement_of_the_grace_period() {
    let kept = decide(&waiting(), seen(true, false));
    assert_eq!(kept.events, [Event::TurnKept]);
    assert!(kept.effects.is_empty());
    assert_eq!(kept.state.revision, 4);
    let missing = decide(&waiting(), seen(false, false));
    assert_eq!(missing.events, [Event::TurnMissing]);
    let then = Status::Running;
    assert_eq!(missing.effects, [Effect::Judge { then, revision: 4 }]);
    for settled in [kept, missing] {
        // Only the first report settles anything.
        for has_turn in [false, true] {
            let again = decide(&settled.state, seen(has_turn, false));
            assert_eq!(again, Outcome::new(settled.state));
        }
        let over = decide(&settled.state, Command::GraceOver { settled: true });
        assert!(over.effects.is_empty());
    }
}

#[test]
fn a_worker_that_may_repeat_the_end_changes_nothing_yet() {
    let state = waiting();
    assert_eq!(decide(&state, seen(false, true)), Outcome::new(state));
    // It has the turn, or there is no turn to wait for.
    assert!(!decide(&state, seen(true, true)).state.awaiting);
    let status = Status::Running;
    let state = State { status, ..state };
    assert!(!decide(&state, seen(false, true)).state.awaiting);
}

#[test]
fn only_an_open_turn_waits_for_its_end() {
    for repeats in [false, true] {
        assert_eq!(verdict(LastTurn::Finished, repeats), Verdict::Finished);
        assert_eq!(verdict(LastTurn::Stopped, repeats), Verdict::Stopped);
    }
    assert_eq!(verdict(LastTurn::Open, true), Verdict::Wait);
    assert_eq!(verdict(LastTurn::Open, false), Verdict::CutOff);
}

#[test]
fn only_a_normal_end_ends_the_stop_of_an_interrupted_session() {
    for status in STATUSES {
        assert!(ends_stop(status, true));
        assert_eq!(ends_stop(status, false), status != Status::Interrupted);
    }
}

#[test]
fn only_the_last_turns_own_end_finishes_it() {
    use LastTurn::{Finished, Open, Stopped};
    use Trace::{Busy, Cleared, Ended, Other, Prompt};
    let ended = Ended { normally: true };
    let failed = Ended { normally: false };
    for (history, known) in [
        (vec![], Open),
        (vec![Prompt], Open),
        (vec![ended], Open),
        (vec![Prompt, ended], Finished),
        (vec![Prompt, Other, ended, Other], Finished),
        (vec![Prompt, failed], Stopped),
        (vec![Prompt, ended, Busy], Open),
        (vec![Prompt, Busy, ended], Finished),
        (vec![Prompt, ended, Cleared], Open),
        (vec![Prompt, ended, Prompt], Open),
        (vec![Prompt, ended, failed], Stopped),
    ] {
        assert_eq!(last_turn(history.iter().copied()), known, "{history:?}");
    }
}

#[test]
fn a_failure_is_no_normal_end() {
    for reason in ["end_turn", "EndTurn", "done"] {
        assert!(ended_normally(reason));
    }
    for reason in ["cancelled", "refusal", "max_tokens", "error", ""] {
        assert!(!ended_normally(reason));
    }
}

fn status() -> impl Strategy<Value = Status> {
    proptest::sample::select(&STATUSES[..])
}

fn command() -> impl Strategy<Value = Command> {
    prop_oneof![
        any::<bool>().prop_map(|settled| Command::GraceOver { settled }),
        any::<(bool, bool)>().prop_map(|(has_turn, wait)| seen(has_turn, wait)),
        (status(), any::<bool>())
            .prop_map(|(to, by_restart)| Command::StatusChanged { to, by_restart }),
        Just(Command::TurnEndReplayed),
        Just(Command::Cleared),
    ]
}

proptest! {
    /// Only an interruption by a restart is ever withdrawn, once, and only
    /// while nothing else happened to the session. No worker is started and no
    /// prompt is sent by any of it: the effects cannot say so.
    #[test]
    fn an_interruption_is_withdrawn_at_most_once(
        steps in proptest::collection::vec(command(), 0..60),
    ) {
        let mut state = waiting();
        for step in steps {
            let outcome = decide(&state, step);
            for effect in &outcome.effects {
                match *effect {
                    Effect::Resume { revision } => {
                        prop_assert_eq!(step, Command::TurnEndReplayed);
                        prop_assert_eq!(state.cut_off, Some(revision));
                        prop_assert_eq!(state.status, Status::Interrupted);
                        prop_assert_eq!(state.revision, revision);
                        prop_assert_eq!(outcome.state.cut_off, None);
                    }
                    Effect::Judge { revision, .. } => {
                        prop_assert!(state.awaiting);
                        prop_assert_eq!(state.status, Status::Busy);
                        prop_assert_eq!(outcome.state.revision, revision);
                    }
                    Effect::EndWait => prop_assert!(state.awaiting),
                }
            }
            prop_assert!(outcome.state.revision >= state.revision);
            prop_assert!(state.awaiting || !outcome.state.awaiting);
            state = outcome.state;
            if outcome.effects.contains(&Effect::EndWait) {
                state.awaiting = false;
            }
            let stored = snapshot::encode::<Restart>(&state).unwrap();
            prop_assert_eq!(snapshot::decode::<Restart>(&stored).unwrap(), state);
        }
    }
}
