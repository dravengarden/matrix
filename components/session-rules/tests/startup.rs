use matrix_session_rules::startup::*;
use proptest::prelude::*;

use matrix_session_rules::{Now, Rules, Status, settled, snapshot};

fn apply(state: &mut State, command: Command) -> Vec<Event> {
    let outcome = settled(Startup::decide(state, command, Now::from_unix_ms(0)));
    *state = outcome.state;
    outcome.events
}

fn arm(state: &mut State, next_seq: u64, notice: Option<&str>) -> bool {
    !apply(
        state,
        Command::ArmCleanup {
            parent: "parent".into(),
            next_seq,
            notice_cmid: notice.map(str::to_owned),
        },
    )
    .is_empty()
}

const LAUNCH: Launch<'_> = Launch {
    status: Status::Crashed,
    parent: Some("parent"),
    inherits_history: false,
    owned_elsewhere: false,
};
const EMPTY: Holdings<'_> = Holdings {
    leaving: false,
    engaged: false,
    drafts: 0,
    queue: &[],
    dispatched: &[],
};
const INITIAL: Prompt<'_> = Prompt {
    creation: true,
    senders: [Sender::Session("parent"), Sender::Unrecorded],
    customized: false,
};

#[test]
fn startup_failure_proof_refuses_missing_history_and_fences_old_checkpoint() {
    let crash = [(9, Evidence::Lifecycle(Status::Crashed))];
    let history = Restored {
        status: Status::Crashed,
        rows: &crash,
        complete: false,
        next_seq: 10,
        checkpoint: None,
    };
    assert!(!restored_unused(history));
    assert!(!restored_unused(Restored {
        complete: true,
        ..history
    }));
    let known = Restored {
        checkpoint: Some(9),
        ..history
    };
    assert!(restored_unused(known));
    // A cleared turn or a corrupt or missing row makes the suffix incomplete.
    assert!(!restored_unused(Restored {
        next_seq: 11,
        ..known
    }));
    assert!(restored_unused(Restored {
        checkpoint: Some(10),
        ..history
    }));
    assert!(!restored_unused(Restored {
        checkpoint: Some(11),
        ..history
    }));
    assert!(!restored_unused(Restored {
        status: Status::Interrupted,
        ..known
    }));
    // Work that is still visible outweighs a checkpoint after it.
    let worked = [(9, Evidence::Activity)];
    assert!(!restored_unused(Restored {
        rows: &worked,
        checkpoint: Some(10),
        ..history
    }));
}

#[test]
fn only_an_ordinary_delegated_first_launch_counts_as_failed() {
    assert!(LAUNCH.failed(true));
    assert!(!LAUNCH.failed(false));
    assert!(
        !Launch {
            status: Status::Exited,
            ..LAUNCH
        }
        .failed(true)
    );
    assert!(
        !Launch {
            parent: None,
            ..LAUNCH
        }
        .failed(true)
    );
    assert!(
        !Launch {
            inherits_history: true,
            ..LAUNCH
        }
        .failed(true)
    );
    assert!(
        !Launch {
            owned_elsewhere: true,
            ..LAUNCH
        }
        .failed(true)
    );
}

