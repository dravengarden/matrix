use std::time::Duration;

use proptest::prelude::*;
use serde_json::{Value, json};

use matrix_session_rules::context::*;
use matrix_session_rules::{Now, Rules, Status, settled, snapshot};

fn apply(state: &mut State, command: Command) -> Vec<Event> {
    let outcome = settled(ContextUsage::decide(state, command, Now::from_unix_ms(77)));
    *state = outcome.state;
    outcome.events
}

fn context() -> NativeContext {
    NativeContext {
        native_id: "native".into(),
        provider_generation: "sha256:release".into(),
    }
}

fn live(used: u64, at: i64) -> Reading {
    Reading {
        used,
        size: 1_000,
        raw: json!({"used": used}),
        observed_at_ms: at,
        compacted_at_ms: None,
    }
}

fn counters(used: u64) -> Reading {
    Reading {
        raw: Value::Null,
        ..live(used, 0)
    }
}

fn report(state: &mut State, reading: Reading) -> Vec<Event> {
    let context = Some(context());
    apply(state, Command::Report { reading, context })
}

fn completed(id: &str) -> Command {
    Command::CompactionCompleted {
        id: Some(id.into()),
    }
}

fn stale(state: &State) -> bool {
    state.usage.as_ref().unwrap().compacted_at_ms.is_some()
}

#[test]
fn a_compaction_nobody_measured_turns_the_reading_into_history() {
    let mut state = State::default();
    report(&mut state, live(900, 1));
    assert_eq!(state.verified_usage(&context()), Some(900));
    apply(&mut state, Command::CompactionStarted { unmeasured: false });
    assert_eq!(apply(&mut state, completed("c")), [Event::ReadingChanged]);
    assert_eq!(state.usage.as_ref().unwrap().compacted_at_ms, Some(77));
    assert_eq!(state.verified_usage(&context()), None);
    // A reconnecting worker repeats counters; that measures nothing.
    assert_eq!(report(&mut state, counters(900)), []);
    assert_eq!(report(&mut state, counters(800)), []);
    assert!(stale(&state));
    assert_eq!(
        report(&mut state, live(50, 2)),
        [Event::ModelActive, Event::ReadingChanged]
    );
    assert!(!stale(&state));
}

#[test]
fn only_a_measured_compaction_keeps_its_own_report() {
    for (unmeasured, still_current) in [(false, true), (true, false)] {
        let mut state = State::default();
        report(&mut state, live(900, 1));
        apply(&mut state, Command::CompactionStarted { unmeasured });
        report(&mut state, live(50, 2));
        assert!(!stale(&state), "a report applies at once either way");
        apply(&mut state, completed("c"));
        assert_eq!(stale(&state), !still_current);
    }
}

#[test]
fn accounting_republished_onto_a_stale_reading_keeps_it_stale() {
    let mut state = State::default();
    report(&mut state, live(900, 5));
    apply(&mut state, completed("c"));
    let enriched = Reading {
        raw: json!({"used": 900, "models": {}}),
        ..live(900, 5)
    };
    assert_eq!(
        report(&mut state, enriched.clone()),
        [Event::ReadingChanged]
    );
    assert!(stale(&state));
    assert_eq!(state.usage.as_ref().unwrap().raw, enriched.raw);
}

#[test]
fn an_empty_seed_erases_nothing_and_proves_nothing() {
    let mut state = State::default();
    report(&mut state, live(900, 1));
    let before = state.clone();
    let empty = Reading {
        size: 0,
        ..live(0, 9)
    };
    assert_eq!(report(&mut state, empty), []);
    assert_eq!(state, before);
    assert_eq!(report(&mut state, live(0, 2)).len(), 2);
    assert_eq!(
        state.verified_usage(&context()),
        Some(0),
        "a real zero counts"
    );
    let other = NativeContext {
        native_id: "other".into(),
        ..context()
    };
    assert_eq!(state.verified_usage(&other), None);
}

