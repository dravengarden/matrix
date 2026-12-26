use matrix_session_rules::reload::*;
use matrix_session_rules::{Now, Rules, settled, snapshot};
use proptest::prelude::*;
use serde_json::json;

fn record() -> Rollback<String> {
    Rollback {
        operation_id: "op".into(),
        version: "1".into(),
        digest: "a".into(),
        behavior: None,
        target_version: "2".into(),
        target_digest: "b".into(),
        phase: Phase::BeforeStopAttempt,
        stop_command_id: None,
    }
}

fn run(state: &State, command: Command) -> (State, Option<Event>) {
    let outcome = settled(Reload::decide(state, command, Now::from_unix_ms(0)));
    (outcome.state, outcome.events.into_iter().next())
}

#[test]
fn only_the_refusal_of_the_first_stop_undoes_a_reload_after_it_was_sent() {
    let before = record();
    assert!(before.allows_rollback(None));
    let sent = before.with_stop("reset-1").unwrap();
    assert!(!sent.allows_rollback(None));
    assert!(!sent.allows_rollback(Some("reset-2")));
    assert!(sent.allows_rollback(Some("reset-1")));
    assert_eq!(
        sent.with_stop("reset-2"),
        None,
        "the first stop stays recorded"
    );
}

#[test]
fn an_older_record_without_a_phase_reads_as_not_stopped() {
    let old = json!({
        "version": "1", "digest": "a", "behavior": null,
        "target_version": "2", "target_digest": "b",
    });
    let record: Rollback<String> = serde_json::from_value(old).unwrap();
    assert_eq!(record.phase, Phase::BeforeStopAttempt);
    let stored = record.stored("2", "b", Some(&json!({ "operation_id": "" })));
    assert!(
        !stored.same_operation,
        "an unnamed operation matches nothing"
    );
}

#[test]
fn a_lost_answer_is_settled_by_what_storage_holds() {
    let lost = Command::AnswerLost {
        reason: "closed".into(),
    };
    let (unknown, _) = run(&State::default(), lost);
    let read = |version, digest, operation: Option<&str>| {
        let row = operation.map(|id| json!({ "operation_id": id }));
        let stored = record().stored(version, digest, row.as_ref());
        run(&unknown, Command::ReadBack { stored })
    };
    assert_eq!(read("2", "b", Some("op")).0.commit, Commit::Confirmed);
    let (state, _) = read("1", "a", None);
    assert!(matches!(state.commit, Commit::Rejected { .. }));
    for (version, digest, operation) in [
        ("2", "b", None),
        ("2", "b", Some("other")),
        ("1", "a", Some("op")),
        ("3", "c", Some("op")),
    ] {
        let (state, event) = read(version, digest, operation);
        assert_eq!(event, Some(Event::Superseded));
        assert_eq!(state, unknown);
    }
}

#[test]
fn an_undo_without_an_answer_restores_only_what_storage_returned_to() {
    let stored = |at_target, at_previous, same_operation| Stored {
        at_target,
        at_previous,
        same_operation,
    };
    let pending = stored(true, false, true);
    assert_eq!(settle_uncertain(pending, true), Uncertain::StillPending);
    let undone = stored(false, true, false);
    assert_eq!(settle_uncertain(undone, true), Uncertain::Restore);
    assert_eq!(settle_uncertain(undone, false), Uncertain::Superseded);
    let half = stored(false, true, true);
    assert_eq!(settle_uncertain(half, true), Uncertain::Superseded);
}

#[test]
fn a_cancelled_reload_goes_back_only_to_its_surviving_worker() {
    assert_eq!(cancel(false, true, true, true), Cancel::Undo);
    let keep = |end_update, forget_record| Cancel::Keep {
        end_update,
        forget_record,
    };
    assert_eq!(cancel(true, true, true, true), keep(true, true));
    assert_eq!(cancel(false, true, true, false), keep(true, true));
    assert_eq!(cancel(false, true, false, false), keep(true, false));
    assert_eq!(cancel(false, false, true, true), keep(false, false));
}

fn command() -> impl Strategy<Value = Command> {
    prop_oneof![
        any::<bool>().prop_map(|applied| Command::Answered { applied }),
        "[a-z]{0,4}".prop_map(|reason| Command::AnswerLost { reason }),
        any::<[bool; 3]>().prop_map(|[at_target, at_previous, same_operation]| {
            Command::ReadBack {
                stored: Stored {
                    at_target,
                    at_previous,
                    same_operation,
                },
            }
        }),
        Just(Command::UndoUncertain),
        Just(Command::UndoReleased),
    ]
}

proptest! {
    /// Answers may repeat and arrive late: a confirmation is final, a
    /// rejection yields only to a confirmation, and repeating one changes
    /// nothing.
    #[test]
    fn a_commit_never_loses_its_confirmation(
        history in proptest::collection::vec(command(), 0..24),
    ) {
        let mut state = State::default();
        for command in history {
            let (next, _) = run(&state, command.clone());
            match &state.commit {
                Commit::Confirmed => prop_assert_eq!(&next.commit, &Commit::Confirmed),
                Commit::Rejected { .. } => {
                    let kept = matches!(next.commit, Commit::Confirmed | Commit::Rejected { .. });
                    prop_assert!(kept);
                }
                _ => {}
            }
            prop_assert_eq!(&run(&next, command).0, &next);
            state = next;
            let stored = snapshot::encode::<Reload>(&state).unwrap();
            prop_assert_eq!(snapshot::decode::<Reload>(&stored).unwrap(), state.clone());
        }
    }

    /// A restarted Controller undoes nothing that a surviving worker is fenced
    /// from.
    #[test]
    fn recovery_and_the_fence_exclude_each_other(
        stopped in any::<bool>(), undo in 0..3usize, restored in any::<bool>(),
    ) {
        let phase = if stopped { Phase::StopAttempted } else { Phase::BeforeStopAttempt };
        let undo = [Undo::Idle, Undo::InFlight, Undo::Uncertain][undo];
        prop_assert!(!(fences_pin(phase, undo) && recovers_after_restart(phase, undo, restored)));
        // Without its connection, only a stop that left needs time.
        prop_assert_eq!(stop_is_lost(phase, undo, false), !fences_pin(phase, undo));
        prop_assert_eq!(stop_is_lost(phase, undo, true), undo == Undo::Idle);
    }
}