#[test]
fn anything_beside_the_initial_delegation_keeps_the_session() {
    fn with_queue(queue: &[Prompt<'_>]) -> bool {
        may_retire(true, LAUNCH, Holdings { queue, ..EMPTY })
    }
    assert!(may_retire(true, LAUNCH, EMPTY));
    assert!(with_queue(&[INITIAL]));
    assert!(may_retire(
        true,
        LAUNCH,
        Holdings {
            dispatched: &[INITIAL, INITIAL],
            ..EMPTY
        }
    ));
    for kept in [
        Holdings {
            leaving: true,
            ..EMPTY
        },
        Holdings {
            engaged: true,
            ..EMPTY
        },
        Holdings { drafts: 1, ..EMPTY },
    ] {
        assert!(!may_retire(true, LAUNCH, kept));
    }
    assert!(!with_queue(&[INITIAL, INITIAL]));
    for touched in [
        Prompt {
            creation: false,
            ..INITIAL
        },
        Prompt {
            customized: true,
            ..INITIAL
        },
        Prompt {
            senders: [Sender::Session("parent"), Sender::Other],
            ..INITIAL
        },
        Prompt {
            senders: [Sender::Session("stranger"), Sender::Unrecorded],
            ..INITIAL
        },
    ] {
        assert!(!with_queue(&[touched]));
        assert!(!may_retire(
            true,
            LAUNCH,
            Holdings {
                dispatched: &[touched],
                ..EMPTY
            }
        ));
    }
}

#[test]
fn an_attempt_supersedes_only_earlier_ones_of_the_same_parent_owner_and_task() {
    let new = Attempt {
        id: "new",
        parent: Some("parent"),
        owner: Some("owner"),
        task: Some("task"),
        created_at_ms: Some(2),
    };
    let old = Attempt {
        id: "old",
        created_at_ms: Some(1),
        ..new
    };
    assert!(new.supersedes(&old));
    assert!(!new.supersedes(&new));
    assert!(!old.supersedes(&new));
    for other in [
        Attempt {
            parent: Some("other"),
            ..old
        },
        Attempt { owner: None, ..old },
        Attempt {
            task: Some("else"),
            ..old
        },
        Attempt { task: None, ..old },
    ] {
        assert!(!new.supersedes(&other));
    }
    let unnamed = Attempt {
        task: Some(" "),
        ..new
    };
    assert!(!unnamed.supersedes(&Attempt {
        task: Some(" "),
        ..old
    }));
}

#[test]
fn an_inline_answer_settles_a_failure_that_a_notice_only_announced() {
    let mut state = State::default();
    assert!(arm(&mut state, 5, Some("notice")));
    assert!(!arm(&mut state, 5, Some("notice")));
    assert!(arm(&mut state, 5, Some("batched")));
    assert!(arm(&mut state, 5, None));
    // Already authorized: a late notice cannot make it wait again.
    assert!(!arm(&mut state, 5, Some("late")));
    assert!(state.cleanup.as_ref().unwrap().covers(Some("parent"), 5));
    assert!(!state.cleanup.as_ref().unwrap().covers(Some("parent"), 6));
    assert!(!state.cleanup.as_ref().unwrap().covers(Some("other"), 5));
    assert!(!state.cleanup.as_ref().unwrap().covers(None, 5));
}

#[test]
fn a_stored_intent_from_before_restores_were_recorded_still_reads() {
    let intent: CleanupIntent =
        serde_json::from_str(r#"{"parent":"p","next_seq":3,"notice_cmid":null}"#).unwrap();
    assert!(!intent.restored);
}

fn status() -> impl Strategy<Value = Status> {
    prop_oneof![
        Just(Status::Starting),
        Just(Status::Running),
        Just(Status::Busy),
        Just(Status::Exited),
        Just(Status::Crashed),
        Just(Status::Interrupted),
    ]
}

fn evidence() -> impl Strategy<Value = Evidence> {
    prop_oneof![
        3 => status().prop_map(Evidence::Lifecycle),
        1 => Just(Evidence::Activity),
        3 => Just(Evidence::Metadata),
    ]
}

fn command() -> impl Strategy<Value = Command> {
    let notice = proptest::option::of((0..3u8).prop_map(|n| format!("notice-{n}")));
    prop_oneof![
        3 => evidence().prop_map(|evidence| Command::Observe { evidence }),
        1 => (0..4u64).prop_map(|next_seq| Command::Checkpoint { next_seq }),
        3 => (0..4u64, notice).prop_map(|(next_seq, notice_cmid)| Command::ArmCleanup {
            parent: "parent".into(), next_seq, notice_cmid,
        }),
        1 => (0..4u64).prop_map(|next_seq| Command::KeepRestored {
            parent: "parent".into(), next_seq,
        }),
    ]
}

proptest! {
    /// Once work began, no later command makes the session unused again.
    #[test]
    fn the_unused_proof_is_monotonic(commands in proptest::collection::vec(command(), 0..32)) {
        let mut state = State { unused: true, ..State::default() };
        let mut worked = false;
        for command in commands {
            worked |= matches!(&command, Command::Observe { evidence } if evidence.proves_work());
            apply(&mut state, command);
            prop_assert_eq!(state.unused, !worked);
            let stored = snapshot::encode::<Startup>(&state).unwrap();
            prop_assert_eq!(&snapshot::decode::<Startup>(&stored).unwrap(), &state);
        }
    }

    /// After a restore, that failure is never armed again. Only a later
    /// failure (another sequence) can be.
    #[test]
    fn a_restore_outlives_every_late_watch(
        notices in proptest::collection::vec(proptest::option::of("[a-c]"), 1..8),
    ) {
        let mut state = State { unused: true, ..State::default() };
        apply(&mut state, Command::KeepRestored { parent: "parent".into(), next_seq: 7 });
        for notice in notices {
            prop_assert!(!arm(&mut state, 7, notice.as_deref()));
            prop_assert!(state.cleanup.as_ref().unwrap().restored);
        }
        prop_assert!(arm(&mut state, 8, None));
    }

    /// A repeated command changes nothing.
    #[test]
    fn repeating_a_command_changes_nothing(
        history in proptest::collection::vec(command(), 0..16),
        repeated in command(),
    ) {
        let mut state = State { unused: true, ..State::default() };
        for command in history {
            apply(&mut state, command);
        }
        apply(&mut state, repeated.clone());
        let before = state.clone();
        apply(&mut state, repeated);
        prop_assert_eq!(state, before);
    }

    /// The live proof and the one after a restart agree on a complete history.
    #[test]
    fn a_restart_proves_what_was_observed(rows in proptest::collection::vec(evidence(), 0..16)) {
        let mut state = State { unused: true, ..State::default() };
        for evidence in &rows {
            apply(&mut state, Command::Observe { evidence: *evidence });
        }
        let next_seq = rows.len() as u64;
        let rows: Vec<_> = (0u64..).zip(rows).collect();
        for cut in 0..=rows.len() {
            let checkpoint = rows[..cut]
                .iter()
                .all(|(_, row)| !row.proves_work())
                .then_some(cut as u64);
            let history = Restored {
                status: Status::Crashed,
                rows: &rows[cut..],
                complete: cut == 0,
                next_seq,
                checkpoint,
            };
            prop_assert_eq!(restored_unused(history), state.unused);
        }
    }
}