#[test]
fn compaction_updates_are_recognized_by_status_and_origin() {
    let step = |id: &str, status: &str| {
        Command::from_update(&json!({
            "sessionUpdate": "compaction_update", "compactionId": id, "status": status,
        }))
    };
    assert_eq!(
        step("c", "in_progress"),
        Some(Command::CompactionStarted { unmeasured: false })
    );
    assert_eq!(
        step("agy-compact-1", "in_progress"),
        Some(Command::CompactionStarted { unmeasured: true })
    );
    assert_eq!(step("c", "completed"), Some(completed("c")));
    assert_eq!(step("c", "failed"), Some(Command::CompactionEnded));
    assert_eq!(
        Command::from_update(&json!({"sessionUpdate": "compaction_update"})),
        None
    );
    assert_eq!(
        Command::from_update(&json!({"sessionUpdate": "plan", "status": "completed"})),
        None
    );
}

#[test]
fn a_boundary_received_during_a_lookup_wins_over_storage() {
    assert_eq!(Boundary::Unknown.matches(12), None);
    assert_eq!(Boundary::Unknown.generation(), None);
    let stored = Boundary::Unknown.or_stored(Some(12));
    assert_eq!(stored.matches(12), Some(true));
    assert_eq!(stored.generation(), Some(12));
    let cleared = Boundary::Known(None).or_stored(Some(12));
    assert_eq!(cleared.matches(12), Some(false));
    assert_eq!(cleared.generation(), Some(0));
}

const FREE: Busyness = Busyness {
    status: Status::Running,
    kept_after_failure: false,
    in_flight: false,
    in_preflight: false,
    queued: 0,
    worker_free: true,
    background_tasks: false,
    excluded_from_dispatch: false,
};
const IDLE: Idleness = Idleness {
    idle: Duration::from_secs(60),
    min_idle: Duration::from_secs(60),
    context_tokens: Some(80),
    min_context_tokens: Some(80),
    kept_alive: false,
};

#[test]
fn hibernation_needs_an_idle_worker_or_a_prompt_still_in_preflight() {
    let preflight = Busyness {
        in_flight: true,
        in_preflight: true,
        ..FREE
    };
    assert_eq!(admit_idle(FREE, IDLE), Ok(()));
    assert_eq!(admit_dispatch(preflight, IDLE), Ok(()));
    assert_eq!(
        admit_dispatch(
            Busyness {
                queued: 3,
                ..preflight
            },
            IDLE
        ),
        Ok(())
    );
    for busy in [
        preflight,
        Busyness { queued: 1, ..FREE },
        Busyness {
            worker_free: false,
            ..FREE
        },
        Busyness {
            background_tasks: true,
            ..FREE
        },
        Busyness {
            status: Status::Busy,
            ..FREE
        },
    ] {
        assert_eq!(admit_idle(busy, IDLE), Err(Refusal::Active));
    }
    for owned in [
        FREE,
        Busyness {
            in_preflight: false,
            ..preflight
        },
        Busyness {
            worker_free: false,
            ..preflight
        },
        Busyness {
            background_tasks: true,
            ..preflight
        },
        Busyness {
            excluded_from_dispatch: true,
            ..preflight
        },
        Busyness {
            status: Status::Busy,
            ..preflight
        },
    ] {
        assert_eq!(admit_dispatch(owned, IDLE), Err(Refusal::NotInPreflight));
    }
}

#[test]
fn only_a_kept_worker_sleeps_after_a_failure_and_never_for_a_dispatch() {
    let failed = Busyness {
        status: Status::Crashed,
        ..FREE
    };
    let kept = Busyness {
        kept_after_failure: true,
        ..failed
    };
    assert_eq!(admit_idle(failed, IDLE), Err(Refusal::Active));
    assert_eq!(admit_idle(kept, IDLE), Ok(()));
    for busy in [
        Busyness { queued: 1, ..kept },
        Busyness {
            in_flight: true,
            ..kept
        },
        Busyness {
            worker_free: false,
            ..kept
        },
        Busyness {
            background_tasks: true,
            ..kept
        },
        Busyness {
            status: Status::Exited,
            ..kept
        },
    ] {
        assert_eq!(admit_idle(busy, IDLE), Err(Refusal::Active));
    }
    let recent = Idleness {
        idle: Duration::from_secs(59),
        ..IDLE
    };
    assert_eq!(admit_idle(kept, recent), Err(Refusal::RecentActivity));
    let preflight = Busyness {
        in_flight: true,
        in_preflight: true,
        ..kept
    };
    assert_eq!(
        admit_dispatch(preflight, IDLE),
        Err(Refusal::NotInPreflight)
    );
}

#[test]
fn hibernation_needs_enough_known_context_and_enough_quiet() {
    let refused = |idleness| {
        let preflight = Busyness {
            in_flight: true,
            in_preflight: true,
            ..FREE
        };
        let refusal = admit_idle(FREE, idleness).unwrap_err();
        assert_eq!(admit_dispatch(preflight, idleness), Err(refusal));
        refusal
    };
    let unknown = Idleness {
        context_tokens: None,
        ..IDLE
    };
    assert_eq!(refused(unknown), Refusal::ContextTooSmall);
    assert_eq!(
        refused(Idleness {
            min_context_tokens: Some(0),
            ..unknown
        }),
        Refusal::ContextTooSmall
    );
    assert_eq!(
        admit_idle(
            FREE,
            Idleness {
                min_context_tokens: None,
                ..unknown
            }
        ),
        Ok(())
    );
    assert_eq!(
        refused(Idleness {
            context_tokens: Some(79),
            ..IDLE
        }),
        Refusal::ContextTooSmall
    );
    assert_eq!(
        refused(Idleness {
            idle: Duration::from_millis(59_999),
            ..IDLE
        }),
        Refusal::RecentActivity
    );
    assert_eq!(
        refused(Idleness {
            kept_alive: true,
            ..IDLE
        }),
        Refusal::KeptAlive
    );
}

#[test]
fn a_repeated_completion_is_no_second_compaction() {
    let mut state = State::default();
    report(&mut state, live(900, 1));
    apply(&mut state, Command::CompactionStarted { unmeasured: false });
    report(&mut state, live(100, 2));
    apply(&mut state, completed("c-1"));
    assert!(!stale(&state));
    apply(&mut state, Command::CompactionEnded);
    let before = state.clone();
    assert!(apply(&mut state, completed("c-1")).is_empty());
    assert_eq!(state, before);
    // Another id is another compaction, although its start was missed.
    apply(&mut state, completed("c-2"));
    assert!(stale(&state));
    // The reading that replaces the mark survives a late repeat as well.
    report(&mut state, live(50, 3));
    apply(&mut state, completed("c-2"));
    assert!(!stale(&state));
}

fn report_command() -> impl Strategy<Value = Command> {
    let reading = (0..4u64, 0..3i64, any::<bool>()).prop_map(|(used, at, bare)| Reading {
        raw: if bare {
            Value::Null
        } else {
            json!({ "used": used })
        },
        ..live(used, at)
    });
    (reading, any::<bool>()).prop_map(|(reading, known)| Command::Report {
        reading,
        context: known.then(context),
    })
}

fn command() -> impl Strategy<Value = Command> {
    prop_oneof![
        1 => any::<bool>().prop_map(|unmeasured| Command::CompactionStarted { unmeasured }),
        1 => proptest::option::of("[ab]").prop_map(|id| Command::CompactionCompleted { id }),
        1 => Just(Command::CompactionEnded),
        3 => report_command(),
    ]
}

proptest! {
    /// Agents repeat the same usage several times a turn: only the first one
    /// announces a change.
    #[test]
    fn a_repeated_report_changes_nothing(
        history in proptest::collection::vec(command(), 0..16),
        repeated in report_command(),
    ) {
        let mut state = State::default();
        for command in history {
            apply(&mut state, command);
        }
        apply(&mut state, repeated.clone());
        let before = state.clone();
        let events = apply(&mut state, repeated);
        prop_assert!(!events.contains(&Event::ReadingChanged));
        prop_assert_eq!(state, before);
    }

    /// A change is announced exactly when the reading differs, a stale reading
    /// has no evidence, and the state survives a store round trip.
    #[test]
    fn a_stale_reading_never_counts_as_a_measurement(
        history in proptest::collection::vec(command(), 0..32),
    ) {
        let mut state = State::default();
        for command in history {
            let before = state.clone();
            let events = apply(&mut state, command);
            prop_assert_eq!(events.contains(&Event::ReadingChanged), state.usage != before.usage);
            if state.usage.as_ref().is_some_and(|usage| usage.compacted_at_ms.is_some()) {
                prop_assert_eq!(state.verified_usage(&context()), None);
            }
            let stored = snapshot::encode::<ContextUsage>(&state).unwrap();
            prop_assert_eq!(&snapshot::decode::<ContextUsage>(&stored).unwrap(), &state);
        }
    }
}
